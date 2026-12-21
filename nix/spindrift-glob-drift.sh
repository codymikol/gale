#!/usr/bin/env bash
# Fails when spindrift's internal/glob at HEAD differs from the rev gale's
# port was tested against (R-RUN-2, ADR 0011). The rev is the one recorded in
# crates/gale/tests/fixtures/spindrift/glob-v0.39.1.json.
#
# Usage: nix/spindrift-glob-drift.sh [spindrift clone [ref]]
# Without a clone it fetches https://github.com/jordansmall/spindrift.
# A failure means: port the change to crates/gale/src/glob.rs, record the new
# glob_test.go cases and rev in the fixture, and raise gale's spindrift floor.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
fixture="$root/crates/gale/tests/fixtures/spindrift/glob-v0.39.1.json"
rev=$(jq -r .rev "$fixture")
path=$(jq -r .path "$fixture")

if [ $# -ge 1 ]; then
  repo=$1
  head=$(git -C "$repo" rev-parse "${2:-HEAD}")
else
  repo=$(mktemp -d)
  trap 'rm -rf "$repo"' EXIT
  git -C "$repo" init -q
  git -C "$repo" remote add origin https://github.com/jordansmall/spindrift.git
  git -C "$repo" fetch -q --depth=1 origin HEAD "$rev"
  head=$(git -C "$repo" rev-parse FETCH_HEAD)
fi

if git -C "$repo" diff --quiet "$rev" "$head" -- "$path"; then
  echo "spindrift $path is unchanged since $rev (HEAD $head)."
else
  echo "spindrift $path changed between $rev and HEAD $head:" >&2
  git -C "$repo" diff --stat "$rev" "$head" -- "$path" >&2
  echo "Port the change to crates/gale/src/glob.rs, update $fixture and raise the floor (ADR 0011)." >&2
  exit 1
fi
