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
# Needs git, curl, network access to github.com (the previous release and
# every beta, from this clone's tags and origin's, are installed with
# install.sh to check an upgrade; CMOD_PREVIOUS=vX.Y.Z names another
# previous release), and a Clang that builds C++20 modules with its
# clang-scan-deps (CXX and SCAN_DEPS, or on PATH).
# cmake and ninja are optional (the CMake export check is skipped without
# them), and so is clang-format (cmod fmt is skipped without it).
#
# It runs every command ADR 0010 promises; a test in cli_integration.rs
# fails if one is no longer run.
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

step "files from a newer cmod are refused, not misread (ADR 0010, B1)"
mkdir formats && cd formats
"$CMOD" init
printf 'version = 99\nfuture_key = "x"\n' > cmod.lock
cp cmod.lock lock.before
for cmd in build resolve; do
  if "$CMOD" $cmd > $cmd.log 2>&1; then fail "cmod $cmd accepted a version 99 cmod.lock"; fi
  grep -q 'written by a newer cmod' $cmd.log || { cat $cmd.log; fail "cmod $cmd: no 'newer cmod' error"; }
done
cmp -s cmod.lock lock.before || fail "cmod resolve replaced a cmod.lock from a newer cmod"
echo "ok: a version 99 cmod.lock is refused and left as it was"
rm cmod.lock lock.before
printf '\n[bulid]\nlto = true\n' >> cmod.toml
if "$CMOD" build > build.log 2>&1; then fail "cmod build accepted a [bulid] table"; fi
grep -q 'did you mean `build`' build.log || { cat build.log; fail "no suggestion for [bulid]"; }
sed -i.bak '/^\[bulid\]$/,$d' cmod.toml && rm -f cmod.toml.bak
sed -i.bak 's/^type = "binary"$/typ = "binary"/' cmod.toml && rm -f cmod.toml.bak
if "$CMOD" build > build.log 2>&1; then fail "cmod build accepted [build] typ"; fi
grep -q 'did you mean `type`' build.log || { cat build.log; fail "no suggestion for typ"; }
echo "ok: an unknown table, or key in a table, in cmod.toml is refused"
cd "$WORK"

