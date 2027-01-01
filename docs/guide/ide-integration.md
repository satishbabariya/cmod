# IDE Integration Guide

cmod includes a built-in Language Server Protocol (LSP) server for IDE support.

## Starting the LSP Server

```bash
cmod lsp
```

The server communicates via JSON-RPC over stdin/stdout, following the LSP specification.

## Supported Features

| Feature | LSP Method | Description |
|---|---|---|
| Completion | `textDocument/completion` | Module names, partitions, C++ keywords |
| Hover | `textDocument/hover` | Module info, version, description |
| Go to Definition | `textDocument/definition` | Jump to module interface file |
| Document Symbols | `textDocument/documentSymbol` | Outline view (modules, classes, functions) |
| Find References | `textDocument/references` | Find all importers of a module |
| Diagnostics | `textDocument/publishDiagnostics` | Import errors, manifest validation, build errors |
| Code Actions | `textDocument/codeAction` | Quick fixes for missing imports, syntax errors |

Imports are checked against, and completed with, the modules the sources of your package and its dependencies declare, such as `sm.vec` from `github.com/cmod-ecosystem/maths`. A dependency's sources are on disk after the first `cmod build` or `cmod vendor`; until then its modules are not offered, and an import that no package declares is not reported, since it may be one of them.

## Custom cmod Methods

| Method | Direction | Description |
|---|---|---|
| `cmod/buildStatus` | Server → Client | Module build status after save |
| `cmod/dependencies` | Client → Server | Query module dependencies/dependents |
| `cmod/criticalPath` | Client → Server | Get the critical compilation path |
| `cmod/cacheStatus` | Client → Server | Query build cache statistics |

### `cmod/buildStatus` Notification

Sent after `textDocument/didSave`. Payload:

```json
{
  "modules": [
    { "name": "mylib", "status": "up-to-date" },
    { "name": "mylib:ops", "status": "needs-rebuild" }
  ],
  "summary": {
    "total": 2,
    "upToDate": 1,
    "needsRebuild": 1,
    "neverBuilt": 0
  }
}
```

### `cmod/dependencies` Request

Request params:

```json
{ "module": "mylib" }
```

Response:

```json
{ "dependencies": ["base"], "dependents": ["app"] }
```

### `cmod/criticalPath` Request

Response:

```json
{ "criticalPath": ["base", "mylib", "app"] }
```

### `cmod/cacheStatus` Request

Response:

```json
{ "entries": 42, "totalSizeBytes": 10485760 }
```

## Editor Configuration

### Neovim (nvim-lspconfig)

```lua
local lspconfig = require('lspconfig')
local configs = require('lspconfig.configs')

configs.cmod = {
  default_config = {
    cmd = { 'cmod', 'lsp' },
    filetypes = { 'cpp', 'cppm' },
    root_dir = lspconfig.util.root_pattern('cmod.toml'),
    settings = {},
  },
}

lspconfig.cmod.setup{}
```

### VS Code

The cmod extension lives in [`editors/vscode`](../../editors/vscode/) in the repository. It runs `cmod lsp`, adds build, test and run commands, a module graph view, dependency and build status views, format and lint on save, and C++ module snippets. It is not on the Visual Studio Marketplace yet; build a `.vsix` from source:

```bash
cd editors/vscode
npm install
npx webpack --mode production
npx @vscode/vsce package         # then: Extensions > Install from VSIX...
```

Its settings:

| Setting | Default | Description |
|---|---|---|
| `cmod.path` | `""` | Path to the `cmod` binary. Empty: a binary bundled in the `.vsix`, then one the extension downloaded before, then `cmod` on `PATH`; the last two only at the version the extension expects (`cmod.binaryVersion` in its `package.json`, currently `0.1.0-alpha.3`), and failing all three it downloads that version from GitHub Releases. Set it to use a particular binary, such as a newer cmod |
| `cmod.lsp.enabled` | `true` | Run `cmod lsp` for diagnostics and completions |
| `cmod.build.defaultProfile` | `"debug"` | `"debug"` or `"release"` |
| `cmod.build.jobs` | `0` | Parallel build jobs; `0` uses the default |
| `cmod.format.onSave` | `false` | Run `cmod fmt` when a C++ file is saved |
| `cmod.lint.onSave` | `false` | Run `cmod lint` when a C++ file is saved |
| `cmod.toolchain.cxx` | `""` | Compiler path, passed as `CXX` |
| `cmod.toolchain.scanDeps` | `""` | `clang-scan-deps` path, passed as `SCAN_DEPS` |

Any other LSP client extension can also run the command `cmod lsp`.

### CLion and other JetBrains IDEs

A plugin lives in [`editors/clion`](../../editors/clion/): it runs `cmod lsp`, and adds run configurations, a tool window with the module graph, dependency tree and cache status, and format and lint on save. Build it with `./gradlew buildPlugin` in that directory, and install the zip from `build/distributions/` with **Settings > Plugins > Install Plugin from Disk**.

### clangd

`cmod compile-commands` writes `compile_commands.json` in the project root, which clangd and other tools read. See [compile_commands.json](building.md#compile_commandsjson).

### Emacs (eglot)

```elisp
(add-to-list 'eglot-server-programs
             '((c++-mode) . ("cmod" "lsp")))
```

## Troubleshooting

- **LSP not starting:** Ensure `cmod` is on your PATH and `cmod lsp` runs without errors.
- **No completions:** Verify `cmod.toml` exists in the project root and lists dependencies.
- **Missing diagnostics:** Check that source files are in the configured `[build].sources` directories (default: `src/`).
- **Stale graph:** The module graph is cached for 30 seconds. Save `cmod.toml` to force a refresh.
