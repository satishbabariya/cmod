#!/usr/bin/env bash
# ADR 0006, acceptance 8: `cmod emit-cmake` exports [[generate]] tool steps.
#
# 1. The native export of calc builds with CMake (3.28+) and Ninja, and
#    calc prints the table; so does app, a consumer that includes
#    calc-lib's generated table, in a clean parallel build.
# 2. calc-lib's export, configured with a cross toolchain file (Linux
#    AArch64 with Clang), fails naming MKINC_EXECUTABLE; with
#    MKINC_EXECUTABLE set to the mkinc of step 1 (a host tool) it builds,
#    without building mkinc or mklib (a library only mkinc links, as
#    llvm-tblgen links Support) for the target, and `file` reports an
#    AArch64 object.
#
# Usage: scripts/generator-cmake-smoke.sh <path-to-cmod> [<clang++>]
set -euo pipefail

CMOD=$1
CLANGXX=${2:-clang++}
FIXTURE=$(cd "$(dirname "$0")/../crates/cmod-cli/tests/fixtures/generators" && pwd)

fail() {
  echo "::error::emit-cmake: $1"
  exit 1
}

version=$(cmake --version | head -1 | sed 's/^cmake version //')
echo "cmake $version, ninja $(ninja --version)"
printf '3.28\n%s\n' "$version" | sort -V -C || fail "CMake $version is older than 3.28"

dir=$(mktemp -d)
cp -R "$FIXTURE/mkinc" "$FIXTURE/calc" "$FIXTURE/calc-lib" "$dir/"

# mkinc links mklib, whose source needs the C++ library's headers: a cross
# build with no target sysroot cannot compile it, and must not try.
mkdir -p "$dir/mklib/src"
cat > "$dir/mklib/cmod.toml" <<'TOML'
[package]
name = "mklib"
version = "0.1.0"

[toolchain]
compiler = "clang"
cxx_standard = "20"

[build]
type = "static-lib"
TOML
cat > "$dir/mklib/src/lib.cpp" <<'CPP'
#include <string>
std::string mklib_name() { return "mklib"; }
CPP
printf '\n[dependencies]\nmklib = { path = "../mklib" }\n' >> "$dir/mkinc/cmod.toml"

# 1. Native.
cd "$dir/calc"
"$CMOD" emit-cmake
cmake -G Ninja -S . -B build-cmake -DCMAKE_CXX_COMPILER="$CLANGXX"
cmake --build build-cmake
out=$(./build-cmake/calc | tr -d '\r' | tr '\n' ' ')
[ "$out" = "add=0 sub=1 mul=2 " ] || fail "the CMake build of calc printed '$out'"
echo "ok: native export -> $out"
host_mkinc=$dir/calc/build-cmake/mkinc

# A consumer of a dependency's generated header: app includes calc-lib's
# table, so it must build after calc-lib's step in a clean, parallel build.
mkdir -p "$dir/app/src"
cat > "$dir/app/cmod.toml" <<'TOML'
[package]
name = "app"
version = "0.1.0"

[toolchain]
compiler = "clang"
cxx_standard = "20"

[build]
type = "binary"

[dependencies]
calc-lib = { path = "../calc-lib" }
TOML
cat > "$dir/app/src/main.cpp" <<'CPP'
#include <cstdio>
int calc_op_count();
int main() {
#define OP(name, n) std::printf("%s=%d\n", #name, n);
#include "calc/ops.inc"
#undef OP
  return calc_op_count() == 3 ? 0 : 1;
}
CPP
cd "$dir/app"
"$CMOD" emit-cmake
cmake -G Ninja -S . -B build-cmake -DCMAKE_CXX_COMPILER="$CLANGXX"
cmake --build build-cmake --parallel
out=$(./build-cmake/app | tr -d '\r' | tr '\n' ' ')
[ "$out" = "add=0 sub=1 mul=2 " ] || fail "the CMake build of app printed '$out'"
echo "ok: a consumer of calc-lib's generated table -> $out"

# 2. Cross, for Linux AArch64.
cd "$dir/calc-lib"
"$CMOD" emit-cmake
cat > aarch64-linux.cmake <<'CMAKE'
set(CMAKE_SYSTEM_NAME Linux)
set(CMAKE_SYSTEM_PROCESSOR aarch64)
set(CMAKE_CXX_COMPILER_TARGET aarch64-unknown-linux-gnu)
# No AArch64 sysroot here: the compiler checks build a library, not a program.
set(CMAKE_TRY_COMPILE_TARGET_TYPE STATIC_LIBRARY)
CMAKE
cross=(-G Ninja -S . -DCMAKE_CXX_COMPILER="$CLANGXX" -DCMAKE_TOOLCHAIN_FILE="$PWD/aarch64-linux.cmake")
if cmake "${cross[@]}" -B cross-no-tool > configure.log 2>&1; then
  cat configure.log
  fail "a cross configure without MKINC_EXECUTABLE succeeded"
fi
cat configure.log
grep -q 'set[[:space:]]*MKINC_EXECUTABLE to a mkinc built for the host' <(tr '\n' ' ' < configure.log) ||
  fail "the cross configure did not fail naming MKINC_EXECUTABLE"
echo "ok: a cross configure fails naming MKINC_EXECUTABLE"

cmake "${cross[@]}" -B cross -DMKINC_EXECUTABLE="$host_mkinc"
cmake --build cross
[ ! -e cross/mkinc ] || fail "mkinc was built for the target"
[ -z "$(find cross -path '*mklib.dir*' -name '*.o')" ] || fail "mklib was built for the target"
object=$(find cross -path '*calc-lib.dir*' -name '*.o')
[ -n "$object" ] || fail "no calc-lib object"
seen=$(file -b "$object")
echo "object $object: $seen"
case $seen in *"ARM aarch64"*) ;; *) fail "the cross object is '$seen'" ;; esac
echo "ok: with MKINC_EXECUTABLE the cross export builds an AArch64 object"
