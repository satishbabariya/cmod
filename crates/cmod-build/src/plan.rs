use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use cmod_core::error::CmodError;
use cmod_core::types::{BuildType, NodeKind, Profile};

use crate::compiler::{AsmLanguage, CompileUnit, CompilerBackend, UnitCommand, UnitKind};
use crate::graph::ModuleGraph;

/// A single step in the build plan.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildNode {
    /// Content-addressed ID for this node.
    pub id: String,
    /// Kind of build step.
    pub kind: NodeKind,
    /// Module name (for interface/implementation nodes).
    pub module_name: Option<String>,
    /// Source file to compile.
    pub source: Option<PathBuf>,
    /// Node IDs that must complete before this node.
    pub dependencies: Vec<String>,
    /// Output artifact paths.
    pub outputs: Vec<PathBuf>,
    /// Modules this node imports that this plan does not build (those of
    /// git, path and workspace dependencies). Their BMIs are inputs too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_imports: Vec<String>,
    /// The language of an assembly unit (ADR 0005), `"asm"` or `"masm"`:
    /// an object node that is never cached and is assembled on every
    /// build. `None` (and left out of `cmod plan`'s JSON) for C and C++.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<AsmLanguage>,
}

impl BuildNode {
    /// Whether this node assembles an assembly source (ADR 0005).
    pub fn is_assembly(&self) -> bool {
        self.language.is_some()
    }

    /// What the backend compiles for this node, with no BMIs, or `None` for
    /// a link node. Interface nodes output `[BMI, object]`, the others
    /// `[object]`.
    pub fn compile_unit(&self) -> Option<CompileUnit<'_>> {
        let source = self.source.as_deref()?;
        let obj = self.outputs.last()?;
        let kind = match self.kind {
            NodeKind::Interface => UnitKind::Interface {
                bmi: self.outputs.first()?,
            },
            NodeKind::Implementation | NodeKind::Object if self.is_assembly() => UnitKind::Assembly,
            NodeKind::Implementation | NodeKind::Object => UnitKind::Implementation,
            NodeKind::Link => return None,
        };
        Some(CompileUnit {
            source,
            kind,
            obj,
            bmis: &[],
        })
    }
}

/// A complete build plan — an ordered sequence of build nodes.
#[derive(Debug, Clone)]
pub struct BuildPlan {
    /// Target triple.
    pub target: String,
    /// Build profile.
    pub profile: Profile,
    /// Build output type.
    pub build_type: BuildType,
    /// Ordered build nodes (topologically sorted, dependencies first).
    pub nodes: Vec<BuildNode>,
    /// Build output directory.
    pub build_dir: PathBuf,
}

impl BuildPlan {
    /// Generate a build plan from a module graph and configuration.
    ///
    /// Supports multiple translation units per logical module: interface,
    /// implementation, and partition units are all scheduled correctly.
    pub fn from_graph(
        graph: &ModuleGraph,
        build_dir: &Path,
        target: &str,
        profile: Profile,
        build_type: BuildType,
        package_name: Option<&str>,
        bmi_ext: &str,
    ) -> Result<Self, CmodError> {
        Self::from_graph_with_assembly(
            graph,
            build_dir,
            target,
            profile,
            build_type,
            package_name,
            bmi_ext,
            &[],
        )
    }

    /// [`BuildPlan::from_graph`], plus an object node for each of the
    /// package's assembly sources (ADR 0005), after the graph's nodes and
    /// before the link. Assembly is not part of the module graph: it is
    /// never classified or scanned, has no imports, and its file stems never
    /// become module names. A package with only assembly still links.
    #[allow(clippy::too_many_arguments)]
    pub fn from_graph_with_assembly(
        graph: &ModuleGraph,
        build_dir: &Path,
        target: &str,
        profile: Profile,
        build_type: BuildType,
        package_name: Option<&str>,
        bmi_ext: &str,
        assembly: &[PathBuf],
    ) -> Result<Self, CmodError> {
        let order = graph.topological_order()?;
        let mut nodes = Vec::new();

        // Module name → PCM output path (for linking dependency PCMs).
        // Tracks the PCM for each logical module name (interface or partition).
        let mut pcm_paths: BTreeMap<String, PathBuf> = BTreeMap::new();
        let mut obj_paths: Vec<PathBuf> = Vec::new();

        let pcm_dir = build_dir.join("pcm");
        let obj_dir = build_dir.join("obj");

        for node_id in &order {
            let graph_node = &graph.nodes[node_id];
            let module_name = &graph_node.name;

            match graph_node.kind {
                cmod_core::types::ModuleUnitKind::InterfaceUnit
                | cmod_core::types::ModuleUnitKind::PartitionUnit => {
                    let pcm_path =
                        pcm_dir.join(format!("{}.{}", sanitize_name(module_name), bmi_ext));
                    let obj_path = obj_dir.join(format!("{}.o", sanitize_name(module_name)));

                    // Dependencies are the PCM build nodes for imported modules
                    let deps: Vec<String> = graph_node
                        .imports
                        .iter()
                        .filter_map(|imp| pcm_paths.get(imp).map(|_| format!("interface:{}", imp)))
                        .collect();

                    let node = BuildNode {
                        id: format!("interface:{}", module_name),
                        kind: NodeKind::Interface,
                        module_name: Some(module_name.clone()),
                        source: Some(graph_node.source.clone()),
                        dependencies: deps,
                        outputs: vec![pcm_path.clone(), obj_path.clone()],
                        external_imports: graph
                            .external_imports
                            .get(node_id)
                            .cloned()
                            .unwrap_or_default(),
                        language: None,
                    };

                    pcm_paths.insert(module_name.clone(), pcm_path);
                    obj_paths.push(obj_path);
                    nodes.push(node);
                }

                cmod_core::types::ModuleUnitKind::ImplementationUnit => {
                    // Use source-path based ID to avoid collision with interface
                    let sanitized_source = source_stem(&graph_node.source);
                    let obj_path = obj_dir.join(format!("{}.o", sanitized_source));

                    // Implementation units depend on their module's interface PCM
                    // plus any explicitly imported modules.
                    let mut deps: Vec<String> = graph_node
                        .imports
                        .iter()
                        .filter_map(|imp| pcm_paths.get(imp).map(|_| format!("interface:{}", imp)))
                        .collect();

                    // If this impl unit's own module has an interface, add it as a dep
                    if pcm_paths.contains_key(module_name)
                        && !deps.contains(&format!("interface:{}", module_name))
                    {
                        deps.push(format!("interface:{}", module_name));
                    }

                    let node = BuildNode {
                        id: format!("impl:{}:{}", module_name, sanitized_source),
                        kind: NodeKind::Implementation,
                        module_name: Some(module_name.clone()),
                        source: Some(graph_node.source.clone()),
                        dependencies: deps,
                        outputs: vec![obj_path.clone()],
                        external_imports: graph
                            .external_imports
                            .get(node_id)
                            .cloned()
                            .unwrap_or_default(),
                        language: None,
                    };

                    obj_paths.push(obj_path);
                    nodes.push(node);
                }

                cmod_core::types::ModuleUnitKind::LegacyUnit => {
                    let sanitized_source = source_stem(&graph_node.source);
                    let obj_path = obj_dir.join(format!("{}.o", sanitized_source));

                    // Legacy TUs may import modules — track those as dependencies
                    let deps: Vec<String> = graph_node
                        .imports
                        .iter()
                        .filter_map(|imp| pcm_paths.get(imp).map(|_| format!("interface:{}", imp)))
                        .collect();

                    let node = BuildNode {
                        id: format!("object:{}:{}", module_name, sanitized_source),
                        kind: NodeKind::Object,
                        module_name: Some(module_name.clone()),
                        source: Some(graph_node.source.clone()),
                        dependencies: deps,
                        outputs: vec![obj_path.clone()],
                        external_imports: graph
                            .external_imports
                            .get(node_id)
                            .cloned()
                            .unwrap_or_default(),
                        language: None,
                    };

                    obj_paths.push(obj_path);
                    nodes.push(node);
                }
            }
        }

        for source in assembly {
            let Some(language) = AsmLanguage::of(source) else {
                return Err(CmodError::BuildFailed {
                    reason: format!(
                        "{} is not an assembly source (.S, .s or .asm)",
                        source.display()
                    ),
                });
            };
            let sanitized_source = source_stem(source);
            let obj_path = obj_dir.join(format!("{}.o", sanitized_source));
            nodes.push(BuildNode {
                id: format!("asm:{}", sanitized_source),
                kind: NodeKind::Object,
                module_name: None,
                source: Some(source.clone()),
                dependencies: Vec::new(),
                outputs: vec![obj_path.clone()],
                external_imports: Vec::new(),
                language: Some(language),
            });
            obj_paths.push(obj_path);
        }

        // Add the link node only when there are objects to link.
        // Header-only packages have no translation units and produce no objects,
        // so emitting a Link node would cause `ar` to fail on an empty file list.
        if !obj_paths.is_empty() {
            let output_name = package_name
                .map(|s| s.to_string())
                .or_else(|| graph.nodes.values().next().map(|n| n.package.clone()))
                .unwrap_or_else(|| "output".to_string());

            let link_output = match build_type {
                BuildType::Binary => {
                    build_dir.join(binary_file_name(&sanitize_name(&output_name), target))
                }
                BuildType::StaticLib => {
                    build_dir.join(format!("lib{}.a", sanitize_name(&output_name)))
                }
                BuildType::SharedLib => {
                    let ext = shared_lib_extension(target);
                    build_dir.join(format!("lib{}.{}", sanitize_name(&output_name), ext))
                }
            };

            let link_deps: Vec<String> = nodes.iter().map(|n| n.id.clone()).collect();

            nodes.push(BuildNode {
                id: "link".to_string(),
                kind: NodeKind::Link,
                module_name: None,
                source: None,
                dependencies: link_deps,
                outputs: vec![link_output],
                external_imports: Vec::new(),
                language: None,
            });
        }

        Ok(BuildPlan {
            target: target.to_string(),
            profile,
            build_type,
            nodes,
            build_dir: build_dir.to_path_buf(),
        })
    }

