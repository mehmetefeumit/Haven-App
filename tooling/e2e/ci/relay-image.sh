#!/usr/bin/env bash
#
# Carries the hermetic relay's Docker image from one job of a run to its
# lanes, so a run asks Docker Hub for it once instead of once per lane.
#
# Every Android lane used to pull the pinned strfry image itself, and one
# refusal from Docker Hub ("authentication required") turned sixteen lanes red
# in a single run, each after its own build. relay-image.yml now pulls it once,
# before any lane starts, and each lane loads that copy.
#
# What a lane runs is still decided by start-strfry.sh alone: it skips its
# pull only when `docker image inspect <name>@sha256:<digest>` finds its own
# pinned reference, and it runs that reference. Docker's containerd image
# store names an image by the digest of its content, and `docker load` keeps
# that id but not the repository name (measured on ubuntu-latest, Docker
# 29.4.2, CI run 50147224156), so `load` gives the image a name in its
# repository and then requires the digest reference to resolve and a container
# to be creatable from it. Docker resolves a digest reference by the digest of
# the content, so a copy that is not the pinned content cannot answer to it,
# and `docker load` exits 0 on a copy with a damaged layer, which only the
# create refuses. Either way `load` fails, and nothing from the copy is run.
#
# Usage:
#   relay-image.sh save <dir>   pull ${STRFRY_IMAGE}, write <dir>/image.ref and
#                               <dir>/image.tar, then prove the copy loads
#   relay-image.sh load <dir>   load that copy; fails unless the reference in
#                               image.ref then resolves locally and docker
#                               can create a container from it
#   relay-image.sh --self-test  no daemon: a stub `docker`
#
# A reference that is a tag, not a digest, cannot be carried: nothing local
# could show a loaded copy is still what the tag names. `save` then writes
# image.ref alone and `load` does nothing, so each lane pulls it as before.
#
# Env:
#   STRFRY_IMAGE              the reference (`save` only; required)
#   RELAY_IMAGE_PULL_ATTEMPTS pulls before giving up (default 5)
#   RELAY_IMAGE_PAUSE         seconds, times the attempt number, between
#                             pulls (default 15)
#
# Exit: 0 done; 1 the registry or the daemon refused, or the loaded copy does
# not answer to its reference (infrastructure, never a product finding);
# 2 usage, or a failed self-test.

set -euo pipefail

readonly DIGEST_REF_RE='^[^@[:space:]]+@sha256:[0-9a-f]{64}$'
# The local name a loaded image is given in its own repository. Never run:
# start-strfry.sh runs the digest reference.
readonly LOCAL_TAG='haven-ci-run'

note() { printf '[relay-image] %s\n' "$*"; }
fail() { printf '::error::relay-image: %s\n' "$*" >&2; exit 1; }
usage() { echo "usage: $0 save <dir> | load <dir> | --self-test" >&2; exit 2; }

pull() {  # <ref>
  local ref="$1" attempt
  local attempts="${RELAY_IMAGE_PULL_ATTEMPTS:-5}" pause="${RELAY_IMAGE_PAUSE:-15}"
  for (( attempt = 1; attempt <= attempts; attempt++ )); do
    docker pull "${ref}" && return 0
    (( attempt == attempts )) && break
    note "pull attempt ${attempt}/${attempts} failed; next in $(( attempt * pause ))s."
    sleep "$(( attempt * pause ))"
  done
  return 1
}

load() {  # <dir>
  local dir="$1" ref repo container
  [[ -f "${dir}/image.ref" ]] || fail "no image.ref in ${dir}: this run's relay image was not fetched."
  ref="$(<"${dir}/image.ref")"
  if [[ ! "${ref}" =~ ${DIGEST_REF_RE} ]]; then
    [[ ! -e "${dir}/image.tar" ]] || fail "image.ref is not a digest reference, yet a copy came with it."
    note "this run's relay image is not pinned by digest, so no copy was carried; each relay start pulls it."
    return 0
  fi
  [[ -f "${dir}/image.tar" ]] || fail "no image.tar in ${dir} beside a digest reference."
  docker load -i "${dir}/image.tar" || fail "docker could not load this run's relay image."
  # `name:tag@sha256:…` is a reference too; the tag is no part of the name.
  repo="${ref%@*}"
  [[ "${repo##*/}" != *:* ]] || repo="${repo%:*}"
  docker tag "${ref##*@}" "${repo}:${LOCAL_TAG}" \
    || fail "the loaded image is not the pinned content (no image with that digest as its id)."
  docker image inspect "${ref}" >/dev/null \
    || fail "the loaded image does not answer to its digest reference."
  container="$(docker create --pull never "${ref}")" \
    || fail "docker cannot create a container from the loaded image: the copy is damaged."
  docker rm "${container}" >/dev/null || fail "docker could not remove the container that proved the copy."
  note "loaded; the pinned reference resolves locally, so no relay start pulls it."
}

