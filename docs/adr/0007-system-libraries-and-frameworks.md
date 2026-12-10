# ADR 0007: System libraries and frameworks a package links

- Status: Accepted (implemented on main after v0.1.0-alpha.11)
- Date: 2026-12-10 (proposed and accepted)
- Issue: #22 (re-check of the Tier 1–2.5 ports)

## Context

The re-check of the cmod-ecosystem ports with v0.1.0-alpha.11 builds a
small program against each port, one that calls code compiled into the
library. Its abseil consumer uses `absl::Mutex` and `absl::FormatDuration`.
On Linux it links and runs. On macOS the link fails:

```
Undefined symbols for architecture arm64:
  "_CFTimeZoneCopyDefault", referenced from:
      absl::time_internal::cctz::local_time_zone() in libabsl.a[145](...time_zone_lookup_cc.o)
ld: symbol(s) not found for architecture arm64
```

Abseil's CMake build links CoreFoundation into everything that uses
`absl::time_zone` on Apple platforms (`absl/time/CMakeLists.txt` line 88:
`$<$<PLATFORM_ID:Darwin,iOS,tvOS,visionOS,watchOS>:-Wl,-framework,CoreFoundation>`,
with a TODO to move to `$<LINK_LIBRARY:FRAMEWORK,CoreFoundation>`). protobuf-lite depends on abseil's synchronization and time
code, so every protobuf consumer on macOS fails the same way. The March
validation of abseil used only string and container code, which never
pulls in the time-zone object, so the gap went unnoticed.

### What exists today

On main at cdb65f3:

- **Link commands** take objects and archives only. `ClangBackend::link`
  and `GccBackend::link` (`crates/cmod-build/src/compiler.rs`) run the
  driver with `common_flags()`, `-o` and the inputs from `link_inputs`
  (archives grouped with `--start-group` for GNU ld). `MsvcBackend::link_args`
  gives `link.exe` `/OUT` and the inputs. Nothing a manifest says reaches
  any of them.
- **`extra_flags`** are compile flags. They are passed to compile commands,
  not to the link, and they are the package's own: a dependency's flags never
  reach its consumer's build.
- **Dependency artifacts** travel in `DepArtifacts`
  (`crates/cmod-cli/src/commands/common.rs`): BMIs, objects and archives,
  include directories, generators. `build_path_dependencies`,
  `build_vendored_dependencies` (git dependencies), the workspace member
  build and the collectors used by `cmod test` and `compile-commands` fill it.
- **`[build]`** ignores keys it does not know. A `[target.*.build]` block
  rejects them (`TargetBuild::unknown`).

## Decision

### 1. Two lists in `[build]`

```toml
[build]
system_libs = ["m"]                 # linked as -lm, or m.lib with MSVC
frameworks = ["CoreFoundation"]     # linked as -framework CoreFoundation on Apple targets

[target.'cfg(target_os = "linux")'.build]
system_libs = ["dl"]
```

- **`system_libs`**: libraries the linker finds on its own search path. They
  are not cmod packages. Each is linked on every target the block applies
  to, so a platform's own libraries go in a `[target.'cfg(...)'.build]`
  block.
- **`frameworks`**: Apple frameworks. They are linked only when the build's
  target is an Apple platform (its triple has the vendor `apple`), and are
  ignored on every other target. A framework is an Apple concept, so a
  package can name it in plain `[build]`. The first release of cmod that
  reads the key is also the first that ignores it nowhere it matters:
  - an older cmod ignores an unknown `[build]` key, so a manifest that adds
    `frameworks` still loads and builds everywhere with it;
  - only the macOS link was failing, and only a cmod that reads the key can
    fix it.
- Both lists may appear in `[target.*.build]` blocks, where they are
  appended to `[build]`'s lists, as `include_dirs` and `extra_flags` are.

### 2. Names, not flags

Each entry is a name. It must:
- start with an ASCII letter, a digit or `_`;
- contain only ASCII letters, digits and `_ . + -`;
- be at most 128 characters long.

Anything else stops the manifest from loading, naming the entry. That
excludes a leading `-`, whitespace, `/`, `\`, `:` and `=`.

**Why:** a fetched dependency's manifest is not trusted to pass arbitrary
linker options to its consumer's link, such as `-Wl,...`, `-fuse-ld=` or an
`/ENTRY:` for link.exe. A name can only ever become a library or a
framework.

### 3. How each backend links them

| Backend | `system_libs` entry `name` | `frameworks` entry `name` |
|---|---|---|
| Clang, GCC | `-lname` | `-framework name`, on Apple targets only |
| MSVC | `name.lib`; an entry ending in `.lib` is passed as it is | never (MSVC has no Apple targets) |

They come after every object and archive, each once, in the order it was
first met (section 4). Where a linker reads archives once, left to right
(GNU ld, gold), the `-l` libraries join the archives' `--start-group` ...
`--end-group`. A system library is then found however the packages ordered
it, including one that another system library or a dependency's archive
calls into. Packages are collected dependencies first, so `-linner
-louter`, where `libouter.a` calls `libinner.a`, is otherwise an undefined
reference (checked with GNU ld). ld64 and link.exe search every library for
every symbol, so they need no group.

### 4. Who links them

The requirements of a package are its own lists, then those of everything
it depends on, transitively, in the order cmod collects dependency
artifacts. A repeated name is kept where it first appears.

- **An executable or a shared library** links its own and its dependencies'
  requirements.
- **A static library** links nothing, because `ar` and `lib.exe` do not
  link. It passes its requirements on to whatever links it.
- **A test binary** (`cmod test`) links the package's and its dependencies'
  requirements.
- **A package with nothing to compile** (header-only) still passes its
  requirements on.
- **A host tool** (ADR 0006) links the requirements of its own host
  closure, for the host's target.
- **Path dependencies, git dependencies and workspace members** all pass
  them on.

### 5. Rebuilds and caches

The list a link receives is part of the link key, so changing it relinks
and an unchanged one does not. Compile cache keys and compile commands do
not change, and `compile_commands.json` holds no link commands. The lock
file does not change.

### 6. `cmod emit-cmake`

Each target gets its own lists:
- for `system_libs`, `target_link_libraries(<target> PUBLIC
  "$<IF:$<BOOL:${MSVC}>,<name>.lib,-l<name>>"...)`. That is the linker's own
  spelling, as `cmod build` gives it. A bare `<name>` would link a target of
  the same name, if the export has one, instead of the system library;
- inside `if(APPLE)`, `target_link_libraries(<target> PUBLIC
  "$<LINK_LIBRARY:FRAMEWORK,<name>>"...)` for `frameworks`.

`PUBLIC` (`INTERFACE` for a package with nothing to compile) makes CMake
pass them on to dependents, as cmod does.

## Consequences

- **The abseil port** can name `frameworks = ["CoreFoundation"]` in
  `[build]` straight away. Its consumers on macOS link with the cmod
  release that implements this ADR. With alpha.11 and earlier, nothing
  changes for them.
- **A port that needs a Linux or Windows library** (`dl`, `bcrypt`,
  `ws2_32`) puts it in a target block. Older cmod versions reject a target
  block with an unknown key, so such a manifest needs the release that
  implements this ADR. The CHANGELOG says so.
- **No arbitrary link flags.** A package that needs one, such as a linker
  script, is still not supported. That would need its own decision, about
  which packages are trusted to pass link options to their consumers.
