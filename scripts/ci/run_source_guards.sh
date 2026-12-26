#!/usr/bin/env bash
#
# The fast half of the guard registry, for the pre-commit hook:
# `run_guards.sh --fast`, every enforcing row that needs no network, side by
# side. The list is the registry's own (scripts/ci/run_guards.sh and
# scripts/ci/guards.manifest), so a guard added to the tree is picked up on the
# next commit with no edit here.
#
# ## Why only the enforcing rows
#
# The self-tests are left to CI: the e2e harness ones drive watchdogs and wait
# through fixtures (run-ios-sim-scenario alone is ~24 s, the wire-journal
# oracles ~15 s each), which is fine for CI and far too slow for something that
# runs on every commit. The enforcing rows are the opposite: greps over the
# tree with nothing to wait on. The privacy ratchet is left out too, because
# it fetches its baseline commit.
#
# That fast half is also the half that keeps catching things. In CI run
# 31216078806 `check_location_access_gate.sh` went red because a stagger
# refactor moved a `.timeout(` one call deeper than the guard could follow —
# visible in a two-second grep, paid for with a full CI round-trip instead.
#
# ## What this does NOT do
#
# It reads the WORKING TREE, not the staged content — same as the coverage
# manifest lint already on this hook. So it can flag an edit you have not staged
# yet, and (rarely) miss a bad staged change you have already fixed unstaged.
# Isolating the index properly means stashing, which can lose work; for an
# advisory that trade is not worth it. CI remains the authority.
#
# Usage:
#   bash scripts/ci/run_source_guards.sh            # run them
#   bash scripts/ci/run_source_guards.sh --list     # print what would run
#
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

if [[ "${1:-}" == "--list" ]]; then
  exec bash "${HERE}/run_guards.sh" --list --fast
fi

out="$(mktemp -d)"
trap 'rm -rf "${out}"' EXIT
bash "${HERE}/run_guards.sh" --fast --out "${out}/rows"