save() {  # <dir>
  local dir="$1" ref="${STRFRY_IMAGE:-}"
  [[ -n "${ref}" ]] || { echo "relay-image.sh save: STRFRY_IMAGE is not set" >&2; exit 2; }
  mkdir -p "${dir}"
  rm -f "${dir}/image.tar"
  printf '%s\n' "${ref}" > "${dir}/image.ref"
  if [[ ! "${ref}" =~ ${DIGEST_REF_RE} ]]; then
    note "the relay image is not pinned by digest, so no copy is carried; each relay start pulls it."
    return 0
  fi
  pull "${ref}" || fail "Docker Hub did not serve the relay image in ${RELAY_IMAGE_PULL_ATTEMPTS:-5} attempts. Re-run this job; no lane has started."
  docker save "${ref}" -o "${dir}/image.tar" || fail "docker could not save the relay image."
  # Proved here, once, before any lane loads it: without the pulled image,
  # the copy alone must bring the reference back.
  docker rmi "${ref}" >/dev/null || fail "docker could not remove the pulled image before the proof."
  load "${dir}"
}

# A stub `docker` on PATH: every call is appended to ${FAKE}/calls, and the
# store is one file, ${FAKE}/named, present while the digest reference
# resolves. Failures are planted as files: pull-fails (a count), and
# <verb>-fails for save, rmi, load, tag and create; still-unnamed (the tag does
# not make the reference resolve).
self_test() {
  local tmp ran=0 failed=0 rc
  tmp="$(mktemp -d)"
  trap 'rm -rf "${tmp}"' RETURN
  local fake="${tmp}/fake" bin="${tmp}/bin" dir="${tmp}/out"
  local ref="dockurr/strfry@sha256:$(printf 'a%.0s' {1..64})"
  mkdir -p "${bin}"
  cat > "${bin}/docker" <<'STUB'
#!/usr/bin/env bash
echo "$*" >> "${FAKE}/calls"
case "$1" in
  pull)
    left="$(cat "${FAKE}/pull-fails" 2>/dev/null || echo 0)"
    if (( left > 0 )); then echo $(( left - 1 )) > "${FAKE}/pull-fails"; exit 1; fi
    : > "${FAKE}/named" ;;
  save) [[ -e "${FAKE}/save-fails" ]] && exit 1; echo fresh > "$4" ;;
  rmi) [[ -e "${FAKE}/rmi-fails" ]] && exit 1; rm -f "${FAKE}/named" ;;
  load) [[ ! -e "${FAKE}/load-fails" ]] ;;
  tag)
    [[ -e "${FAKE}/tag-fails" ]] && exit 1
    [[ -e "${FAKE}/still-unnamed" ]] || : > "${FAKE}/named" ;;
  image) [[ -e "${FAKE}/named" ]] ;;
  create) [[ -e "${FAKE}/create-fails" ]] && exit 1; echo c0ffee ;;
  rm) ;;
  *) exit 64 ;;
