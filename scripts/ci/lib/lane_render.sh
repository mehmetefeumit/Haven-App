# shellcheck shell=bash
#
# The workflow directory as the Android lanes run, sourced by the workflow
# guards that read lane workflows as text.
#
# e2e-android-lanes.yml is a template: its caps, emulator options and drive
# command are `${{ matrix.* }}` values that tooling/e2e/lanes.json decides. A
# guard reading the template would see no number to compare and no command
# to follow, so it reads `lane.sh render`'s copy instead — one job per row,
# with the values and the command `lane.sh drive` runs written in — and holds
# each row to the same rules a hand-written lane meets
# (docs/CI_RESTRUCTURE_PLAN.md A.5).

# lane_render_workflows <repo root> <out dir> — copies the repository's
# workflow files into <out dir>, the lane template replaced by its rendering.
# Returns 2, saying why on stderr, when there is no template, or its rendering
# fails or holds no lane: a guard that cannot see the lanes must not pass them.
lane_render_workflows() {
  local root="$1" out="$2" f
  mkdir -p "${out}"
  for f in "${root}"/.github/workflows/*.yml "${root}"/.github/workflows/*.yaml; do
    [[ -e "${f}" ]] && cp "${f}" "${out}/"
  done
  if [[ ! -f "${root}/.github/workflows/e2e-android-lanes.yml" ]]; then
    echo "lane_render: ${root} has no .github/workflows/e2e-android-lanes.yml; if the template was renamed, name it here" >&2
    return 2
  fi
  if ! HAVEN_LANE_REPO_ROOT="${root}" bash "${root}/tooling/e2e/ci/lane.sh" render "${out}/e2e-android-lanes.yml" >/dev/null; then
    echo "lane_render: tooling/e2e/ci/lane.sh render failed; the lane workflow cannot be checked" >&2
    return 2
  fi
  if ! grep -qE '^  lane-[a-z0-9-]+:$' "${out}/e2e-android-lanes.yml"; then
    echo "lane_render: the rendered lane workflow holds no lane" >&2
    return 2
  fi
}
