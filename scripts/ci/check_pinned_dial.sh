#!/usr/bin/env bash
# CI guard: what Haven and its soak rig assume of a relay's dial is what the
# pinned nostr-sdk, and Haven's own relay manager, say.
#
# Three things rest on numbers and a branch no Rust expression can name:
#
#   1. ONE DIAL. The live pools register every relay with `reconnect(false)`
#      (check_engine_client_options.sh check 13), because with it off
#      nostr-sdk's connection task, when a dial fails or a connection ends,
#      drops its attempt and goes `Idle`: nothing dials again until Haven does.
#      Were that branch to change, a task of a live pool could dial behind a
#      pause or a stop.
#   2. THE DIAL'S TIMEOUT. The soak rig's bound for a live relay to get a
#      dropped socket back (tooling/soak/src/oracle/bounds.rs
#      `POOL_DIAL_TIMEOUT_SECS`) prices one dial at nostr-sdk's default
#      `connect_timeout`, which is private to it, and Haven sets no other on a
#      relay.
#   3. THE PUBLISH BOUNDS. The rig's `withheld_publish_ladder`,
#      `location_publish_window`, `profile_offer` and `key_package_round_trip`
#      are sums of constants private to haven-core's relay manager.
#
# (1) and (2) read the sources cargo resolved, at the rev
# scripts/ci/mdk_pins.env pins, so the guard is enforced in rust-check.yml's
# soak-tooling job, before the rig's tests; its self-test runs with the guards.
#
# Usage:
#   check_pinned_dial.sh              # check the repo against the pin
#   check_pinned_dial.sh --self-test
#
# Exit codes: 0 pass; 1 an assumption no longer holds; 2 misuse, no checkout at
# the pinned rev, or a file this guard reads is missing.

set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${HERE}/../.." && pwd)"
readonly HERE REPO_ROOT
# shellcheck source=scripts/ci/lib/pinned_checkout.sh
. "${HERE}/lib/pinned_checkout.sh"
readonly INNER="nostr-sdk/src/relay/inner.rs"
readonly OPTIONS="nostr-sdk/src/relay/options.rs"
readonly BOUNDS="tooling/soak/src/oracle/bounds.rs"
readonly MANAGER="haven-core/src/relay/manager.rs"
readonly SELF_TEST_FIXTURES=17

# One method of an impl on one line, whitespace and `//` comments dropped.
method() { # method <file> <name>
  awk -v want="$2" '
    !on && $0 ~ "^    (pub(\\([a-z]+\\))? )?(async )?fn " want "\\(" { on = 1 }
    on { t = $0; sub(/\/\/.*$/, "", t); gsub(/[[:space:]]/, "", t); printf "%s", t }
    on && /^    \}$/ { exit }
  ' "$1"
}

