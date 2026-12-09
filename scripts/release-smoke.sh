#!/usr/bin/env bash
# Release gate: use a cmod binary the way someone who just installed it
# would, from empty directories outside this repository, with a fresh HOME
# (no trust database, no cache). Run it on the binary about to be released
# before tagging, and on the published one (installed with install.sh)
# after. Any failure means: do not ship.
#
# Usage: scripts/release-smoke.sh <path-to-cmod> <expected-version>
#   e.g. scripts/release-smoke.sh target/release/cmod 0.1.0-alpha.10
#
# Needs git, network access to github.com, and a Clang that builds C++20
# modules with its clang-scan-deps (CXX and SCAN_DEPS, or on PATH).
# cmake and ninja are optional (the CMake export check is skipped without
# them).
set -euo pipefail

CMOD=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
VERSION=$2
REPO=$(cd "$(dirname "$0")/.." && pwd)
FIXTURES=$REPO/crates/cmod-cli/tests/fixtures/generators
WORK=$(mktemp -d)
export HOME=$WORK/home
mkdir -p "$HOME"
# A user does not run cmod inside cmod's repository.
cd "$WORK"

step() { echo; echo "== $*"; }
fail() { echo "::error::release smoke: $*"; exit 1; }
expect() { # expect <description> <expected> <actual>
  [ "$2" = "$3" ] || fail "$1: expected '$2', got '$3'"
  echo "ok: $1"
}
run_out() { "$@" | tr -d '\r'; }

step "version"
out=$("$CMOD" --version)
case "$out" in
  *"$VERSION"*) echo "ok: $out" ;;
  *) fail "cmod --version printed '$out', expected $VERSION" ;;
esac

step "init, build, run"
mkdir hello && cd hello
"$CMOD" init
"$CMOD" build
expect "hello runs" "Hello from local.hello!" "$(run_out "$CMOD" run -q)"
"$CMOD" test
# A second build does nothing.
"$CMOD" build 2>&1 | tee build2.log
if grep -qE '^ *(Compiled|Linked) ' build2.log; then fail "a no-op build compiled"; fi
"$CMOD" compile-commands
grep -q '"file"' compile_commands.json || fail "compile_commands.json has no entries"
cd "$WORK"

step "a git dependency from the ecosystem"
mkdir jsonuser && cd jsonuser
"$CMOD" init
"$CMOD" add github.com/cmod-ecosystem/json --branch cmod-support
cat > src/main.cpp <<'CPP'
#include <cstdio>
#include <nlohmann/json.hpp>
import local.jsonuser;
int main() {
    auto j = nlohmann::json::parse(R"({"answer": 42})");
    std::printf("%d\n", j["answer"].get<int>());
    return 0;
}
CPP
"$CMOD" build
expect "json consumer runs" "42" "$(run_out "$CMOD" run -q)"
grep -q 'github.com/cmod-ecosystem/json' cmod.lock || fail "cmod.lock lacks the dependency"
"$CMOD" --locked build
"$CMOD" deps --tree
"$CMOD" sbom --output sbom.json
grep -q '"bomFormat"' sbom.json || fail "sbom.json is not CycloneDX"
"$CMOD" verify
"$CMOD" audit || true
cd "$WORK"

step "a workspace"
cp -R "$REPO/examples/workspace" ws && cd ws
rm -rf build cmod.lock
"$CMOD" build
./build/debug/app/app | tr -d '\r' | grep -q 'alpha: 10 -> 20' || fail "workspace app output"
echo "ok: workspace app runs"
cd "$WORK"

step "tests"
cp -R "$REPO/examples/with-tests" wt && cd wt
rm -rf build
"$CMOD" test
cd "$WORK"

step "a code generator (ADR 0006): local tool"
cp -R "$FIXTURES/mkinc" "$FIXTURES/calc" .
(cd calc && "$CMOD" build)
expect "calc prints its generated table" "add=0 sub=1 mul=2 " \
  "$(./calc/build/debug/calc | tr -d '\r' | tr '\n' ' ')"
ls mkinc/build/host/*/mkinc* >/dev/null || fail "mkinc not built for the host"

step "a code generator from git: refused without consent, built with it"
export CMOD_ALLOW_LOCAL_GIT_URLS=1
mkdir gen && cp -R "$FIXTURES/mkinc" gen/mkinc && cp -R "$FIXTURES/calc" gen/calc
commit() { (cd "$1" && git init -q && git add -A &&
  git -c user.name=t -c user.email=t@example.com commit -qm v1 && git tag v1.0.0); }
commit gen/mkinc
sed -i.bak "s#^mkinc = .*#mkinc = { git = \"file://$WORK/gen/mkinc\", version = \"^1\" }#" gen/calc/cmod.toml
sed -i.bak 's/^type = "binary"/type = "static-lib"/' gen/calc/cmod.toml
rm gen/calc/cmod.toml.bak
rm gen/calc/src/main.cpp
cat > gen/calc/src/calc.cpp <<'CPP'
enum Op {
#define OP(name, n) name = n,
#include "calc/ops.inc"
#undef OP
};
int calc_mul() { return mul; }
CPP
commit gen/calc
mkdir app && cd app
"$CMOD" init
cat >> cmod.toml <<TOML

[dependencies.calc]
git = "file://$WORK/gen/calc"
version = "^1"
TOML
cat > src/main.cpp <<'CPP'
#include <cstdio>
import local.app;
int calc_mul();
int main() { std::printf("%d\n", calc_mul()); return 0; }
CPP
set +e
"$CMOD" --untrusted build > refused.log 2>&1
code=$?
set -e
cat refused.log
expect "unconsented build exit code" "3" "$code"
grep -q 'build_tools' refused.log || fail "the refusal does not name [security] build_tools"
[ ! -e build/host ] || fail "a tool was built before consent"
cat >> cmod.toml <<TOML

[security]
build_tools = ["$WORK/gen/calc", "$WORK/gen/mkinc"]
TOML
"$CMOD" --untrusted build
expect "consented app runs" "2" "$(run_out "$CMOD" --untrusted run -q)"
unset CMOD_ALLOW_LOCAL_GIT_URLS
cd "$WORK"

if command -v cmake >/dev/null && command -v ninja >/dev/null; then
  step "the CMake export builds"
  cd hello
  "$CMOD" emit-cmake
  cmake -S . -B cmake-build -G Ninja -DCMAKE_CXX_COMPILER="${CXX:-clang++}" >/dev/null
  cmake --build cmake-build >/dev/null
  echo "ok: emit-cmake output builds"
  cd "$WORK"
else
  echo; echo "== skipped: the CMake export (no cmake or ninja)"
fi

echo
echo "release smoke passed: $CMOD ($VERSION)"
rm -rf "$WORK"