    /// Get the PCM paths map for use during compilation.
    pub fn pcm_paths(&self) -> BTreeMap<String, PathBuf> {
        let mut map = BTreeMap::new();
        for node in &self.nodes {
            if node.kind == NodeKind::Interface {
                if let Some(ref name) = node.module_name {
                    // First output is the PCM
                    if let Some(pcm) = node.outputs.first() {
                        map.insert(name.clone(), pcm.clone());
                    }
                }
            }
        }
        map
    }

    /// Remove files in `obj/` and `pcm/` that no node of this plan outputs:
    /// objects and BMIs of sources since deleted or renamed, or from a
    /// checkout that was elsewhere (output names encode the source path).
    /// A node's sidecars (`<output>.d`, `.json`, `.map`) are kept with it.
    /// Subdirectories that hold no output of this plan are removed whole:
    /// outputs are flat ([`sanitize_name`]), and cmod before #176 put
    /// Windows objects in such subdirectories. Returns how many files were
    /// removed.
    ///
    /// This replaces clearing both directories before every dependency
    /// build, which kept stale objects out of the `obj/` listing but also
    /// made every dependency rebuild or restore every object.
    pub fn prune_stale_outputs(&self) -> usize {
        let outputs: std::collections::HashSet<std::ffi::OsString> = self
            .nodes
            .iter()
            .filter(|n| n.kind != NodeKind::Link)
            .flat_map(|n| n.outputs.iter())
            .filter_map(|o| o.file_name().map(|f| f.to_os_string()))
            .collect();
        let belongs = |name: &std::ffi::OsStr| {
            let name = name.to_string_lossy();
            outputs.iter().any(|output| {
                let output = output.to_string_lossy();
                name == output
                    || name
                        .strip_prefix(output.as_ref())
                        .is_some_and(|rest| rest.starts_with('.'))
            })
        };

        let mut removed = 0;
        for dir in [self.build_dir.join("obj"), self.build_dir.join("pcm")] {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                let path = entry.path();
                if file_type.is_file() {
                    if !belongs(&entry.file_name()) && std::fs::remove_file(&path).is_ok() {
                        removed += 1;
                    }
                } else if file_type.is_dir()
                    && !self.nodes.iter().any(|n| {
                        n.kind != NodeKind::Link && n.outputs.iter().any(|o| o.starts_with(&path))
                    })
                {
                    let files = count_files(&path);
                    if std::fs::remove_dir_all(&path).is_ok() {
                        removed += files;
                    }
                }
            }
        }
        removed
    }

    /// Get all object file paths for linking.
    pub fn object_paths(&self) -> Vec<PathBuf> {
        let mut objs = Vec::new();
        for node in &self.nodes {
            match node.kind {
                NodeKind::Interface => {
                    // Second output is the object file
                    if let Some(obj) = node.outputs.get(1) {
                        objs.push(obj.clone());
                    }
                }
                NodeKind::Implementation | NodeKind::Object => {
                    if let Some(obj) = node.outputs.first() {
                        objs.push(obj.clone());
                    }
                }
                NodeKind::Link => {}
            }
        }
        objs
    }

    /// Module names of the interfaces `node` depends on, directly or
    /// transitively, in sorted order.
    fn interface_closure(&self, node: &BuildNode) -> BTreeSet<String> {
        let by_id: HashMap<&str, &BuildNode> =
            self.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
        let mut seen = HashSet::new();
        let mut names = BTreeSet::new();
        let mut stack: Vec<&str> = node.dependencies.iter().map(String::as_str).collect();
        while let Some(id) = stack.pop() {
            if !seen.insert(id) {
                continue;
            }
            if let Some(name) = id.strip_prefix("interface:") {
                names.insert(name.to_string());
            }
            if let Some(dep) = by_id.get(id) {
                stack.extend(dep.dependencies.iter().map(String::as_str));
            }
        }
        names
    }

    /// The BMIs `node` is compiled against, sorted by module name: those of
    /// the interfaces of this plan it depends on, directly or through one
    /// (importing a module that re-exports another, `export import :part;`,
    /// needs that one's BMI too), and every BMI in `external`, those of the
    /// dependencies, which are built before this plan runs. An external BMI
    /// replaces one of this plan's of the same name. An assembly unit gets
    /// none.
    ///
    /// The build and [`BuildPlan::compile_commands`] both take a unit's BMIs
    /// from here, so the database lists the command the build runs
    /// (ADR 0005, section 5). The set does not depend on which BMIs happen
    /// to be on disk when the unit compiles.
    pub fn unit_bmis(
        &self,
        node: &BuildNode,
        external: &HashMap<String, PathBuf>,
    ) -> Vec<(String, PathBuf)> {
        if node.is_assembly() {
            return Vec::new();
        }
        let pcm_paths = self.pcm_paths();
        let mut bmis: BTreeMap<String, PathBuf> = self
            .interface_closure(node)
            .into_iter()
            .filter_map(|name| {
                let path = pcm_paths.get(&name)?.clone();
                Some((name, path))
            })
            .collect();
        bmis.extend(
            external
                .iter()
                .map(|(name, path)| (name.clone(), path.clone())),
        );
        bmis.into_iter().collect()
    }

    /// Generate a compile_commands.json-compatible list from this build plan.
    ///
    /// Each entry corresponds to a compilation step (interface,
    /// implementation, object or assembly node). Its arguments are the
    /// command the build runs for that unit, from the backend's
    /// [`CompilerBackend::unit_commands`] (ADR 0005): for a module
    /// interface under Clang, the first of its two commands, the one that
    /// reads the source. `external` holds the dependencies' BMIs, as the
    /// build's runner is given them; each unit gets the BMIs of
    /// [`BuildPlan::unit_bmis`], as in the build. Fails when the backend
    /// cannot build a unit (assembly for another compiler, MSVC without
    /// ml64).
    pub fn compile_commands(
        &self,
        backend: &dyn CompilerBackend,
        project_root: &Path,
        external: &HashMap<String, PathBuf>,
    ) -> Result<Vec<CompileCommand>, CmodError> {
        let mut commands = Vec::new();

        for node in &self.nodes {
            let Some(source) = node.source.as_ref() else {
                continue; // link nodes
            };
            let Some(unit) = node.compile_unit() else {
                continue;
            };
            let owned = self.unit_bmis(node, external);
            let bmis: Vec<(&str, &Path)> = owned
                .iter()
                .map(|(name, path)| (name.as_str(), path.as_path()))
                .collect();
            let unit = CompileUnit {
                bmis: &bmis,
                ..unit
            };
            let arguments = backend
                .unit_commands(&unit)?
                .first()
                .map(UnitCommand::argv)
                .unwrap_or_default();

            let output = node.outputs.first().cloned().unwrap_or_default();

            commands.push(CompileCommand {
                directory: project_root.display().to_string(),
                file: source.display().to_string(),
                arguments,
                output: output.display().to_string(),
            });
        }

        Ok(commands)
    }
}

