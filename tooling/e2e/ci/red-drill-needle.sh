#!/usr/bin/env bash
# RED DRILL (never merged): puts the canary coordinate the scanner tooling
# defines (host-needles.sh) into what every lane's failure diagnostics print
# (`df -h`), a capture only the workflow and lane.sh scan.
set -euo pipefail
# shellcheck source=tooling/e2e/ci/host-needles.sh
source "$(dirname "${BASH_SOURCE[0]}")/host-needles.sh"
sudo -n mkdir -p "/mnt/${HN_COORD_CANARY}"
sudo -n mount -t tmpfs -o size=1m drill "/mnt/${HN_COORD_CANARY}"