check_dial() { # check_dial <nostr repository> <Haven root>
  local nostr="$1" root="$2" fail=0 f body pinned rig want
  for f in "${nostr}/${INNER}" "${nostr}/${OPTIONS}" "${root}/${BOUNDS}" "${root}/${MANAGER}"; do
    [[ -f "${f}" ]] || { echo "ERROR: ${f} not found" >&2; return 2; }
  done
  _fail() { echo "FAIL: $*" >&2; fail=1; }

  # 1. One dial, then `Idle`.
  body="$(method "${nostr}/${INNER}" connect_and_run)"
  [[ "${body}" == *'Ok((ws_tx,ws_rx))=>{'*'self.post_connection('*'self.schedule_reconnect(attempt);}Err(error)=>self.connection_failed(attempt,'* ]] \
    || _fail "[1] nostr-sdk's connection task no longer ends a dial in connection_failed and a connection in schedule_reconnect (${INNER}); re-read what a task does after its one dial."
  body="$(method "${nostr}/${INNER}" connection_failed)"
  [[ "${body}" == *'letstop:bool='*'||!self.opts.reconnect;'*'ifstop{state.attempt=None;self.set_status(&mutstate,RelayStatus::Idle);return;}'* ]] \
    || _fail "[1] with reconnect off, a failed dial no longer drops its attempt and goes Idle (${INNER} connection_failed)."
  body="$(method "${nostr}/${INNER}" schedule_reconnect)"
  [[ "${body}" == *'if!self.opts.reconnect{state.attempt=None;self.set_status(&mutstate,RelayStatus::Idle);return;}state.attempt=Some('* ]] \
    || _fail "[1] with reconnect off, an ended connection no longer drops its attempt and goes Idle (${INNER} schedule_reconnect)."

  # 2. What one dial may take, there and in the rig.
  body="$(method "${nostr}/${INNER}" dial_connection)"
  [[ "${body}" == *'RequestConnectionKind::Background=>self.opts.connect_timeout,'*'time::timeout(Some(timeout),'* ]] \
    || _fail "[2] a background dial no longer runs under opts.connect_timeout (${INNER} dial_connection)."
  pinned="$(sed -nE 's/^ +connect_timeout: Duration::from_secs\(([0-9]+)\),$/\1/p' "${nostr}/${OPTIONS}")"
  rig="$(sed -nE 's/^pub const POOL_DIAL_TIMEOUT_SECS: u64 = ([0-9]+);$/\1/p' "${root}/${BOUNDS}")"
  if [[ ! "${pinned}" =~ ^[0-9]+$ ]]; then
    _fail "[2] nostr-sdk's default connect_timeout is no longer one number of seconds (${OPTIONS})."
  elif [[ "${rig}" != "${pinned}" ]]; then
    _fail "[2] ${BOUNDS} prices a dial at '${rig}' s and nostr-sdk's default connect_timeout is ${pinned} s."
  fi
  if body="$(grep -rnE --include='*.rs' '(RelayOptions::new\(\)|add_relay\().*\.connect_timeout\(|^[[:space:]]*\.connect_timeout\(' \
      "${root}/haven-core/src/relay" "${root}/haven-core/src/nostr")"; then
    _fail "[2] Haven sets a relay's connect_timeout itself, so the default no longer prices its dials:"$'\n'"${body//"${root}/"/}"
  fi

  # 3. The private constants behind the rig's publish bounds.
  while IFS= read -r want; do
    grep -qE "^(pub(\([a-z]+\))? )?const ${want}" "${root}/${MANAGER}" \
      || _fail "[3] ${MANAGER} no longer declares \`const ${want//\\/}\`; ${BOUNDS} restates it."
  done <<'CONSTS'
LOCATION_ACK_WINDOW: Duration = Duration::from_secs\(5\);
CONNECTION_TIMEOUT: Duration = Duration::from_secs\(5\);
DEFAULT_TIMEOUT: Duration = Duration::from_secs\(10\);
MAX_PUBLISH_ATTEMPTS: u32 = 3;
PUBLISH_RETRY_BACKOFF: Duration = Duration::from_secs\(2\);
PROFILE_PUBLISH_ACK_TIMEOUT: Duration = Duration::from_secs\(6\);
CONSTS
  # One acknowledgement window per location send, whatever its size.
  body="$(tr -d '[:space:]' <"${root}/${MANAGER}")"
  [[ "${body}" == *'constLOCATION_SEND_MS:u64=(CONNECTION_TIMEOUT.as_secs()+LOCATION_ACK_WINDOW.as_secs())*1_000;'* ]] \
    || _fail "[3] LOCATION_SEND_MS is no longer one connect and one acknowledgement window (${MANAGER}); ${BOUNDS} location_publish_window assumes a single attempt."

  (( fail == 0 )) || return 1
  echo "OK: one dial of ${pinned} s per connection task at the pinned nostr-sdk, and the rig's bounds restate what is there."
}

run_check() {
  local nostr rev
  # shellcheck source=scripts/ci/mdk_pins.env
  . "${HERE}/mdk_pins.env"
  rev="${HAVEN_NOSTR_SOURCE##*#}"
  nostr="$(pinned_checkout nostr "${rev}")" || return 2
  check_dial "${nostr}" "${REPO_ROOT}"
}

self_test() {
  local tmp fails=0 checked=0
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN
  local inner='impl InnerRelay {
    async fn dial_connection(&self) {
        let timeout: Duration = match attempt.kind {
            RequestConnectionKind::Background => self.opts.connect_timeout,
        };
        time::timeout(Some(timeout), async {})
    }
    fn connection_failed(&self) {
        let stop: bool = !attempt.kind.is_background()
            || !self.opts.reconnect;
        if stop {
            state.attempt = None;
            self.set_status(&mut state, RelayStatus::Idle);
            return;
        }
    }
    fn schedule_reconnect(&self) {
        // Haven never retries here.
        if !self.opts.reconnect {
            state.attempt = None;
            self.set_status(&mut state, RelayStatus::Idle);
            return;
        }
        state.attempt = Some(next);
    }
    async fn connect_and_run(&self) {
        match connection {
            Ok((ws_tx, ws_rx)) => {
                self.post_connection(ws_tx).await;
                self.schedule_reconnect(attempt);
            }
            Err(error) => self.connection_failed(attempt, error),
        }
    }
}'
  local options='            connect_timeout: Duration::from_secs(15),'
  local bounds='pub const POOL_DIAL_TIMEOUT_SECS: u64 = 15;'
  local manager='const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
