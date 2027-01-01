#!/usr/bin/env bash
# ADR 0009: a library module and the program using it both `import std;`.
# The standard library module is compiled once, the program runs, a second
# build compiles and links nothing, and compile_commands.json names the
# module's BMI. With Clang, a test that imports std passes `cmod test`.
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
# A C++17 package built after the std module: it does not import std, and
# its compile must not be disturbed by it (app3 depends on greet, which
# imports std, and then on legacy, which is C++17).
mkdir -p "$dir/legacy/src" "$dir/app3/src"
sed -e 's/name = "greet"/name = "legacy"/' -e 's/cxx_standard = "20"/cxx_standard = "17"/' \
  -e '/^\[module\]/,/^root/d' "$dir/greet/cmod.toml" > "$dir/legacy/cmod.toml"
cat > "$dir/legacy/src/legacy.cpp" <<'CPP'
#include <string>
int legacy_size() { return static_cast<int>(std::string("c++17").size()); }
CPP
sed -e 's/name = "app"/name = "app3"/' "$dir/app/cmod.toml" > "$dir/app3/cmod.toml"
printf 'legacy = { path = "../legacy" }\n' >> "$dir/app3/cmod.toml"
cat > "$dir/app3/src/main.cpp" <<'CPP'
#include <cstdio>
import local.greet;
int legacy_size();
int main() { std::printf("%s %d\n", greet("and c++17").c_str(), legacy_size()); }
CPP
cd "$dir/app3"
"$CMOD" build
out=$(./build/debug/app3 | tr -d '\r')
echo "$out"
[ "$out" = "hello and c++17 5" ] || { echo "::error::unexpected output: $out"; exit 1; }
# A test that imports std links the library's objects and the std module, so
# it must be built with the same stdlib (#314).
if [ "$COMPILER" = clang ]; then
  mkdir -p "$dir/greet/tests"
  cat > "$dir/greet/tests/test_greet.cpp" <<'CPP'
import std;
import local.greet;
int main() {
    std::vector<std::string> v{greet("tests")};
    return v.front() == "hello tests" ? 0 : 1;
}
CPP
  cd "$dir/greet"
  "$CMOD" test
fi
echo "import std smoke passed ($COMPILER)"