# The release tags up to this version, oldest first, from this clone and
# from origin: a clone can lack the newest, and CI's has none. `sort -V`
# orders alpha.9 before alpha.10; the suffix puts a final 0.1.0 after its
# pre-releases.
release_tags() {
  local origin_tags
  origin_tags=$(git -C "$REPO" ls-remote --tags --refs origin 'v[0-9]*') || return 1
  { git -C "$REPO" tag --list 'v[0-9]*'
    printf '%s\n' "$origin_tags" | sed -n 's|.*refs/tags/||p'
    echo "v$VERSION"
  } | sed '/-/!s/$/-zfinal/' | sort -V | uniq | sed 's/-zfinal$//' \
    | awk -v cur="v$VERSION" '!past {print} $0 == cur {past=1}'
}
TAGS=$(release_tags) || fail "could not list origin's release tags"
PREV=${CMOD_PREVIOUS:-$(printf '%s\n' "$TAGS" | awk -v cur="v$VERSION" '$0 != cur {last=$0} END {print last}')}
[ -n "$PREV" ] || fail "no release before $VERSION in this clone's or origin's tags: set CMOD_PREVIOUS"
# Every beta, and the previous release whatever it is. This version's own
# beta counts once it is published: between releases main still has its
# version, and a project made by it must build with main.
UPGRADE_FROM=$PREV
for tag in $(printf '%s\n' "$TAGS" | grep -E '^v[0-9.]+-beta\.[0-9]+$' || true); do
  [ "$tag" != "$PREV" ] || continue
  # Only a 404 means that: after any other answer, installing it decides.
  if [ "$tag" = "v$VERSION" ] && [ "$(curl -sI -o /dev/null -w '%{http_code}' \
    "https://github.com/satishbabariya/cmod/releases/download/$tag/checksums-$tag.sha256")" = 404 ]; then
    echo "== skipped: an upgrade from $tag, the version under test (not published)"
    continue
  fi
  UPGRADE_FROM="$UPGRADE_FROM $tag"
done

# A subshell, with a HOME of its own: one release's cache must not supply
# what another's project needs.
upgrade_from() ( # upgrade_from <tag>
  from=$1
  export HOME=$WORK/upgrade-$from/home
  mkdir -p "$HOME"
  cd "$WORK/upgrade-$from"
  # Installed into this HOME, as a user upgrading would have it.
  sh "$REPO/install.sh" --version "$from" > install.log 2>&1 \
    || { cat install.log; fail "could not install $from"; }
  OLD=$HOME/.cmod/bin/cmod
  [ "$(run_out "$OLD" --version)" = "cmod ${from#v}" ] || fail "$OLD is not $from"
  mkdir upgrade && cd upgrade
  "$OLD" init
  "$OLD" add github.com/cmod-ecosystem/json --branch cmod-support
  cat > src/main.cpp <<'CPP'
#include <cstdio>
#include <nlohmann/json.hpp>
import local.upgrade;
int main() {
    auto j = nlohmann::json::parse(R"({"answer": 42})");
    std::printf("%d\n", j["answer"].get<int>());
    return 0;
}
CPP
  "$OLD" build
  expect "$from builds it" "42" "$(run_out "$OLD" run -q)"
  cp cmod.lock lock.before
  cp cmod.toml toml.before
  # Then the new cmod, in the same tree and build directory: --locked accepts
  # the old lock, and neither build rewrites the lock or the manifest.
  "$CMOD" --locked build
  expect "$VERSION builds $from's project --locked" "42" "$(run_out "$CMOD" --locked run -q)"
  "$CMOD" build
  cmp -s cmod.lock lock.before || { diff lock.before cmod.lock || true; fail "$VERSION rewrote $from's cmod.lock"; }
  cmp -s cmod.toml toml.before || { diff toml.before cmod.toml || true; fail "$VERSION rewrote $from's cmod.toml"; }
  echo "ok: $from's cmod.lock and cmod.toml are left as they were"
)
for tag in $UPGRADE_FROM; do
  step "a project made by $tag builds unchanged (ADR 0010, B2; ADR 0011, C5)"
  upgrade_from "$tag"
done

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

step "a test framework as a dev-dependency: locked, tests only (#256)"
mkdir devuser && cd devuser
"$CMOD" init
"$CMOD" add --dev github.com/cmod-ecosystem/googletest --branch cmod-support
grep -q 'cmod-ecosystem/googletest' cmod.toml || fail "the dev-dependency was not written"
mkdir -p tests
cat > tests/gtest_test.cpp <<'CPP'
#include <gtest/gtest.h>
TEST(Smoke, Adds) { EXPECT_EQ(1 + 1, 2); }
int main(int argc, char** argv) {
    testing::InitGoogleTest(&argc, argv);
    return RUN_ALL_TESTS();
}
CPP
grep -q 'cmod-ecosystem/googletest' cmod.lock || fail "cmod.lock lacks the dev-dependency"
"$CMOD" -v build > build.log 2>&1 || { cat build.log; fail "build with a dev-dependency"; }
if grep -q 'googletest/src' build.log; then fail "cmod build built the dev-dependency"; fi
"$CMOD" --locked test 2>&1 | tee test.log
grep -q 'gtest_test' test.log || fail "the googletest test did not run"
cd "$WORK"

step "a workspace made with cmod init: build, list, test (#247)"
mkdir ws2 && cd ws2
"$CMOD" init --workspace --name ws2
mkdir core app
(cd core && "$CMOD" init --name core)
(cd app && "$CMOD" init --name app)
"$CMOD" workspace list 2>&1 | tee list.log
grep -q 'core' list.log && grep -q 'app' list.log || fail "cmod workspace list lacks a member"
"$CMOD" test 2>&1 | tee test.log
grep -q 'core: 1 passed, 0 failed' test.log && grep -q 'app: 1 passed, 0 failed' test.log \
  || fail "a member's test failed at the workspace root"
echo "ok: each member's test passes at the workspace root"
cd "$WORK"

step "the other promised commands (ADR 0010, B3)"
cd jsonuser
"$CMOD" resolve
"$CMOD" update
"$CMOD" --locked build
"$CMOD" plan > plan.json
grep -q '"module_name": "nlohmann.json"' plan.json || fail "cmod plan lacks nlohmann.json"
"$CMOD" explain local.jsonuser > explain.log
grep -q 'UP TO DATE' explain.log || { cat explain.log; fail "cmod explain: a built module needs a rebuild"; }
"$CMOD" graph --format dot > graph.dot
grep -q '^digraph' graph.dot || fail "cmod graph printed no DOT graph"
"$CMOD" check
"$CMOD" status
"$CMOD" toolchain show
"$CMOD" toolchain check
"$CMOD" tidy 2>&1 | tee tidy.log
grep -q 'all dependencies are used' tidy.log || fail "cmod tidy: the json dependency is used"
"$CMOD" lint
# clang-format on PATH, or beside the compiler (Homebrew's LLVM)
if command -v clang-format >/dev/null || [ -x "$(dirname "${CXX:-/none/c++}")/clang-format" ]; then
  "$CMOD" fmt
  "$CMOD" fmt --check
  "$CMOD" build
  expect "json consumer runs after cmod fmt" "42" "$(run_out "$CMOD" run -q)"
else
  echo "== skipped: cmod fmt (no clang-format)"
fi
"$CMOD" vendor
rm -rf build
"$CMOD" --offline --locked build
expect "json consumer runs from vendor/, offline" "42" "$(run_out "$CMOD" --offline run -q)"
"$CMOD" cache status
"$CMOD" cache gc
"$CMOD" cache clean
"$CMOD" clean
[ ! -e build/debug ] || fail "cmod clean left build/debug"
"$CMOD" remove github.com/cmod-ecosystem/json
if grep -q 'cmod-ecosystem/json' cmod.toml; then fail "cmod remove left the dependency"; fi
echo "ok: every promised command ran"
cd "$WORK"

step "the editor server: a dependency's modules, and a misspelt key"
# A git dependency whose module is not named as its key, as
# cmod-ecosystem/maths's are: small, so that every Clang cmod supports
# builds it (Clang 17 does not build maths with GCC 14's headers).
mkdir -p editor-dep/src
cat > editor-dep/cmod.toml <<'TOML'
[package]
name = "shapes"
version = "1.0.0"

[build]
type = "static-lib"
TOML
printf 'export module sm.vec;\nexport int dims() { return 3; }\n' > editor-dep/src/vec.cppm
(cd editor-dep && git init -q && git add -A \
  && git -c user.name=t -c user.email=t@example.com commit -qm v1 && git tag v1.0.0)
mkdir editor && cd editor
"$CMOD" init
cat >> cmod.toml <<TOML

[dependencies."github.com/acme/shapes"]
git = "file://$WORK/editor-dep"
version = "^1"
TOML
cat > src/main.cpp <<'CPP'
import sm.vec;
import local.editor;
int main() { return dims() == 3 ? 0 : 1; }
CPP
CMOD_ALLOW_LOCAL_GIT_URLS=1 "$CMOD" build
CMOD_ALLOW_LOCAL_GIT_URLS=1 "$CMOD" run -q
# lsp <file> <text>: open <file> in the editor as <text>, save it, and
# complete at the end of <text>'s first line.
lsp() {
  local uri="file://$PWD/$1" text=$2 msg
  for msg in \
    '"id":1,"method":"initialize","params":{"rootUri":"file://'"$PWD"'"}' \
    '"method":"textDocument/didOpen","params":{"textDocument":{"uri":"'"$uri"'","text":"'"$text"'"}}' \
    '"method":"textDocument/didSave","params":{"textDocument":{"uri":"'"$uri"'"}}' \
    '"id":2,"method":"textDocument/completion","params":{"textDocument":{"uri":"'"$uri"'"},"position":{"line":0,"character":'"${#text}"'}}' \
    '"id":3,"method":"shutdown"'; do
    msg="{\"jsonrpc\":\"2.0\",$msg}"
    printf 'Content-Length: %d\r\n\r\n%s' "${#msg}" "$msg"
  done | "$CMOD" lsp
}
lsp src/main.cpp "import sm." > lsp.log
if grep -q 'cmod-unknown-import' lsp.log; then cat lsp.log; fail "cmod lsp reports an import that builds"; fi
grep -q '"newText":"sm.vec;"' lsp.log || { cat lsp.log; fail "cmod lsp does not complete sm.vec"; }
echo 'import sm.nothing;' >> src/main.cpp
lsp src/main.cpp "import github" > lsp.log
grep -q "module 'sm.nothing' not found" lsp.log || { cat lsp.log; fail "cmod lsp accepts an unknown import"; }
if grep -q '"newText":"github' lsp.log; then cat lsp.log; fail "cmod lsp completes an import with a dependency's key"; fi
printf '\n[bulid]\nlto = true\n' >> cmod.toml
lsp cmod.toml "" > lsp.log
grep -q 'did you mean `build`' lsp.log || { cat lsp.log; fail "cmod lsp does not report [bulid]"; }
echo "ok: cmod lsp checks and completes imports, and checks cmod.toml"
cd "$WORK"

step "a code generator (ADR 0006): local tool"
cp -R "$FIXTURES/mkinc" "$FIXTURES/calc" .
(cd calc && "$CMOD" build)
expect "calc prints its generated table" "add=0 sub=1 mul=2 " \
  "$(./calc/build/debug/calc | tr -d '\r' | tr '\n' ' ')"
ls mkinc/build/host/*/mkinc* >/dev/null || fail "mkinc not built for the host"

step "a code generator from git: refused without consent, built with it"
"$REPO/scripts/generator-consent-smoke.sh" "$CMOD" clang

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
