#!/usr/bin/env bash
# Use each cmod-ecosystem port the way a user would: a new project
# (`cmod init`), the port added with `cmod add ... --branch cmod-support`,
# and a program in ecosystem/<consumer>/main.cpp that calls code compiled
# into the library. The program's output must contain every line of
# ecosystem/<consumer>/expected.txt, and a second `--locked` build must
# compile and link nothing. Every consumer runs, so one run reports them all.
#
# Usage: scripts/ecosystem-check.sh <path-to-cmod> [consumer...]
#   consumers: the directories under ecosystem/ (default: all of them)
#
# Environment:
#   ECOSYSTEM_BRANCH     the ports' branch to use (default: cmod-support)
#   ECOSYSTEM_PORTS_DIR  use local clones (<dir>/<port>) as path dependencies
#                        instead of GitHub, to try a port change before it
#                        is pushed
#   ECOSYSTEM_COMPILER   the consumers' [toolchain] compiler (default: clang)
#
# Needs git, network access to github.com, and a compiler cmod can use for
# C++20 modules (CXX, and SCAN_DEPS for Clang).
set -uo pipefail

CMOD=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
shift
REPO=$(cd "$(dirname "$0")/.." && pwd)
BRANCH=${ECOSYSTEM_BRANCH:-cmod-support}
COMPILER=${ECOSYSTEM_COMPILER:-clang}
if [ $# -gt 0 ]; then
  CONSUMERS=("$@")
else
  CONSUMERS=()
  for d in "$REPO"/ecosystem/*/; do CONSUMERS+=("$(basename "$d")"); done
fi

WORK=$(mktemp -d)
export HOME=$WORK/home
mkdir -p "$HOME"
SUMMARY=${GITHUB_STEP_SUMMARY:-/dev/null}
echo "cmod: $("$CMOD" --version); ports: ${ECOSYSTEM_PORTS_DIR:-github.com/cmod-ecosystem@$BRANCH}"
printf '| consumer | port | result |\n|---|---|---|\n' >> "$SUMMARY"

check() { # check <consumer>: fails on the first problem
  local name=$1 src=$REPO/ecosystem/$1 port
  port=$(cat "$src/port")
  mkdir "$WORK/$name" && cd "$WORK/$name" || return 1
  "$CMOD" init --name consumer || return 1
  sed -i.bak "s/^compiler = \"clang\"/compiler = \"$COMPILER\"/" cmod.toml && rm cmod.toml.bak
  if [ -n "${ECOSYSTEM_PORTS_DIR:-}" ]; then
    "$CMOD" add "github.com/cmod-ecosystem/$port" --path "$ECOSYSTEM_PORTS_DIR/$port" || return 1
  else
    "$CMOD" add "github.com/cmod-ecosystem/$port" --branch "$BRANCH" || return 1
  fi
  cp "$src/main.cpp" src/main.cpp
  "$CMOD" build || return 1
  local out
  out=$(./build/debug/consumer 2>&1 | tr -d '\r')
  echo "$out"
  while IFS= read -r line; do
    line=${line%$'\r'} # Git for Windows may check expected.txt out with CRLF
    if ! printf '%s\n' "$out" | grep -qxF -- "$line"; then
      echo "::error::$name: the output lacks the line: $line"
      return 1
    fi
  done < "$src/expected.txt"
  "$CMOD" --locked build 2>&1 | tee second.log
  if grep -qE '^ *(Compiled|Linked) ' second.log; then
    echo "::error::$name: a second build compiled or linked"
    return 1
  fi
}

failed=()
for name in "${CONSUMERS[@]}"; do
  echo "::group::$name"
  start=$(date +%s)
  (check "$name")
  rc=$?
  took=$(( $(date +%s) - start ))
  echo "::endgroup::"
  if [ $rc -eq 0 ]; then
    echo "ok: $name (${took}s)"
    echo "| $name | $(cat "$REPO/ecosystem/$name/port") | pass (${took}s) |" >> "$SUMMARY"
  else
    echo "FAIL: $name (${took}s)"
    echo "| $name | $(cat "$REPO/ecosystem/$name/port") | FAIL |" >> "$SUMMARY"
    failed+=("$name")
  fi
done
rm -rf "$WORK"
if [ ${#failed[@]} -gt 0 ]; then
  echo "::error::ecosystem consumers failed: ${failed[*]}"
  exit 1
fi
echo "all ${#CONSUMERS[@]} ecosystem consumers passed"