esac
STUB
  chmod +x "${bin}/docker"

  _run() {  # <verb> — in a subshell, since fail() exits
    ( export PATH="${bin}:${PATH}" FAKE="${fake}" RELAY_IMAGE_PAUSE=0 RELAY_IMAGE_PULL_ATTEMPTS=3
      "$1" "${dir}" ) >/dev/null 2>&1
  }
  _reset() { rm -rf "${fake}" "${dir}"; mkdir -p "${fake}" "${dir}"; : > "${fake}/calls"; unset STRFRY_IMAGE; }
  _carried() { printf '%s\n' "${ref}" > "${dir}/image.ref"; : > "${dir}/image.tar"; }
  _case() {  # <name> <want-rc> <verb> [<check>...] — each check is a command that must hold
    local name="$1" want="$2" verb="$3" ok=1 c; shift 3
    rc=0; _run "${verb}" || rc=$?
    (( rc == want )) || ok=0
    for c in "$@"; do eval "${c}" >/dev/null 2>&1 || ok=0; done
    ran=$(( ran + 1 ))
    if (( ok )); then echo "  ok   ${name}"
    else echo "  FAIL ${name}: rc ${rc} (want ${want}), or a check did not hold" >&2; failed=$(( failed + 1 )); fi
  }
  local calls="${fake}/calls"

  _reset; export STRFRY_IMAGE="${ref}"
  _case 'save pulls once, saves, and proves the copy without the pulled image' 0 save \
    "[[ \$(grep -c '^pull ' '${calls}') == 1 ]]" "[[ -f '${dir}/image.tar' ]]" \
    "[[ \$(<'${dir}/image.ref') == '${ref}' ]]" \
    "[[ \$(grep -nE '^(rmi|load) ' '${calls}' | cut -d: -f2 | cut -d' ' -f1 | tr '\n' ' ') == 'rmi load ' ]]"
  _reset; export STRFRY_IMAGE="${ref}"; echo 2 > "${fake}/pull-fails"
  _case 'save rides out two refused pulls' 0 save "[[ \$(grep -c '^pull ' '${calls}') == 3 ]]"
  _reset; export STRFRY_IMAGE="${ref}"; echo 3 > "${fake}/pull-fails"
  _case 'save fails when every pull is refused, and saves nothing' 1 save \
    "[[ ! -e '${dir}/image.tar' ]]" "! grep -q '^save ' '${calls}'"
  _reset; export STRFRY_IMAGE="${ref}"; : > "${fake}/still-unnamed"
  _case 'save fails when its own copy does not bring the reference back' 1 save
  _reset; export STRFRY_IMAGE="${ref}"; : > "${fake}/save-fails"
  _case 'save fails when docker cannot save' 1 save
  _reset; export STRFRY_IMAGE="${ref}"; : > "${fake}/rmi-fails"
  _case 'save fails when the pulled image cannot be removed before the proof' 1 save
  _reset; export STRFRY_IMAGE="${ref}"; echo stale > "${dir}/image.tar"; echo 3 > "${fake}/pull-fails"
  _case 'save leaves no earlier copy behind when it fails' 1 save "[[ ! -e '${dir}/image.tar' ]]"
  _reset; export STRFRY_IMAGE='dockurr/strfry@sha256:abc'
  _case 'save carries no copy of a malformed digest reference' 0 save "[[ ! -s '${calls}' ]]" "[[ ! -e '${dir}/image.tar' ]]"
  _reset; export STRFRY_IMAGE='dockurr/strfry:latest'
  _case 'save carries no copy of a tag' 0 save \
    "[[ ! -s '${calls}' ]]" "[[ ! -e '${dir}/image.tar' ]]" "[[ \$(<'${dir}/image.ref') == 'dockurr/strfry:latest' ]]"
  _reset
  _case 'save without a reference is a usage error' 2 save
  _reset; _carried
  _case 'load names the image by its digest and requires the reference to resolve' 0 load \
    "grep -qx 'tag sha256:${ref##*:} dockurr/strfry:${LOCAL_TAG}' '${calls}'" \
    "grep -qx 'image inspect ${ref}' '${calls}'" "grep -qx 'create --pull never ${ref}' '${calls}'" \
    "grep -qx 'rm c0ffee' '${calls}'"
  _reset; printf '%s\n' "dockurr/strfry:1.1.0@${ref##*@}" > "${dir}/image.ref"; : > "${dir}/image.tar"
  _case 'load names a name:tag@digest reference by its name alone' 0 load \
    "grep -qx 'tag sha256:${ref##*:} dockurr/strfry:${LOCAL_TAG}' '${calls}'"
  _reset; printf '%s\n' "localhost:5000/strfry@${ref##*@}" > "${dir}/image.ref"; : > "${dir}/image.tar"
  _case 'load keeps a registry port in the name' 0 load \
    "grep -qx 'tag sha256:${ref##*:} localhost:5000/strfry:${LOCAL_TAG}' '${calls}'"
  _reset; _carried; : > "${fake}/load-fails"
  _case 'load fails when docker cannot load the copy' 1 load "! grep -q '^tag ' '${calls}'"
  _reset; _carried; : > "${fake}/create-fails"
  _case 'load fails when no container can be created from the copy' 1 load
  _reset; _carried; : > "${fake}/tag-fails"
  _case 'load fails when the loaded image is not the pinned content' 1 load
  _reset; _carried; : > "${fake}/still-unnamed"
  _case 'load fails when the reference does not resolve' 1 load
  _reset; echo 'dockurr/strfry:latest' > "${dir}/image.ref"
  _case 'load does nothing for a tag' 0 load "[[ ! -s '${calls}' ]]"
  _reset; echo 'dockurr/strfry:latest' > "${dir}/image.ref"; : > "${dir}/image.tar"
  _case 'load refuses a copy that came with a tag' 1 load "[[ ! -s '${calls}' ]]"
  _reset; printf '%s\n' "${ref}" > "${dir}/image.ref"
  _case 'load fails on a digest reference with no copy' 1 load "[[ ! -s '${calls}' ]]"
  _reset
  _case 'load fails when nothing was fetched' 1 load "[[ ! -s '${calls}' ]]"

  if (( failed > 0 || ran != 21 )); then
    echo "relay-image.sh --self-test: FAILED (${failed} failed, ${ran} of 21 cases ran)" >&2
    return 2
  fi
  echo "relay-image.sh --self-test: all ${ran} cases passed"
}

case "${1:-}" in
  --self-test) self_test ;;
  save|load) [[ $# -eq 2 && -n "$2" ]] || usage; "$1" "$2" ;;
  *) usage ;;
esac
