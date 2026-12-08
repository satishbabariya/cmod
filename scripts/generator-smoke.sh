#!/usr/bin/env bash
# ADR 0006, acceptance 1: build the mkinc + calc fixture, whose [[generate]]
# step runs the host tool mkinc (a [build-dependencies] path package) on
# ops.def, and check what the build left: calc prints the table, cmod.lock
# lists mkinc as calc's build edge, the tool is under
# mkinc/build/host/<triple>-<compiler>/, and nothing of mkinc was built for
# the target. A second build runs nothing.
#
# Usage: scripts/generator-smoke.sh <path-to-cmod> <clang|gcc|msvc>
set -euo pipefail

CMOD=$1
COMPILER=$2
FIXTURE=$(cd "$(dirname "$0")/../crates/cmod-cli/tests/fixtures/generators" && pwd)

dir=$(mktemp -d)
cp -R "$FIXTURE/mkinc" "$FIXTURE/calc" "$dir/"
cd "$dir/calc"
for manifest in cmod.toml ../mkinc/cmod.toml; do
  sed -i.bak "s/compiler = \"clang\"/compiler = \"$COMPILER\"/" "$manifest"
  rm -f "$manifest.bak"
done

fail() {
  echo "::error::$COMPILER: $1"
  exit 1
}

"$CMOD" build --verbose 2>&1 | tee build1.log
grep -q 'Ran mkinc \[\[generate\]\] step 1' build1.log || fail "the step did not run"

out=$(./build/debug/calc | tr -d '\r' | tr '\n' ' ')
[ "$out" = "add=0 sub=1 mul=2 " ] || fail "calc printed '$out'"
echo "ok: calc -> $out"

grep -q '^name = "mkinc"$' cmod.lock || fail "cmod.lock does not list mkinc"
"$CMOD" deps --tree | tee tree.txt
grep -q 'mkinc v0.0.0 (build)' tree.txt || fail "mkinc is not calc's build edge"

tool=
for candidate in ../mkinc/build/host/*-"$COMPILER"/mkinc ../mkinc/build/host/*-"$COMPILER"/mkinc.exe; do
  if [ -f "$candidate" ]; then tool=$candidate; fi
done
[ -n "$tool" ] || fail "no tool under mkinc/build/host/<triple>-$COMPILER/"
echo "ok: tool $tool"
[ ! -e ../mkinc/build/debug ] || fail "mkinc/build/debug exists"
[ ! -e ../mkinc/build/release ] || fail "mkinc/build/release exists"

"$CMOD" build --verbose 2>&1 | tee build2.log
if grep -E '^ *(Compiled|Linked|Ran) ' build2.log; then
  fail "a second build with no changes compiled, linked or ran something"
fi
echo "ok: second build ran nothing"
