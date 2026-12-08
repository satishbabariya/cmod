#!/usr/bin/env bash
# ADR 0006, acceptance 2: a cross build runs a tool built for the host.
#
# calc-lib, a static library whose only source includes the table mkinc
# writes and no system header, is built with `--target <target>`. The
# architectures are checked, not that the build ran (Rosetta 2 would run an
# x86-64 tool): mkinc, under mkinc/build/host/<triple>-clang/, must be the
# host's, and calc-lib's object the target's. `lipo -archs` on macOS,
# `file -b` elsewhere; each architecture argument is a fixed string the
# tool's output must contain.
#
# Then HOST_TARGET must name the host triple: with the first of
# <host-targets> whose host directory is not the default one, the host
# build goes to mkinc/build/host/<that triple>-clang/. When it is the
# host's architecture, it is built and its tool checked; otherwise (an
# x86-64 tool on an arm64 Mac) a dry run must plan it there. Spell each
# candidate as cmod names host directories (`aarch64`, not `arm64`; no OS
# version).
#
# Usage: scripts/generator-cross-smoke.sh <path-to-cmod> <target> \
#          <tool-arch> <object-arch> "<host-target> [<host-target>...]"
set -euo pipefail

CMOD=$1
TARGET=$2
TOOL_ARCH=$3
OBJECT_ARCH=$4
HOST_TARGETS=$5
FIXTURE=$(cd "$(dirname "$0")/../crates/cmod-cli/tests/fixtures/generators" && pwd)

fail() {
  echo "::error::cross $TARGET: $1"
  exit 1
}

arch() {
  # lipo reads Mach-O only: an ELF object (a Linux target) gets file.
  if [ "$(uname -s)" = Darwin ] && lipo -archs "$1" 2>/dev/null; then return; fi
  file -b "$1"
}

dir=$(mktemp -d)
cp -R "$FIXTURE/mkinc" "$FIXTURE/calc-lib" "$dir/"
cd "$dir/calc-lib"

"$CMOD" --target "$TARGET" build --verbose 2>&1 | tee build1.log
grep -q 'Ran mkinc \[\[generate\]\] step 1' build1.log || fail "the step did not run"

hosts=(../mkinc/build/host/*-clang)
[ ${#hosts[@]} -eq 1 ] && [ -d "${hosts[0]}" ] || fail "not one host directory: ${hosts[*]}"
default=$(basename "${hosts[0]}")
tool=${hosts[0]}/mkinc
[ -f "$tool" ] || fail "no tool at $tool"
seen=$(arch "$tool")
echo "tool $tool: $seen"
case $seen in *"$TOOL_ARCH"*) ;; *) fail "the tool is '$seen', not $TOOL_ARCH" ;; esac
[ ! -e ../mkinc/build/debug ] || fail "mkinc was built for the target"

objects=$(find build/debug -name '*.o')
[ "$(echo "$objects" | wc -l | tr -d ' ')" = 1 ] || fail "not one object: $objects"
seen=$(arch "$objects")
echo "object $objects: $seen"
case $seen in *"$OBJECT_ARCH"*) ;; *) fail "the object is '$seen', not $OBJECT_ARCH" ;; esac
[ -f build/debug/libcalc-lib.a ] || fail "no libcalc-lib.a"
echo "ok: a $TOOL_ARCH tool, a $OBJECT_ARCH object"

host_target=
for candidate in $HOST_TARGETS; do
  if [ "$candidate-clang" != "$default" ]; then host_target=$candidate; break; fi
done
[ -n "$host_target" ] || fail "every HOST_TARGET candidate is the default host directory $default"
if [ "${host_target%%-*}" = "${default%%-*}" ]; then
  HOST_TARGET=$host_target "$CMOD" --target "$TARGET" build --verbose 2>&1 | tee build2.log
  tool=../mkinc/build/host/$host_target-clang/mkinc
  [ -f "$tool" ] || fail "HOST_TARGET=$host_target built no $tool"
  seen=$(arch "$tool")
  case $seen in *"$TOOL_ARCH"*) ;; *) fail "the HOST_TARGET tool is '$seen'" ;; esac
  echo "ok: HOST_TARGET=$host_target built $tool ($seen)"
else
  HOST_TARGET=$host_target "$CMOD" --target "$TARGET" build --dry-run 2>&1 | tee dry.log
  grep -qE "host link .*build/host/$host_target-clang/mkinc" dry.log ||
    fail "HOST_TARGET=$host_target did not plan mkinc under build/host/$host_target-clang"
  echo "ok: HOST_TARGET=$host_target plans mkinc under build/host/$host_target-clang"
fi
