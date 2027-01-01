#!/usr/bin/env bash
# ADR 0006, acceptance 1: build the mkinc + calc fixture, whose [[generate]]
# step runs the host tool mkinc (a [build-dependencies] path package) on
# ops.def, and check what the build left: calc prints the table, cmod.lock
# lists mkinc as calc's build edge, the tool is under
# mkinc/build/host/<triple>-<compiler>/, and nothing of mkinc was built for
# the target. A second build runs nothing. Then ADR 0006 Amendment 1: a
# [[target.'cfg(compiler = ...)'.generate]] block for this compiler runs and
# the other does not, and removing the block removes its output.
#
# Usage: scripts/generator-smoke.sh <path-to-cmod> <clang|gcc|msvc>
set -euo pipefail

CMOD=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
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

# ADR 0006, Amendment 1: [[target.'cfg(...)'.generate]] blocks. The block
# for this compiler runs; the other one, whose input does not exist, would
# fail the build if it ran.
cp cmod.toml cmod.toml.base
cat >> cmod.toml <<TOML

[[target.'cfg(compiler = "$COMPILER")'.generate]]
tool = "mkinc"
args = ["{input}", "{output}"]
inputs = ["ops.def"]
outputs = ["calc/this.inc"]

[[target.'cfg(not(compiler = "$COMPILER"))'.generate]]
tool = "mkinc"
args = ["{input}", "{output}"]
inputs = ["missing.def"]
outputs = ["calc/other.inc"]
TOML
"$CMOD" build --verbose 2>&1 | tee build3.log
grep -qF "Matched [target.'cfg(compiler = \"$COMPILER\")'.generate] for calc" build3.log ||
  fail "the block for $COMPILER did not match"
grep -qF "Ran mkinc [target.'cfg(compiler = \"$COMPILER\")'.generate] step 1" build3.log ||
  fail "the block's step did not run"
gen=build/debug/gen/include/calc
[ -f "$gen/this.inc" ] || fail "$gen/this.inc was not written"
[ ! -e "$gen/other.inc" ] || fail "the other compiler's step wrote $gen/other.inc"
echo "ok: the $COMPILER block ran, the other did not"

"$CMOD" build --verbose 2>&1 | tee build4.log
if grep -E '^ *(Compiled|Linked|Ran) ' build4.log; then
  fail "a second build with a target block compiled, linked or ran something"
fi
echo "ok: second build with a target block ran nothing"

mv cmod.toml.base cmod.toml
"$CMOD" build --verbose 2>&1 | tee build5.log
[ ! -e "$gen/this.inc" ] || fail "$gen/this.inc is still there without its block"
[ -f "$gen/ops.inc" ] || fail "$gen/ops.inc was removed"
echo "ok: removing the block removed its output"
