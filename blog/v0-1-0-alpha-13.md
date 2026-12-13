---
title: "cmod 0.1.0-alpha.13: llvm-tblgen with MSVC on Windows"
version: "0.1.0-alpha.13"
date: 2026-12-10
summary: "LLVM's llvm-tblgen now builds with MSVC on Windows from the cmod-ecosystem port. Programs built for Windows are named `<name>.exe`, MSVC release builds define `NDEBUG`, and the README shows how to install cmod on Windows."
---

LLVM's `llvm-tblgen` now builds with MSVC on Windows, from the cmod-ecosystem port. All 14 of its outputs match those of the tool CMake builds from upstream with MSVC, and a project can use it as a host build dependency on Windows too. Getting there closed two Windows gaps in cmod: programs are now named `<name>.exe`, and MSVC release builds define `NDEBUG`. The README now shows how to install cmod on Windows.

## What's new

### llvm-tblgen builds with MSVC

The [cmod-ecosystem/llvm-tblgen](https://github.com/cmod-ecosystem/llvm-tblgen) port builds with MSVC on Windows ([llvm-tblgen#3](https://github.com/cmod-ecosystem/llvm-tblgen/pull/3)). All 14 of its outputs match those of the `llvm-tblgen` that CMake builds from upstream with MSVC. A project can use it as a host build dependency (ADR 0006) on Windows, as it already could on Linux and macOS.

### Installing on Windows

`install.sh` does not run on Windows. The README now has an "Install on Windows" section with PowerShell steps: download a release zip, extract `cmod.exe` to `~\.cmod\bin`, and add that directory to the user `Path`. Each release has a zip for x86_64 and ARM64.

```powershell
$v = "v0.1.0-alpha.13"
$zip = "cmod-$v-x86_64-pc-windows-msvc.zip"   # or aarch64-pc-windows-msvc
Invoke-WebRequest "https://github.com/satishbabariya/cmod/releases/download/$v/$zip" -OutFile $zip
Expand-Archive $zip -DestinationPath "$HOME\.cmod\bin" -Force
[Environment]::SetEnvironmentVariable("Path", "$HOME\.cmod\bin;" + [Environment]::GetEnvironmentVariable("Path", "User"), "User")
```

Open a new terminal for the `Path` change. To build with MSVC (`compiler = "msvc"` in `[toolchain]`), run cmod from a Developer PowerShell or Developer Command Prompt for Visual Studio, where `cl`, `link` and `ml64` are on `Path`.

When `install.sh` runs under Git Bash, MSYS or Cygwin, it stops with a link to this section. Before, the link named a README anchor that did not exist. The Windows leg of the llvm-tblgen port's CI installs cmod with these exact steps.

## Changes in behaviour

### Programs built for Windows are named `<name>.exe`

A `binary` package built for a Windows target is now written as `build/<profile>/<name>.exe`, as CMake and Cargo name it. Test binaries follow the same rule. Before, the file had no extension: Git Bash could run it, but Explorer, `cmd` and PowerShell could not.

`cmod run` and the lookup of code generator tools accept either name, so a build directory from an earlier version keeps working. Libraries are not renamed.

### MSVC release builds define `NDEBUG`

The MSVC backend now defines `NDEBUG` in release builds, as the Clang and GCC backends do, so `assert` is off in them. It also honours `[build] optimization`, which it used to ignore:

| `optimization` | MSVC flags |
|---|---|
| `"debug"` | `/Od` |
| `"release"`, `"speed"` | `/O2 /DNDEBUG` |
| `"size"` | `/O1 /DNDEBUG` |

```toml
[toolchain]
compiler = "msvc"

[build]
optimization = "size"   # /O1, with NDEBUG defined
```

Without `optimization`, the MSVC backend uses the profile's defaults, as before; its release profile now adds `/DNDEBUG` to `/O2`. CMake's MSVC Release build of LLVM passes `/O2 /Ob2 /DNDEBUG`.

## Fixes

- MSVC release builds define `NDEBUG`, so `assert` is off in them ([#211](https://github.com/satishbabariya/cmod/pull/211)).
- The MSVC backend honours `[build] optimization` ([#211](https://github.com/satishbabariya/cmod/pull/211)).
- Programs and test binaries built for Windows are named `<name>.exe` ([#212](https://github.com/satishbabariya/cmod/pull/212)).
- `install.sh` on Windows points to the README section that exists ([#213](https://github.com/satishbabariya/cmod/pull/213)).

## How it was tested

The release gate in CONTRIBUTING.md at this tag required `scripts/release-smoke.sh` and `scripts/ecosystem-check.sh` to pass on a release build before tagging, and again on the published binary. The `Ecosystem` workflow runs the same ecosystem check on Linux and macOS. This release was also checked with the cmod-ecosystem/llvm-tblgen `check` workflow on Windows (MSVC), Linux and macOS; v0.1.0-alpha.14 adds that workflow to the documented gate ([#216](https://github.com/satishbabariya/cmod/pull/216)).

## Links

- [CHANGELOG](https://github.com/satishbabariya/cmod/blob/main/CHANGELOG.md)
- [Release v0.1.0-alpha.13](https://github.com/satishbabariya/cmod/releases/tag/v0.1.0-alpha.13)
- [ADR 0006: running code generators during the build](https://github.com/satishbabariya/cmod/blob/main/docs/adr/0006-running-code-generators-during-the-build.md)
- [#211: define `NDEBUG` in MSVC release builds, and honour `[build] optimization`](https://github.com/satishbabariya/cmod/pull/211)
- [#212: name programs built for Windows with `.exe`](https://github.com/satishbabariya/cmod/pull/212)
- [#213: document installing cmod on Windows](https://github.com/satishbabariya/cmod/pull/213)
- [#214: release v0.1.0-alpha.13](https://github.com/satishbabariya/cmod/pull/214)
- [cmod-ecosystem/llvm-tblgen#3: build llvm-tblgen with MSVC on Windows](https://github.com/cmod-ecosystem/llvm-tblgen/pull/3)
