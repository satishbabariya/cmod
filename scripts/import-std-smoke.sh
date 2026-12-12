#!/usr/bin/env bash
# ADR 0009: a library module and the program using it both `import std;`.
# The standard library module is compiled once, the program runs, a second
# build compiles and links nothing, and compile_commands.json names the
# module's BMI.
#
# Usage: scripts/import-std-smoke.sh <path-to-cmod> <clang|gcc|msvc>
#   clang off macOS needs libc++ (the script sets stdlib = "libc++");
#   gcc needs GCC 15 or later; msvc a Visual Studio developer environment.
set -euo pipefail

CMOD=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
COMPILER=$2
stdlib=
if [ "$COMPILER" = clang ] && [ "$(uname)" != Darwin ]; then
  stdlib='stdlib = "libc++"'
fi

dir=$(mktemp -d)
mkdir -p "$dir/greet/src" "$dir/app/src"
cat > "$dir/greet/cmod.toml" <<TOML
[package]
name = "greet"
version = "0.1.0"

[toolchain]
compiler = "$COMPILER"
cxx_standard = "20"
$stdlib

[module]
name = "local.greet"
root = "src/greet.cppm"

[build]
type = "static-lib"
TOML
cat > "$dir/greet/src/greet.cppm" <<'CPP'
export module local.greet;
import std;
export std::string greet(std::string_view who) {
    return std::string("hello ") + std::string(who);
}
CPP
cat > "$dir/app/cmod.toml" <<TOML
[package]
name = "app"
version = "0.1.0"

[toolchain]
compiler = "$COMPILER"
cxx_standard = "20"
$stdlib

[build]
type = "binary"

[dependencies]
greet = { path = "../greet" }
TOML
cat > "$dir/app/src/main.cpp" <<'CPP'
import std;
import local.greet;
int main() {
    std::vector<std::string> v{greet("import std")};
    std::cout << v.front() << '\n';
}
CPP

cd "$dir/app"
"$CMOD" build 2>&1 | tee build1.log
count=$(grep -c "Compiled standard library module \`std\`" build1.log || true)
if [ "$count" -ne 1 ]; then
  echo "::error::the std module was compiled $count times, not once"
  exit 1
fi
out=$(./build/debug/app | tr -d '\r')
echo "$out"
[ "$out" = "hello import std" ] || { echo "::error::unexpected output: $out"; exit 1; }

"$CMOD" build 2>&1 | tee build2.log
if grep -qE '^ *(Compiled|Linked) ' build2.log; then
  echo "::error::a second build compiled or linked"
  exit 1
fi

"$CMOD" compile-commands
# Each compiler's own way of naming the std BMI (-std=c++20 alone matches
# "std"): Clang -fmodule-file=std=..., MSVC /reference std=..., GCC a
# module mapper with a line for std.
case $COMPILER in
  clang) grep -q -- '-fmodule-file=std=' compile_commands.json ;;
  msvc) grep -q '"std=' compile_commands.json ;;
  gcc)
    mapper=$(grep -o -- '-fmodule-mapper=[^"]*' compile_commands.json | head -1 | cut -d= -f2-)
    [ -n "$mapper" ] && grep -q '^std ' "$mapper" ;;
esac || { echo "::error::compile_commands.json gives no std BMI"; cat compile_commands.json; exit 1; }

# A program that imports only local.greet, which imports std: MSVC and GCC
# must still be told where std's BMI is, and the program links its object.
mkdir -p "$dir/app2/src"
sed 's/name = "app"/name = "app2"/' "$dir/app/cmod.toml" > "$dir/app2/cmod.toml"
cat > "$dir/app2/src/main.cpp" <<'CPP'
#include <cstdio>
import local.greet;
int main() { std::puts(greet("through greet").c_str()); }
CPP
cd "$dir/app2"
"$CMOD" build
out=$(./build/debug/app2 | tr -d '\r')
echo "$out"
[ "$out" = "hello through greet" ] || { echo "::error::unexpected output: $out"; exit 1; }
echo "import std smoke passed ($COMPILER)"