/// A single entry in a compile_commands.json compilation database.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompileCommand {
    /// The working directory for the compilation.
    pub directory: String,
    /// The source file being compiled.
    pub file: String,
    /// The full compiler invocation as an argument list.
    pub arguments: Vec<String>,
    /// The output file path.
    pub output: String,
}

/// Determine the shared library file extension from a target triple.
/// The file name of a program called `name` built for `target`: with
/// `.exe` on Windows, where Explorer, `cmd` and PowerShell run a program
/// only by that extension, as CMake and Cargo name them.
pub fn binary_file_name(name: &str, target: &str) -> String {
    if target.contains("windows") {
        format!("{}.exe", name)
    } else {
        name.to_string()
    }
}

fn shared_lib_extension(target: &str) -> &'static str {
    if target.contains("apple") || target.contains("darwin") {
        "dylib"
    } else if target.contains("windows") {
        "dll"
    } else {
        "so"
    }
}

/// The longest name [`source_stem`] gives a source's outputs, before
/// their extensions (`.o`, `.o.d`, `.o.json`).
const MAX_SOURCE_STEM: usize = 96;

/// How much of a long [`sanitize_name`] [`source_stem`] keeps, from its end.
const SOURCE_STEM_TAIL: usize = 64;

/// The name, in `obj/`, of the outputs of the unit `source`: its path
/// through [`sanitize_name`], or, when that is longer than
/// [`MAX_SOURCE_STEM`], its last [`SOURCE_STEM_TAIL`] characters, `-`, and
/// 16 hex digits of the SHA-256 of the whole sanitized path. The name
/// encodes the full path, so a source deep in the file system, such as a
/// git dependency's under a project's `build/deps/`, would otherwise give a
/// name longer than the 255 bytes file systems allow, and on Windows a path
/// longer than 260 characters. Code that predicts a plan's object names or
/// node ids must use this too.
pub fn source_stem(source: &Path) -> String {
    use sha2::{Digest, Sha256};
    let full = sanitize_name(&source.display().to_string());
    if full.len() <= MAX_SOURCE_STEM {
        return full;
    }
    let hash = format!("{:x}", Sha256::digest(full.as_bytes()));
    let mut start = full.len() - SOURCE_STEM_TAIL;
    while !full.is_char_boundary(start) {
        start += 1;
    }
    format!("{}-{}", &full[start..], &hash[..16])
}

/// Sanitize a module name or source path for use as one file name: `.`,
/// `:` and both path separators become `_`, so an output is a direct child
/// of `obj/` or `pcm/` on every platform (#176). Code that predicts a
/// plan's output names or node ids must use this too.
pub fn sanitize_name(name: &str) -> String {
    name.replace(['.', ':', '/', '\\'], "_")
}