pub const CONNECTION_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_PUBLISH_ATTEMPTS: u32 = 3;
const PUBLISH_RETRY_BACKOFF: Duration = Duration::from_secs(2);
const PROFILE_PUBLISH_ACK_TIMEOUT: Duration = Duration::from_secs(6);
pub(super) const LOCATION_ACK_WINDOW: Duration = Duration::from_secs(5);
pub const LOCATION_SEND_MS: u64 =
    (CONNECTION_TIMEOUT.as_secs() + LOCATION_ACK_WINDOW.as_secs()) * 1_000;'
  local -A at=([inner]="nostr/${INNER}" [options]="nostr/${OPTIONS}" [bounds]="haven/${BOUNDS}" [manager]="haven/${MANAGER}")
  # _case <label> <rc[:marker]> [<part> <old> <new>] ; WITHOUT leaves a part out
  _case() {
    local label="$1" want="${2%%:*}" marker="" got=0 part text out t="${tmp}/${checked}"
    [[ "$2" == *:* ]] && marker="${2#*:}"
    mkdir -p "${t}/haven/haven-core/src/nostr"
    for part in inner options bounds manager; do
      [[ "${part}" == "${WITHOUT:-}" ]] && continue
      text="${!part}"
      if [[ "${3:-}" == "${part}" ]]; then
        [[ "${text}" == *"$4"* ]] || { echo "self-test: '${label}' replaces nothing" >&2; fails=1; }
        text="${text/"$4"/"$5"}"
      fi
      mkdir -p "$(dirname "${t}/${at[${part}]}")"
      printf '%s\n' "${text}" >"${t}/${at[${part}]}"
    done
    out="$(check_dial "${t}/nostr" "${t}/haven" 2>&1)" || got=$?
    checked=$((checked + 1))
    if [[ "${got}" == "${want}" && ( -z "${marker}" || "${out}" == *"${marker}"* ) ]]; then
      printf '  \033[1;32mPASS\033[0m %s\n' "${label}"
    else
      printf '  \033[1;31mFAIL\033[0m %s (want %s, got rc=%s)\n' "${label}" "$2" "${got}" >&2
      fails=1
    fi
  }
  echo "check_pinned_dial.sh --self-test"
  _case "the pinned shape passes" 0
  WITHOUT=inner _case "a nostr-sdk without its connection task cannot be judged" 2
  WITHOUT=bounds _case "a rig without its bounds cannot be judged" 2
  _case "a failed dial that retries with reconnect off FAILS" "1:[1]" inner '|| !self.opts.reconnect;' ';'
  _case "a failed dial that stops elsewhere than Idle FAILS" "1:[1]" inner \
    'if stop {
            state.attempt = None;' 'if stop {'
  _case "an ended connection that retries with reconnect off FAILS" "1:[1]" inner \
    'if !self.opts.reconnect {' 'if false {'
  _case "a connection's end that goes round the branch FAILS" "1:[1]" inner \
    'self.schedule_reconnect(attempt);' 'self.dial_again(attempt);'
  _case "a dial under another timeout FAILS" "1:[2]" inner \
    '=> self.opts.connect_timeout,' '=> DIAL,'
  _case "another default timeout FAILS" "1:[2]" options 'from_secs(15)' 'from_secs(60)'
  _case "a default that is no number of seconds FAILS" "1:[2]" options 'Duration::from_secs(15)' 'DIAL'
  _case "a rig that prices a dial otherwise FAILS" "1:[2]" bounds '= 15;' '= 60;'
  _case "a rig that no longer says FAILS" "1:[2]" bounds 'POOL_DIAL_TIMEOUT_SECS' 'DIAL_SECS'
  _case "a timeout of Haven's own FAILS" "1:[2]" manager 'const MAX' \
    'fn o() { RelayOptions::new().connect_timeout(D) }
const MAX'
  _case "a moved constant FAILS" "1:[3]" manager 'const PUBLISH_RETRY_BACKOFF: Duration = Duration::from_secs(2)' \
    'const PUBLISH_RETRY_BACKOFF: Duration = Duration::from_secs(3)'
  _case "a longer location window FAILS" "1:[3]" manager 'LOCATION_ACK_WINDOW: Duration = Duration::from_secs(5)' \
    'LOCATION_ACK_WINDOW: Duration = Duration::from_secs(9)'
  _case "a second location attempt FAILS" "1:[3]" manager '+ LOCATION_ACK_WINDOW.as_secs())' \
    '+ 2 * LOCATION_ACK_WINDOW.as_secs())'
  local got=0
  CARGO_HOME="${tmp}/cargo" run_check >/dev/null 2>&1 || got=$?
  checked=$((checked + 1))
  if (( got == 2 )); then
    printf '  \033[1;32mPASS\033[0m a missing checkout cannot be judged\n'
  else
    printf '  \033[1;31mFAIL\033[0m a missing checkout (want rc=2, got rc=%s)\n' "${got}" >&2
    fails=1
  fi

  if (( fails )); then echo "self-test: FAILED" >&2; return 1; fi
  if (( checked != SELF_TEST_FIXTURES )); then
    echo "self-test: ran ${checked} fixture(s), expected exactly ${SELF_TEST_FIXTURES}." >&2
    return 1
  fi
  echo "self-test: OK (${checked} fixtures)"
}

case "${1:-}" in
  --self-test) self_test ;;
  '') run_check ;;
  *) echo "usage: $(basename "$0") [--self-test]" >&2; exit 2 ;;
esac
