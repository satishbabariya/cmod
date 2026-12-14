#!/bin/sh
# Print the CHANGELOG.md section of a release: the GitHub release body
# (ADR 0010, B8). The Release workflow runs it for the tag it publishes.
#
# Usage: scripts/release-notes.sh <version or tag> [changelog]
#   e.g. scripts/release-notes.sh v0.1.0-alpha.21
#
# Fails, so nothing is published, when the changelog has no section for the
# version, or when the section has behaviour changes (`### Changed`) that
# are not its first subsection: users read those first.
set -eu
version=${1#v}
changelog=${2:-CHANGELOG.md}

notes=$(awk -v heading="## [$version]" '
  index($0, heading) == 1 { on = 1; next }
  on && /^## \[/ { exit }
  on { print }
' "$changelog")

if [ -z "$(printf '%s' "$notes" | tr -d '[:space:]')" ]; then
  echo "release-notes: $changelog has no section for $version" >&2
  exit 1
fi
first=$(printf '%s\n' "$notes" | grep -m1 '^### ' || true)
if printf '%s\n' "$notes" | grep -q '^### Changed' && [ "$first" != "### Changed" ]; then
  echo "release-notes: in $changelog, $version's behaviour changes (### Changed) must come first, before $first" >&2
  exit 1
fi
printf '%s\n' "$notes"
