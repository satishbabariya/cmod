#!/usr/bin/env bash
# ADR 0006 section 9: a code generator fetched from git runs only with the
# root's consent. An app depends on calc (a static library whose
# [[generate]] step runs mkinc), and both calc and mkinc come from git
# repositories: the build is refused naming [security] build_tools, builds
# no tool, and then builds and runs once build_tools lists both.
#
# Usage: scripts/generator-consent-smoke.sh <path-to-cmod> <clang|gcc|msvc>
#
# Runs from an empty directory with a fresh HOME (no trust database). Used
# by the release gate (scripts/release-smoke.sh) and by the MSVC CI job.
set -euo pipefail

CMOD=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
COMPILER=$2
FIXTURES=$(cd "$(dirname "$0")/../crates/cmod-cli/tests/fixtures/generators" && pwd)

WORK=$(mktemp -d)
# cmod is a native program: on Windows (Git Bash) it needs C:/... paths,
# in its URLs, not the shell's /tmp/....
# A file URL of a drive path has three slashes (file:///C:/...).
URL=file://$WORK
if command -v cygpath >/dev/null; then
  WORK=$(cygpath -m "$WORK")
  URL=file:///$WORK
fi
export HOME=$WORK/home
mkdir -p "$HOME"
cd "$WORK"

fail() { echo "::error::generator consent ($COMPILER): $*"; exit 1; }
expect() { # expect <description> <expected> <actual>
  [ "$2" = "$3" ] || fail "$1: expected '$2', got '$3'"
  echo "ok: $1"
}
run_out() { "$@" | tr -d '\r'; }
use_compiler() {
  sed -i.bak "s/^compiler = \"clang\"/compiler = \"$COMPILER\"/" "$1"
  rm -f "$1.bak"
}

export CMOD_ALLOW_LOCAL_GIT_URLS=1
mkdir gen && cp -R "$FIXTURES/mkinc" gen/mkinc && cp -R "$FIXTURES/calc" gen/calc
use_compiler gen/mkinc/cmod.toml
use_compiler gen/calc/cmod.toml
commit() { (cd "$1" && git init -q && git add -A &&
  git -c user.name=t -c user.email=t@example.com commit -qm v1 && git tag v1.0.0); }
commit gen/mkinc
sed -i.bak "s#^mkinc = .*#mkinc = { git = \"$URL/gen/mkinc\", version = \"^1\" }#" gen/calc/cmod.toml
sed -i.bak 's/^type = "binary"/type = "static-lib"/' gen/calc/cmod.toml
rm gen/calc/cmod.toml.bak
grep -q "$URL/gen/mkinc" gen/calc/cmod.toml || fail "calc does not fetch mkinc from git"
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
use_compiler cmod.toml
cat >> cmod.toml <<TOML

[dependencies.calc]
git = "$URL/gen/calc"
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
build_tools = ["$URL/gen/calc", "$URL/gen/mkinc"]
TOML
"$CMOD" --untrusted build --verbose 2>&1 | tee consented.log
grep -q 'Ran mkinc \[\[generate\]\] step 1' consented.log || fail "the consented build did not run mkinc"
expect "consented app runs" "2" "$(run_out "$CMOD" --untrusted run -q)"

cd /
rm -rf "$WORK"
echo "generator consent smoke passed ($COMPILER)"