/// Files under `dir`, at any depth. Symlinks are counted, not followed.
fn count_files(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| match entry.file_type() {
            Ok(t) if t.is_dir() => count_files(&entry.path()),
            _ => 1,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{ModuleGraph, ModuleNode};
    use cmod_core::types::ModuleUnitKind;

    #[test]
    fn test_prune_stale_outputs_keeps_plan_outputs_and_sidecars() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut graph = ModuleGraph::new();
        graph.add_node(ModuleNode {
            id: "m".to_string(),
            name: "local.m".to_string(),
            kind: ModuleUnitKind::InterfaceUnit,
            source: PathBuf::from("src/m.cppm"),
            package: "test".to_string(),
            imports: vec![],
            partition_of: None,
        });
        let plan = BuildPlan::from_graph(
            &graph,
            tmp.path(),
            "x86_64-unknown-linux-gnu",
            Profile::Debug,
            BuildType::StaticLib,
            Some("test"),
            "pcm",
        )
        .unwrap();

        let obj = tmp.path().join("obj");
        let pcm = tmp.path().join("pcm");
        std::fs::create_dir_all(&obj).unwrap();
        std::fs::create_dir_all(&pcm).unwrap();
        for keep in [
            obj.join("local_m.o"),
            obj.join("local_m.o.d"),
            pcm.join("local_m.pcm"),
            pcm.join("local_m.pcm.map"),
        ] {
            std::fs::write(&keep, "").unwrap();
        }
        for stale in [
            obj.join("_old_checkout_src_gone_cpp.o"),
            obj.join("_old_checkout_src_gone_cpp.o.d"),
            obj.join("local_m.obj"),
            pcm.join("local_old.pcm"),
        ] {
            std::fs::write(&stale, "").unwrap();
        }

        assert_eq!(plan.prune_stale_outputs(), 4);
        let mut left: Vec<String> = std::fs::read_dir(&obj)
            .unwrap()
            .chain(std::fs::read_dir(&pcm).unwrap())
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(
            left,
            vec!["local_m.o", "local_m.o.d", "local_m.pcm", "local_m.pcm.map"]
        );
    }

    /// A binary plan over `sources`, each a non-module unit, as a build of a
    /// package with those sources would make it.
    fn legacy_plan(build_dir: &Path, sources: &[PathBuf]) -> BuildPlan {
        let mut graph = ModuleGraph::new();
        for (i, source) in sources.iter().enumerate() {
            graph.add_node(ModuleNode {
                id: format!("u{i}"),
                name: "test".to_string(),
                kind: ModuleUnitKind::LegacyUnit,
                source: source.clone(),
                package: "test".to_string(),
                imports: vec![],
                partition_of: None,
            });
        }
        BuildPlan::from_graph(
            &graph,
            build_dir,
            "x86_64-unknown-linux-gnu",
            Profile::Debug,
            BuildType::Binary,
            Some("test"),
            "pcm",
        )
        .unwrap()
    }

    /// A program built for Windows is `<name>.exe`, elsewhere `<name>`;
    /// libraries keep their names.
    #[test]
    fn test_binary_is_exe_on_windows_targets() {
        let mut graph = ModuleGraph::new();
        graph.add_node(ModuleNode {
            id: "u0".to_string(),
            name: "main".to_string(),
            kind: ModuleUnitKind::LegacyUnit,
            source: PathBuf::from("src/main.cpp"),
            package: "app".to_string(),
            imports: vec![],
            partition_of: None,
        });
        let link_output = |target: &str, build_type| {
            let plan = BuildPlan::from_graph(
                &graph,
                Path::new("build"),
                target,
                Profile::Debug,
                build_type,
                Some("my.app"),
                "pcm",
            )
            .unwrap();
            let link = plan
                .nodes
                .iter()
                .find(|n| n.kind == NodeKind::Link)
                .unwrap();
            link.outputs[0].clone()
        };
        let win = "x86_64-pc-windows-msvc";
        assert_eq!(
            link_output(win, BuildType::Binary),
            Path::new("build").join("my_app.exe")
        );
        assert_eq!(
            link_output("aarch64-pc-windows-msvc", BuildType::Binary),
            Path::new("build").join("my_app.exe")
        );
        assert_eq!(
            link_output("x86_64-unknown-linux-gnu", BuildType::Binary),
            Path::new("build").join("my_app")
        );
        assert_eq!(
            link_output("arm64-apple-darwin", BuildType::Binary),
            Path::new("build").join("my_app")
        );
        assert_eq!(
            link_output(win, BuildType::StaticLib),
            Path::new("build").join("libmy_app.a")
        );
        assert_eq!(binary_file_name("t", win), "t.exe");
        assert_eq!(binary_file_name("t", "x86_64-unknown-linux-gnu"), "t");
    }

    /// #176: the object of a source since removed is pruned. The sources
    /// are native absolute paths, so on Windows they carry drive letters
    /// and backslashes, as a real build's do.
    #[test]
    fn test_prune_removes_object_of_removed_source() {
        let tmp = tempfile::TempDir::new().unwrap();
        let src = tmp.path().join("src").join("x86");
        let kept = src.join("kept.cpp");
        let gone = src.join("gone.cpp");
        let build_dir = tmp.path().join("build").join("debug");

        let before = legacy_plan(&build_dir, &[kept.clone(), gone.clone()]);
        for output in before.object_paths() {
            std::fs::create_dir_all(output.parent().unwrap()).unwrap();
            std::fs::write(&output, "").unwrap();
            std::fs::write(crate::depfile::depfile_path(&output, "d"), "").unwrap();
        }
        let obj = build_dir.join("obj");
        let files = |dir: &Path| -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(dir)
                .unwrap()
                .map(|e| {
                    let e = e.unwrap();
                    assert!(e.file_type().unwrap().is_file(), "{:?}", e.path());
                    e.file_name().to_string_lossy().into_owned()
                })
                .collect();
            names.sort();
            names
        };
        assert_eq!(files(&obj).len(), 4, "objects and depfiles, all flat");

        let after = legacy_plan(&build_dir, std::slice::from_ref(&kept));
        assert_eq!(after.prune_stale_outputs(), 2);
        let kept_obj = after.object_paths()[0].clone();
        let kept_name = kept_obj.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(
            files(&obj),
            vec![kept_name.clone(), format!("{kept_name}.d")]
        );
    }

    /// cmod before #176 put a Windows unit's object in subdirectories of
    /// `obj/` (`obj/C__p/src/gone_cpp.o`). No output of a plan is in one
    /// now, so the first build removes them, and their objects are never
    /// linked.
    #[test]
    fn test_prune_removes_legacy_nested_output_directories() {
        let tmp = tempfile::TempDir::new().unwrap();
        let build_dir = tmp.path().to_path_buf();
        let plan = legacy_plan(&build_dir, &[PathBuf::from("src/main.cpp")]);
        let obj = build_dir.join("obj");
        let nested = obj.join("C__p").join("src");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir_all(build_dir.join("pcm").join("old")).unwrap();
        for stale in [
            nested.join("gone_cpp.o"),
            nested.join("gone_cpp.o.d"),
            // A name a flat output also has: a nested file is stale even so.
            nested.join("src_main_cpp.o"),
            obj.join("C__p").join("x_cpp.o"),
        ] {
            std::fs::write(&stale, "").unwrap();
        }
        std::fs::write(obj.join("src_main_cpp.o"), "").unwrap();

        assert_eq!(plan.prune_stale_outputs(), 4);
        let left: Vec<String> = std::fs::read_dir(&obj)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, vec!["src_main_cpp.o"]);
        assert!(!build_dir.join("pcm").join("old").exists());
    }

    #[test]
    fn test_build_plan_bmi_extension_flows_into_outputs() {
        // #75: a non-Clang backend's BMI extension must shape plan outputs.
        let mut graph = ModuleGraph::new();
        graph.add_node(ModuleNode {
            id: "m".to_string(),
            name: "m".to_string(),
            kind: ModuleUnitKind::InterfaceUnit,
            source: PathBuf::from("src/m.ixx"),
            package: "test".to_string(),
            imports: vec![],
            partition_of: None,
        });

        let plan = BuildPlan::from_graph(
            &graph,
            &PathBuf::from("/tmp/build"),
            "x86_64-pc-windows-msvc",
            Profile::Debug,
            BuildType::Binary,
            None,
            "ifc",
        )
        .unwrap();

        let bmi = plan.pcm_paths().get("m").cloned().expect("bmi path");
        assert_eq!(bmi.extension().and_then(|e| e.to_str()), Some("ifc"));
        // Objects keep their extension regardless of BMI format
        assert!(plan
            .object_paths()
            .iter()
            .all(|o| o.extension().and_then(|e| e.to_str()) == Some("o")));
    }

    #[test]
    fn test_build_plan_single_module() {
        let mut graph = ModuleGraph::new();
        graph.add_node(ModuleNode {
            id: "mymod".to_string(),
            name: "mymod".to_string(),
            kind: ModuleUnitKind::InterfaceUnit,
            source: PathBuf::from("src/lib.cppm"),
            package: "test".to_string(),
            imports: vec![],
            partition_of: None,
        });

        let plan = BuildPlan::from_graph(
            &graph,
            &PathBuf::from("/tmp/build"),
            "x86_64-unknown-linux-gnu",
            Profile::Debug,
            BuildType::Binary,
            None,
            "pcm",
        )
        .unwrap();

        // Should have: 1 interface node + 1 link node
        assert_eq!(plan.nodes.len(), 2);
        assert_eq!(plan.nodes[0].kind, NodeKind::Interface);
        assert_eq!(plan.nodes[1].kind, NodeKind::Link);
    }

    #[test]
    fn test_build_plan_with_deps() {
        let mut graph = ModuleGraph::new();
        graph.add_node(ModuleNode {
            id: "base".to_string(),
            name: "base".to_string(),
            kind: ModuleUnitKind::InterfaceUnit,
            source: PathBuf::from("src/base.cppm"),
            package: "test".to_string(),
            imports: vec![],
            partition_of: None,
        });
        graph.add_node(ModuleNode {
            id: "app".to_string(),
            name: "app".to_string(),
            kind: ModuleUnitKind::InterfaceUnit,
            source: PathBuf::from("src/app.cppm"),
            package: "test".to_string(),
            imports: vec!["base".to_string()],
            partition_of: None,
        });

        let plan = BuildPlan::from_graph(
            &graph,
            &PathBuf::from("/tmp/build"),
            "x86_64-unknown-linux-gnu",
            Profile::Debug,
            BuildType::Binary,
            None,
            "pcm",
        )
        .unwrap();

        // base (interface) + app (interface) + link
        assert_eq!(plan.nodes.len(), 3);
        // base should come before app
        assert_eq!(plan.nodes[0].module_name.as_deref(), Some("base"));
        assert_eq!(plan.nodes[1].module_name.as_deref(), Some("app"));
        // app should depend on base
        assert!(plan.nodes[1]
            .dependencies
            .contains(&"interface:base".to_string()));
    }

    #[test]
    fn test_pcm_paths() {
        let mut graph = ModuleGraph::new();
        graph.add_node(ModuleNode {
            id: "mod_a".to_string(),
            name: "mod_a".to_string(),
            kind: ModuleUnitKind::InterfaceUnit,
            source: PathBuf::from("src/a.cppm"),
            package: "test".to_string(),
            imports: vec![],
            partition_of: None,
        });

        let plan = BuildPlan::from_graph(
            &graph,
            &PathBuf::from("/tmp/build"),
            "x86_64-unknown-linux-gnu",
            Profile::Debug,
            BuildType::Binary,
            None,
            "pcm",
        )
        .unwrap();

        let pcms = plan.pcm_paths();
        assert!(pcms.contains_key("mod_a"));
    }

    #[test]
    fn test_sanitize_name() {
        assert_eq!(sanitize_name("github.fmtlib.fmt"), "github_fmtlib_fmt");
        assert_eq!(sanitize_name("mod:partition"), "mod_partition");
        assert_eq!(sanitize_name("simple"), "simple");
        assert_eq!(sanitize_name("a/b/c"), "a_b_c");
    }

    /// #176: a Windows path's backslashes are separators too, so the name
    /// is one flat file name on every platform.
    #[test]
    fn test_source_stem_bounds_long_paths() {
        // Short paths keep the plain sanitized name, as before.
        assert_eq!(source_stem(Path::new("/p/src/a.cpp")), "_p_src_a_cpp");
        let deep = "/Users/someone/Documents/work/company-projects/platform-team/\
                    my-project/build/deps/llvm-tblgen/llvm/utils/TableGen/Common/\
                    GlobalISel/GlobalISelMatchTableExecutorEmitter.cpp";
        let stem = source_stem(Path::new(deep));
        let full = sanitize_name(deep);
        assert!(full.len() > MAX_SOURCE_STEM);
        assert_eq!(stem.len(), SOURCE_STEM_TAIL + 1 + 16);
        assert_eq!(
            &stem[..SOURCE_STEM_TAIL],
            &full[full.len() - SOURCE_STEM_TAIL..]
        );
        assert!(stem.contains("GlobalISelMatchTableExecutorEmitter_cpp-"));
        // Deterministic, and distinct for paths that share their tail.
        assert_eq!(stem, source_stem(Path::new(deep)));
        let other = deep.replace("my-project", "my-project2");
        let other_stem = source_stem(Path::new(&other));
        assert_ne!(stem, other_stem);
        assert_eq!(stem[..SOURCE_STEM_TAIL], other_stem[..SOURCE_STEM_TAIL]);
        // A tail that would start inside a multi-byte character starts after it.
        let wide = format!("/{}/a{}.cpp", "d".repeat(100), "é".repeat(40));
        let wide_stem = source_stem(Path::new(&wide));
        assert!(wide_stem.len() <= SOURCE_STEM_TAIL + 1 + 16);
        assert!(wide_stem.starts_with('é') || wide_stem.starts_with('_'));
    }

    #[test]
    fn test_sanitize_name_flattens_backslash_paths() {
        assert_eq!(sanitize_name(r"C:\b3\src\a.asm"), "C__b3_src_a_asm");
        assert_eq!(sanitize_name(r"src\x86\b.cpp"), "src_x86_b_cpp");
        assert_eq!(sanitize_name(r"C:\mixed/sep\c.S"), "C__mixed_sep_c_S");
    }

    /// The object, BMI and (so) sidecar of every unit is a direct child of
    /// `obj/` or `pcm/`, whatever the separators in its source path.
    #[test]
    fn test_plan_outputs_are_flat_for_backslash_sources() {
        let mut graph = ModuleGraph::new();
        for (id, kind, source) in [
            ("i", ModuleUnitKind::InterfaceUnit, r"C:\p\src\m.cppm"),
            (
                "m",
                ModuleUnitKind::ImplementationUnit,
                r"C:\p\src\impl\m.cpp",
            ),
            ("l", ModuleUnitKind::LegacyUnit, r"C:\p\src\legacy\main.cpp"),
        ] {
            graph.add_node(ModuleNode {
                id: id.to_string(),
                name: "local.m".to_string(),
                kind,
                source: PathBuf::from(source),
                package: "test".to_string(),
                imports: vec![],
                partition_of: None,
            });
        }
        let build_dir = PathBuf::from("build");
        let plan = BuildPlan::from_graph_with_assembly(
            &graph,
            &build_dir,
            "x86_64-pc-windows-msvc",
            Profile::Debug,
            BuildType::Binary,
            Some("test"),
            "ifc",
            &[PathBuf::from(r"C:\p\src\x86\f.asm")],
        )
        .unwrap();

        let mut names = Vec::new();
        for node in plan.nodes.iter().filter(|n| n.kind != NodeKind::Link) {
            for output in &node.outputs {
                let parent = output.parent().unwrap();
                assert!(
                    parent == build_dir.join("obj") || parent == build_dir.join("pcm"),
                    "{} is not directly in obj/ or pcm/",
                    output.display()
                );
                names.push(output.file_name().unwrap().to_string_lossy().into_owned());
            }
            assert!(!node.id.contains('\\'), "{}", node.id);
        }
        names.sort();
        assert_eq!(
            names,
            vec![
                "C__p_src_impl_m_cpp.o",
                "C__p_src_legacy_main_cpp.o",
                "C__p_src_x86_f_asm.o",
                "local_m.ifc",
                "local_m.o",
            ]
        );
    }

    #[test]
    fn test_build_plan_static_lib() {
        let mut graph = ModuleGraph::new();
        graph.add_node(ModuleNode {
            id: "mylib".to_string(),
            name: "mylib".to_string(),
            kind: ModuleUnitKind::InterfaceUnit,
            source: PathBuf::from("src/lib.cppm"),
            package: "test".to_string(),
            imports: vec![],
            partition_of: None,
        });

        let plan = BuildPlan::from_graph(
            &graph,
            &PathBuf::from("/tmp/build"),
            "x86_64-unknown-linux-gnu",
            Profile::Release,
            BuildType::StaticLib,
            None,
            "pcm",
        )
        .unwrap();

        assert_eq!(plan.build_type, BuildType::StaticLib);
        assert_eq!(plan.profile, Profile::Release);
        // Link node output should be a .a file
        let link_node = plan.nodes.last().unwrap();
        assert_eq!(link_node.kind, NodeKind::Link);
        let output_path = link_node.outputs[0].to_str().unwrap();
        assert!(
            output_path.ends_with(".a"),
            "Expected .a output: {}",
            output_path
        );
    }

    #[test]
    fn test_build_plan_shared_lib() {
        let mut graph = ModuleGraph::new();
        graph.add_node(ModuleNode {
            id: "mylib".to_string(),
            name: "mylib".to_string(),
            kind: ModuleUnitKind::InterfaceUnit,
            source: PathBuf::from("src/lib.cppm"),
            package: "test".to_string(),
            imports: vec![],
            partition_of: None,
        });

        let plan = BuildPlan::from_graph(
            &graph,
            &PathBuf::from("/tmp/build"),
            "x86_64-unknown-linux-gnu",
            Profile::Debug,
            BuildType::SharedLib,
            None,
            "pcm",
        )
        .unwrap();

        let link_node = plan.nodes.last().unwrap();
        let output_path = link_node.outputs[0].to_str().unwrap();
        assert!(
            output_path.ends_with(".so"),
            "Expected .so output for Linux target: {}",
            output_path
        );
    }

    #[test]
    fn test_build_plan_implementation_unit() {
        let mut graph = ModuleGraph::new();
        graph.add_node(ModuleNode {
            id: "iface".to_string(),
            name: "iface".to_string(),
            kind: ModuleUnitKind::InterfaceUnit,
            source: PathBuf::from("src/iface.cppm"),
            package: "test".to_string(),
            imports: vec![],
            partition_of: None,
        });
        graph.add_node(ModuleNode {
            id: "impl_unit".to_string(),
            name: "impl_unit".to_string(),
            kind: ModuleUnitKind::ImplementationUnit,
            source: PathBuf::from("src/impl.cpp"),
            package: "test".to_string(),
            imports: vec!["iface".to_string()],
            partition_of: None,
        });

        let plan = BuildPlan::from_graph(
            &graph,
            &PathBuf::from("/tmp/build"),
            "x86_64-unknown-linux-gnu",
            Profile::Debug,
            BuildType::Binary,
            None,
            "pcm",
        )
        .unwrap();

        // interface + implementation + link = 3 nodes
        assert_eq!(plan.nodes.len(), 3);
        assert_eq!(plan.nodes[0].kind, NodeKind::Interface);
        assert_eq!(plan.nodes[1].kind, NodeKind::Implementation);
        assert_eq!(plan.nodes[2].kind, NodeKind::Link);

        // Implementation should depend on interface
        assert!(plan.nodes[1]
            .dependencies
            .contains(&"interface:iface".to_string()));
    }

    #[test]
    fn test_build_plan_legacy_unit() {
        let mut graph = ModuleGraph::new();
        graph.add_node(ModuleNode {
            id: "main".to_string(),
            name: "main".to_string(),
            kind: ModuleUnitKind::LegacyUnit,
            source: PathBuf::from("src/main.cpp"),
            package: "test".to_string(),
            imports: vec![],
            partition_of: None,
        });

        let plan = BuildPlan::from_graph(
            &graph,
            &PathBuf::from("/tmp/build"),
            "x86_64-unknown-linux-gnu",
            Profile::Debug,
            BuildType::Binary,
            None,
            "pcm",
        )
        .unwrap();

        assert_eq!(plan.nodes.len(), 2); // object + link
        assert_eq!(plan.nodes[0].kind, NodeKind::Object);
        assert!(plan.nodes[0].dependencies.is_empty());
    }

    /// Assembly units (ADR 0005) are object nodes after the graph's, with no
    /// dependencies or module name, linked like any object; `cmod plan`'s
    /// JSON gives them a `language` and leaves it out for C and C++.
    #[test]
    fn test_build_plan_assembly_nodes() {
        let mut graph = ModuleGraph::new();
        graph.add_node(ModuleNode {
            id: "main".to_string(),
            name: "main".to_string(),
            kind: ModuleUnitKind::LegacyUnit,
            source: PathBuf::from("src/main.c"),
            package: "test".to_string(),
            imports: vec![],
            partition_of: None,
        });
        let plan = BuildPlan::from_graph_with_assembly(
            &graph,
            &PathBuf::from("/tmp/build"),
            "x86_64-unknown-linux-gnu",
            Profile::Debug,
            BuildType::Binary,
            Some("test"),
            "pcm",
            &[PathBuf::from("src/f.S"), PathBuf::from("src/g.asm")],
        )
        .unwrap();
        let ids: Vec<&str> = plan.nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "object:main:src_main_c",
                "asm:src_f_S",
                "asm:src_g_asm",
                "link"
            ]
        );
        let asm = &plan.nodes[1];
        assert_eq!(asm.kind, NodeKind::Object);
        assert_eq!(asm.language, Some(AsmLanguage::Asm));
        assert_eq!(plan.nodes[2].language, Some(AsmLanguage::Masm));
        assert!(asm.module_name.is_none() && asm.dependencies.is_empty());
        assert_eq!(
            plan.object_paths(),
            [
                PathBuf::from("/tmp/build/obj/src_main_c.o"),
                PathBuf::from("/tmp/build/obj/src_f_S.o"),
                PathBuf::from("/tmp/build/obj/src_g_asm.o"),
            ]
        );
        assert_eq!(plan.nodes[3].dependencies.len(), 3);

        let json = serde_json::to_value(&plan.nodes).unwrap();
        assert_eq!(json[1]["language"], "asm");
        assert_eq!(json[2]["language"], "masm");
        assert!(json[0].get("language").is_none(), "{}", json[0]);
    }

    /// A package with only assembly still links.
    #[test]
    fn test_build_plan_assembly_only_links() {
        let plan = BuildPlan::from_graph_with_assembly(
            &ModuleGraph::new(),
            &PathBuf::from("/tmp/build"),
            "x86_64-unknown-linux-gnu",
            Profile::Debug,
            BuildType::StaticLib,
            Some("asm-only"),
            "pcm",
            &[PathBuf::from("src/f.s")],
        )
        .unwrap();
        assert_eq!(plan.nodes.len(), 2);
        assert_eq!(
            plan.nodes[1].outputs,
            [PathBuf::from("/tmp/build/libasm-only.a")]
        );
    }

    /// `compile_commands.json` lists the command the build runs for every
    /// unit (ADR 0005, section 5): `-std=c17 -x c` for a C unit, the
    /// driver line for assembly.
    #[test]
    fn test_compile_commands_are_the_build_commands() {
        let mut graph = ModuleGraph::new();
        graph.add_node(ModuleNode {
            id: "main".to_string(),
            name: "main".to_string(),
            kind: ModuleUnitKind::LegacyUnit,
            source: PathBuf::from("src/main.c"),
            package: "test".to_string(),
            imports: vec![],
            partition_of: None,
        });
        let plan = BuildPlan::from_graph_with_assembly(
            &graph,
            &PathBuf::from("build"),
            "x86_64-unknown-linux-gnu",
            Profile::Debug,
            BuildType::Binary,
            Some("test"),
            "pcm",
            &[PathBuf::from("src/f.s")],
        )
        .unwrap();
        let backend = crate::compiler::ClangBackend::new("20", Profile::Debug);
        let commands = plan
            .compile_commands(&backend, Path::new("/p"), &HashMap::new())
            .unwrap();
        assert_eq!(commands.len(), 2);
        for (command, node) in commands.iter().zip(&plan.nodes) {
            let expected = backend
                .unit_commands(&node.compile_unit().unwrap())
                .unwrap();
            assert_eq!(command.arguments, expected[0].argv());
        }
        assert!(commands[0]
            .arguments
            .windows(3)
            .any(|w| w == ["-std=c17", "-x", "c"]));
        assert!(commands[1]
            .arguments
            .contains(&"-Wno-unused-command-line-argument".to_string()));
    }

    /// The same under GCC (#174): a C unit's entry is the C command the
    /// build runs, `-std=c17 -x c` with no C++ standard or module option.
    #[test]
    fn test_gcc_compile_commands_list_c_units_as_c() {
        let mut graph = ModuleGraph::new();
        for (id, file) in [("main", "src/main.c"), ("util", "src/util.cpp")] {
            graph.add_node(ModuleNode {
                id: id.to_string(),
                name: id.to_string(),
                kind: ModuleUnitKind::LegacyUnit,
                source: PathBuf::from(file),
                package: "test".to_string(),
                imports: vec![],
                partition_of: None,
            });
        }
        let plan = BuildPlan::from_graph(
            &graph,
            &PathBuf::from("build"),
            "x86_64-unknown-linux-gnu",
            Profile::Debug,
            BuildType::Binary,
            Some("test"),
            "gcm",
        )
        .unwrap();
        let mut backend =
            crate::compiler::GccBackend::from_config(&crate::compiler::BackendConfig {
                cxx_standard: "20".to_string(),
                ..Default::default()
            });
        backend.gxx_path = PathBuf::from("/usr/bin/g++-14");
        let commands = plan
            .compile_commands(&backend, Path::new("/p"), &HashMap::new())
            .unwrap();
        assert_eq!(commands.len(), 2);
        let args_of = |file: &str| {
            &commands
                .iter()
                .find(|c| c.file.replace('\\', "/").ends_with(file))
                .unwrap()
                .arguments
        };
        let c = args_of("src/main.c");
        assert_eq!(c[0], "/usr/bin/g++-14");
        assert!(c.windows(3).any(|w| w == ["-std=c17", "-x", "c"]), "{c:?}");
        assert!(
            !c.iter()
                .any(|a| a.starts_with("-std=c++") || a.starts_with("-fmodule")),
            "{c:?}"
        );
        let cxx = args_of("src/util.cpp");
        assert!(cxx.contains(&"-std=c++20".to_string()), "{cxx:?}");
        assert!(cxx.contains(&"-fmodules-ts".to_string()), "{cxx:?}");
        assert!(!cxx.contains(&"-x".to_string()), "{cxx:?}");
    }

    #[test]
    fn test_build_plan_legacy_unit_with_module_import() {
        let mut graph = ModuleGraph::new();
        graph.add_node(ModuleNode {
            id: "mymod".to_string(),
            name: "mymod".to_string(),
            kind: ModuleUnitKind::InterfaceUnit,
            source: PathBuf::from("src/lib.cppm"),
            package: "test".to_string(),
            imports: vec![],
            partition_of: None,
        });
        graph.add_node(ModuleNode {
            id: "main".to_string(),
            name: "main".to_string(),
            kind: ModuleUnitKind::LegacyUnit,
            source: PathBuf::from("src/main.cpp"),
            package: "test".to_string(),
            imports: vec!["mymod".to_string()],
            partition_of: None,
        });

        let plan = BuildPlan::from_graph(
            &graph,
            &PathBuf::from("/tmp/build"),
            "x86_64-unknown-linux-gnu",
            Profile::Debug,
            BuildType::Binary,
            None,
            "pcm",
        )
        .unwrap();

        // interface + object + link = 3 nodes
        assert_eq!(plan.nodes.len(), 3);
        let main_node = plan
            .nodes
            .iter()
            .find(|n| n.id == "object:main:src_main_cpp")
            .unwrap();
        assert!(main_node
            .dependencies
            .contains(&"interface:mymod".to_string()));
    }

    #[test]
    fn test_build_plan_object_paths() {
        let mut graph = ModuleGraph::new();
        graph.add_node(ModuleNode {
            id: "mod_a".to_string(),
            name: "mod_a".to_string(),
            kind: ModuleUnitKind::InterfaceUnit,
            source: PathBuf::from("src/a.cppm"),
            package: "test".to_string(),
            imports: vec![],
            partition_of: None,
        });
        graph.add_node(ModuleNode {
            id: "mod_b".to_string(),
            name: "mod_b".to_string(),
            kind: ModuleUnitKind::ImplementationUnit,
            source: PathBuf::from("src/b.cpp"),
            package: "test".to_string(),
            imports: vec!["mod_a".to_string()],
            partition_of: None,
        });

        let plan = BuildPlan::from_graph(
            &graph,
            &PathBuf::from("/tmp/build"),
            "x86_64-unknown-linux-gnu",
            Profile::Debug,
            BuildType::Binary,
            None,
            "pcm",
        )
        .unwrap();

        let objs = plan.object_paths();
        assert_eq!(objs.len(), 2); // one from interface, one from impl
    }

    #[test]
    fn test_build_plan_diamond_deps() {
        let mut graph = ModuleGraph::new();
        graph.add_node(ModuleNode {
            id: "base".to_string(),
            name: "base".to_string(),
            kind: ModuleUnitKind::InterfaceUnit,
            source: PathBuf::from("src/base.cppm"),
            package: "test".to_string(),
            imports: vec![],
            partition_of: None,
        });
        graph.add_node(ModuleNode {
            id: "left".to_string(),
            name: "left".to_string(),
            kind: ModuleUnitKind::InterfaceUnit,
            source: PathBuf::from("src/left.cppm"),
            package: "test".to_string(),
            imports: vec!["base".to_string()],
            partition_of: None,
        });
        graph.add_node(ModuleNode {
            id: "right".to_string(),
            name: "right".to_string(),
            kind: ModuleUnitKind::InterfaceUnit,
            source: PathBuf::from("src/right.cppm"),
            package: "test".to_string(),
            imports: vec!["base".to_string()],
            partition_of: None,
        });
        graph.add_node(ModuleNode {
            id: "top".to_string(),
            name: "top".to_string(),
            kind: ModuleUnitKind::InterfaceUnit,
            source: PathBuf::from("src/top.cppm"),
            package: "test".to_string(),
            imports: vec!["left".to_string(), "right".to_string()],
            partition_of: None,
        });

        let plan = BuildPlan::from_graph(
            &graph,
            &PathBuf::from("/tmp/build"),
            "x86_64-unknown-linux-gnu",
            Profile::Debug,
            BuildType::Binary,
            None,
            "pcm",
        )
        .unwrap();

        // 4 interface nodes + 1 link = 5
        assert_eq!(plan.nodes.len(), 5);

        // top depends on left and right
        let top_node = plan
            .nodes
            .iter()
            .find(|n| n.module_name.as_deref() == Some("top"))
            .unwrap();
        assert!(top_node
            .dependencies
            .contains(&"interface:left".to_string()));
        assert!(top_node
            .dependencies
            .contains(&"interface:right".to_string()));
    }

    #[test]
    fn test_compile_commands_generation() {
        let mut graph = ModuleGraph::new();
        graph.add_node(ModuleNode {
            id: "base".to_string(),
            name: "base".to_string(),
            kind: ModuleUnitKind::InterfaceUnit,
            source: PathBuf::from("src/base.cppm"),
            package: "test".to_string(),
            imports: vec![],
            partition_of: None,
        });
        graph.add_node(ModuleNode {
            id: "app".to_string(),
            name: "app".to_string(),
            kind: ModuleUnitKind::ImplementationUnit,
            source: PathBuf::from("src/app.cpp"),
            package: "test".to_string(),
            imports: vec!["base".to_string()],
            partition_of: None,
        });

        let plan = BuildPlan::from_graph(
            &graph,
            &PathBuf::from("/tmp/build"),
            "x86_64-unknown-linux-gnu",
            Profile::Debug,
            BuildType::Binary,
            None,
            "pcm",
        )
        .unwrap();

        let backend = crate::compiler::ClangBackend::new("20", Profile::Debug);
        let commands = plan
            .compile_commands(&backend, Path::new("/project"), &HashMap::new())
            .unwrap();

        // Should have 2 entries (interface + implementation), not the link node
        assert_eq!(commands.len(), 2);
        assert_eq!(commands[0].directory, "/project");
        assert_eq!(commands[0].file, "src/base.cppm");
        assert!(commands[0].arguments.contains(&"--precompile".to_string()));
        assert_eq!(commands[1].file, "src/app.cpp");
        assert!(commands[1].arguments.contains(&"-c".to_string()));
    }

    /// A TU importing `mid`, which imports `base`, gets both BMIs: clang
    /// needs the BMIs of re-exported modules too.
    #[test]
    fn test_compile_commands_pass_transitive_bmis() {
        let mut graph = ModuleGraph::new();
        for (name, kind, imports) in [
            ("base", ModuleUnitKind::InterfaceUnit, vec![]),
            (
                "mid",
                ModuleUnitKind::InterfaceUnit,
                vec!["base".to_string()],
            ),
            ("app", ModuleUnitKind::LegacyUnit, vec!["mid".to_string()]),
        ] {
            graph.add_node(ModuleNode {
                id: name.to_string(),
                name: name.to_string(),
                kind,
                source: PathBuf::from(format!("src/{}.cppm", name)),
                package: "test".to_string(),
                imports,
                partition_of: None,
            });
        }
        let plan = BuildPlan::from_graph(
            &graph,
            &PathBuf::from("/tmp/build"),
            "x86_64-unknown-linux-gnu",
            Profile::Debug,
            BuildType::Binary,
            None,
            "pcm",
        )
        .unwrap();
        let backend = crate::compiler::ClangBackend::new("20", Profile::Debug);
        let commands = plan
            .compile_commands(&backend, Path::new("/project"), &HashMap::new())
            .unwrap();
        let app = commands.iter().find(|c| c.file == "src/app.cppm").unwrap();
        let module_files: Vec<&String> = app
            .arguments
            .iter()
            .filter(|a| a.starts_with("-fmodule-file="))
            .collect();
        assert_eq!(module_files.len(), 2, "{:?}", app.arguments);
        assert!(module_files[0].starts_with("-fmodule-file=base="));
        assert!(module_files[1].starts_with("-fmodule-file=mid="));
    }

    /// A unit's BMIs are its interface closure and every dependency BMI,
    /// sorted by name, and nothing else of the plan's: an interface that
    /// imports nothing of the package gets none of its BMIs, whatever is
    /// on disk. The database lists the same set.
    #[test]
    fn test_unit_bmis_are_the_closure_and_the_dependencies() {
        let mut graph = ModuleGraph::new();
        for (name, kind, imports) in [
            ("m", ModuleUnitKind::InterfaceUnit, vec![]),
            ("n", ModuleUnitKind::InterfaceUnit, vec![]),
            (
                "use_m",
                ModuleUnitKind::LegacyUnit,
                vec!["m".to_string(), "dep".to_string()],
            ),
        ] {
            graph.add_node(ModuleNode {
                id: name.to_string(),
                name: name.to_string(),
                kind,
                source: PathBuf::from(format!("src/{}.cpp", name)),
                package: "test".to_string(),
                imports,
                partition_of: None,
            });
        }
        let plan = BuildPlan::from_graph(
            &graph,
            &PathBuf::from("/tmp/build"),
            "x86_64-unknown-linux-gnu",
            Profile::Debug,
            BuildType::Binary,
            None,
            "pcm",
        )
        .unwrap();
        let external = HashMap::from([
            ("zdep".to_string(), PathBuf::from("/d/zdep.pcm")),
            ("dep".to_string(), PathBuf::from("/d/dep.pcm")),
        ]);
        let names = |file: &str| -> Vec<String> {
            let node = plan
                .nodes
                .iter()
                .find(|n| n.source.as_deref() == Some(Path::new(file)))
                .unwrap();
            plan.unit_bmis(node, &external)
                .into_iter()
                .map(|(name, _)| name)
                .collect()
        };
        assert_eq!(names("src/n.cpp"), ["dep", "zdep"]);
        assert_eq!(names("src/use_m.cpp"), ["dep", "m", "zdep"]);

        let backend = crate::compiler::ClangBackend::new("20", Profile::Debug);
        let commands = plan
            .compile_commands(&backend, Path::new("/project"), &external)
            .unwrap();
        let n = commands.iter().find(|c| c.file == "src/n.cpp").unwrap();
        let module_files: Vec<&String> = n
            .arguments
            .iter()
            .filter(|a| a.starts_with("-fmodule-file="))
            .collect();
        assert_eq!(
            module_files,
            [
                "-fmodule-file=dep=/d/dep.pcm",
                "-fmodule-file=zdep=/d/zdep.pcm"
            ]
        );
    }

    #[test]
    fn test_compile_commands_json_roundtrip() {
        let mut graph = ModuleGraph::new();
        graph.add_node(ModuleNode {
            id: "mymod".to_string(),
            name: "mymod".to_string(),
            kind: ModuleUnitKind::InterfaceUnit,
            source: PathBuf::from("src/lib.cppm"),
            package: "test".to_string(),
            imports: vec![],
            partition_of: None,
        });

        let plan = BuildPlan::from_graph(
            &graph,
            &PathBuf::from("/tmp/build"),
            "x86_64-unknown-linux-gnu",
            Profile::Debug,
            BuildType::Binary,
            None,
            "pcm",
        )
        .unwrap();

        let backend = crate::compiler::ClangBackend::new("20", Profile::Debug);
        let commands = plan
            .compile_commands(&backend, Path::new("/project"), &HashMap::new())
            .unwrap();

        let json = serde_json::to_string_pretty(&commands).unwrap();
        let parsed: Vec<CompileCommand> = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].file, "src/lib.cppm");
    }

    #[test]
    fn test_compile_commands_skips_link_node() {
        let mut graph = ModuleGraph::new();
        graph.add_node(ModuleNode {
            id: "main".to_string(),
            name: "main".to_string(),
            kind: ModuleUnitKind::LegacyUnit,
            source: PathBuf::from("src/main.cpp"),
            package: "test".to_string(),
            imports: vec![],
            partition_of: None,
        });

        let plan = BuildPlan::from_graph(
            &graph,
            &PathBuf::from("/tmp/build"),
            "x86_64-unknown-linux-gnu",
            Profile::Debug,
            BuildType::Binary,
            None,
            "pcm",
        )
        .unwrap();

        // plan has 2 nodes: object + link
        assert_eq!(plan.nodes.len(), 2);

        let backend = crate::compiler::ClangBackend::new("20", Profile::Debug);
        let commands = plan
            .compile_commands(&backend, Path::new("/project"), &HashMap::new())
            .unwrap();

        // Should only have 1 entry (the object node, not the link)
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].file, "src/main.cpp");
    }

    #[test]
    fn test_build_plan_package_name_override() {
        let mut graph = ModuleGraph::new();
        graph.add_node(ModuleNode {
            id: "mymod".to_string(),
            name: "mymod".to_string(),
            kind: ModuleUnitKind::InterfaceUnit,
            source: PathBuf::from("src/lib.cppm"),
            package: "test".to_string(),
            imports: vec![],
            partition_of: None,
        });

        let plan = BuildPlan::from_graph(
            &graph,
            &PathBuf::from("/tmp/build"),
            "x86_64-unknown-linux-gnu",
            Profile::Release,
            BuildType::StaticLib,
            Some("my-library"),
            "pcm",
        )
        .unwrap();

        let link_node = plan.nodes.last().unwrap();
        assert_eq!(link_node.kind, NodeKind::Link);
        let output_path = link_node.outputs[0].to_str().unwrap();
        assert!(
            output_path.ends_with("libmy-library.a"),
            "Expected libmy-library.a, got: {}",
            output_path
        );
    }

    #[test]
    fn test_compile_commands_includes_dep_pcm_refs() {
        let mut graph = ModuleGraph::new();
        graph.add_node(ModuleNode {
            id: "base".to_string(),
            name: "base".to_string(),
            kind: ModuleUnitKind::InterfaceUnit,
            source: PathBuf::from("src/base.cppm"),
            package: "test".to_string(),
            imports: vec![],
            partition_of: None,
        });
        graph.add_node(ModuleNode {
            id: "derived".to_string(),
            name: "derived".to_string(),
            kind: ModuleUnitKind::InterfaceUnit,
            source: PathBuf::from("src/derived.cppm"),
            package: "test".to_string(),
            imports: vec!["base".to_string()],
            partition_of: None,
        });

        let plan = BuildPlan::from_graph(
            &graph,
            &PathBuf::from("/tmp/build"),
            "x86_64-unknown-linux-gnu",
            Profile::Debug,
            BuildType::Binary,
            None,
            "pcm",
        )
        .unwrap();

        let backend = crate::compiler::ClangBackend::new("20", Profile::Debug);
        let commands = plan
            .compile_commands(&backend, Path::new("/project"), &HashMap::new())
            .unwrap();

        assert_eq!(commands.len(), 2);
        // The derived module command should have a -fmodule-file reference to base
        let derived_cmd = &commands[1];
        assert!(
            derived_cmd
                .arguments
                .iter()
                .any(|a| a.starts_with("-fmodule-file=base=")),
            "derived command should reference base PCM"
        );
    }
}
