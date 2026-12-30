#!/usr/bin/env bash
# CI guard: the inner (MLS-tunnelled) location event kind is pinned to 25442,
# and no production Rust constructs an event at a kind another Marmot client
# already owns.
#
# ## Why this exists
#
# Haven's location update is an UNSIGNED Nostr rumor serialized into the MLS
# payload; it never reaches a relay as an event, but every member of the circle
# decrypts it — including members running a DIFFERENT Marmot client. The kind
# is therefore not a private detail: it is the dispatch token those clients
# render on. At kind 9, which MDK's chat path constructs, a location would
# arrive in any Marmot chat client sharing the circle as a chat bubble full of
# coordinates.
#
# 25442 is drawn from the ephemeral band (20000-29999) and was verified
# unallocated in `nostr-protocol/registry-of-kinds`, the NIPs README, MDK and
# Haven.
#
# ## Why a guard and not just the constant
#
# `check_privacy_invariants.sh` rule 13 declares every event-kind construction
# TOKEN in production Rust. The rumor's kind is an argument of MDK's
# `MarmotAppEvent::new`, which constructs no `Kind`, and rule 13 sees no
# constant's VALUE in any case: re-pointing `KIND_LOCATION_UPDATE` at 9 changes
# no token. The two guards compose — rule 13 owns "no new token", this one owns
# the rumor and its number — and neither is redundant with the other.
#
# ## The reserved set
#
# Kinds allocated by Marmot/MDK or by NIP-01 — which another client in the same
# circle renders, or which the protocol has already spoken for — plus one number
# held as margin beside them:
#
#   9              MDK's chat message
#   1210           the engine's own system rows (membership changes, renames),
#                  carried INSIDE 445 and projected onto every member's timeline
#   442            the post-quantum Welcome rumor
#   446-463        push notifications (446-449), the identity proof (450), the
#                  push owner proof (451), device pairing (452-456), and what an
#                  account's devices tell each other or a re-created group's
#                  members (457-463)
#   473, 475-478   more of the same: history, small state, chat links, the
#                  account's post-quantum seed
#   490            the third account identity proof
#   1009, 1200     Marmot registry allocations: message edit, agent text stream
#   1201, 1202     agent item and agent request, rendered by MDK's timeline
#   1018, 1068     poll response and poll
#   1111           NIP-22 comment, MDK's thread reply
#   1159           MDK's group recovery rumor
#   1984, 1985,    MDK's report, its review, and an admin's removal of a message
#   4891
#   1, 2, 5, 7     NIP-01/09/25 core kinds every Nostr client renders or acts on
#
# The margin is 1209, and it is NOT an allocation: it is in no Marmot
# registry and no MDK rev, and appears only in a prose comment in
# whitenoise-android. It is kept as margin beside 1210 — reserving a number
# nobody has claimed costs Haven nothing (25442 is nowhere near it) and hedges
# the possibility that the comment reflects real intent. Do not re-describe it
# as an allocation.
#
# Haven does publish kind 5 (malformed KeyPackage slot retirement, relay-list
# unpublish) — through `EventBuilder::delete`, which carries no number. What checks 4 and 5 ban is
# the BARE LITERAL, never the kind: the pinned nostr crate names these kinds
# (`Kind::EventDeletion`, `Kind::Metadata`, both already used in this tree), and
# a bare reserved number is either a mistake or a deliberate collision.
#
# ## What it enforces
#
#   1. `haven-core/src/nostr/event.rs` declares exactly one
#      `pub const KIND_LOCATION_UPDATE: u16 = <n>;`
#   2. `<n>` is 25442, AND `<n>` is not in the reserved set. The second is not
#      implied by the first for the only edit that matters: whoever re-pins the
#      constant and edits EXPECTED_KIND here in the same breath still gets a
#      loud, specific failure if the number they chose is reserved.
#   3. `MarmotAppEvent`, the one type an inner rumor is built as, is built once
#      in the shipped Rust of the three source trees, by `::new` in
#      `seal_location_driven` (haven-core/src/circle/manager.rs), at
#      `u64::from(KIND_LOCATION_UPDATE)` and with an empty tag vector, and is
#      never given another name (`as`, a `type`). A tag
#      would be a second discriminator every other member's client could render.
#      The receive gate, `inner_location_content`
#      (haven-core/src/nostr/mls/receive.rs), returns nothing for a payload
#      whose `kind` is not that constant BEFORE it reads any content, and is the
#      only shipped code that reads an inner rumor's content.
#   4. No production Rust constructs a reserved kind from a bare number, in any
#      of `Kind::Custom(<n>)`, `Kind::from(<n>)` or `<n>_u16.into()`.
#   5. No production Rust constructs a reserved kind through a CONSTANT —
#      `Kind::Custom(<CONST>)` or `Kind::from(<CONST>)` where `<CONST>` is a kind
#      constant declared in this tree at a reserved value, which is how
#      `KIND_LOCATION_DATA: u16 = 9` would come back under a new name, invisible
#      to check 4 because it is no longer a literal.
#   6. `LEGACY_KIND_LOCATION_UPDATE` appears nowhere in production Rust: the
#      receive gate accepts one kind.
#
# Checks 4-5 read ONE construction stream, so the ways a construction can hide
# from a line-scoped grep are closed in one place rather than three:
# `Kind::from` is the pinned nostr crate's `impl From<u16> for Kind` — the same
# constructor as `Kind::Custom`, not an exotic helper; a typed literal (`9u16`,
# `9_u16`) and a digit-separated one (`1_210`) are normalized to their decimal
# value; and a construction rustfmt has split across lines is folded back onto
# the line it starts on before anything greps it.
#
# Check 5 bans CONSTRUCTING a reserved kind, not naming one: a constant at a
# reserved value may be declared and compared against an inbound kind, never
# built.
#
# Production Rust means, for checks 1, 2 and 4-6, `haven-core/src` + `haven/rust_builder/src` with
# `#[cfg(test)]` module bodies brace-walked out, by the walk
# `check_privacy_invariants.sh` rule 13 takes, and `frb_generated` excluded. Test fixtures build decoy kinds
# on purpose and are not findings. Check 3 reads the stricter view of
# scripts/ci/lib/rust_view.sh, which leaves out `test-utils` items as well.
#
# Pure-grep gate (no Rust toolchain), belongs in the shared repo-guards job.
#
# Usage:
#   check_inner_location_kind.sh            # check the repo
#   check_inner_location_kind.sh --self-test
#
# Exit codes:
#   0  all checks pass
#   1  a violation (including "could not read" — a moved or renamed declaration
#      scans nothing, which is a guard failure, not a pass)
#   2  the guard itself is broken or misconfigured

set -Eeuo pipefail
# shellcheck source=scripts/ci/lib/rust_view.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib/rust_view.sh"

SCRIPT_NAME="check_inner_location_kind"
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

log() { printf '\033[1;34m[%s]\033[0m %s\n' "${SCRIPT_NAME}" "$*"; }
fail_msg() { printf '\033[1;31m[%s] FAIL:\033[0m %s\n' "${SCRIPT_NAME}" "$*" >&2; }
misconfig() { printf '\033[1;31m[%s] ERROR:\033[0m %s\n' "${SCRIPT_NAME}" "$*" >&2; exit 2; }

readonly EXPECTED_KIND=25442
readonly KIND_CONST="KIND_LOCATION_UPDATE"
readonly LEGACY_CONST="LEGACY_KIND_LOCATION_UPDATE"
readonly EVENT_RS="haven-core/src/nostr/event.rs"
readonly SEND_RS="haven-core/src/circle/manager.rs"
readonly RECEIVE_RS="haven-core/src/nostr/mls/receive.rs"
readonly PROD_DIRS=("haven-core/src" "haven/rust_builder/src")

# Singletons and inclusive ranges; see "The reserved set" above.
readonly RESERVED_KINDS=(1 2 5 7 9 442 446-463 473 475-478 490 1009 1018 1068 1111 1159
  1200-1202 1209 1210 1984 1985 4891)

# `10#` on every operand: Rust accepts a leading zero in an integer literal and
# bash would read `010` as octal, which is a wrong answer rather than an error.
is_reserved() { # is_reserved <n>
  local n="$1" spec lo hi
  for spec in "${RESERVED_KINDS[@]}"; do
    if [[ "${spec}" == *-* ]]; then
      lo="${spec%%-*}"; hi="${spec##*-}"
      (( 10#${n} >= 10#${lo} && 10#${n} <= 10#${hi} )) && return 0
    elif (( 10#${n} == 10#${spec} )); then
      return 0
    fi
  done
  return 1
}

# An extended-regex alternation over every reserved number, so one grep pass
# covers the whole set. Built from RESERVED_KINDS rather than written out, or
# the two would drift and the list above would stop being the source of truth.
reserved_alternation() {
  local spec lo hi n out=""
  for spec in "${RESERVED_KINDS[@]}"; do
    if [[ "${spec}" == *-* ]]; then
      lo="${spec%%-*}"; hi="${spec##*-}"
      for (( n = lo; n <= hi; n++ )); do out+="${n}|"; done
    else
      out+="${spec}|"
    fi
  done
  printf '%s\n' "${out%|}"
}

# ---------------------------------------------------------------------------
# Production Rust, one file at a time: `#[cfg(test)]` module bodies removed and
# comments and literals dropped, printed as `<line-no>:<text>`.
#
# The brace walk is `check_privacy_invariants.sh`'s kind extractor's; what is
# code on a line is lib/rust_view.sh's `rust_code`.
# ---------------------------------------------------------------------------
prod_view() { # prod_view <file>
  awk "${RUST_CODE}"'
    { L[NR] = $0 }
    END {
      depth = 0; intest = 0; pending = 0; testdepth = 0
      for (j = 1; j <= NR; j++) {
        t = L[j]
        if (!intest && t ~ /#\[[[:space:]]*cfg\(test\)/) pending = 1
        code = rust_code(t); tmp = code; o = gsub(/[{]/, "", tmp)
        tmp = code; c = gsub(/[}]/, "", tmp)
        if (!intest && pending && o > 0 && t ~ /(^|[^A-Za-z0-9_])mod([^A-Za-z0-9_]|$)/) {
          intest = 1; testdepth = depth; pending = 0
        }
        skipline = intest
        depth += o - c
        if (intest && depth <= testdepth) intest = 0
        if (skipline) continue
        if (code ~ /^[[:space:]]*$/) continue
        printf "%d:%s\n", j, code
      }
    }
  ' "$1"
}

prod_files() { # prod_files <root>
  local root="$1" d
  local -a dirs=()
  for d in "${PROD_DIRS[@]}"; do [[ -d "${root}/${d}" ]] && dirs+=("${root}/${d}"); done
  (( ${#dirs[@]} > 0 )) || return 0
  find "${dirs[@]}" -name '*.rs' 2>/dev/null | grep -v 'frb_generated' | sort
}

# A production view with every multi-line `Kind::Custom(` / `Kind::from(` folded
# onto the line it starts on. rustfmt splits a call the moment it exceeds the
# width, and `Kind::Custom(\n    9,\n)` is the same construction as
# `Kind::Custom(9)`: without this fold every extractor below is a line-scoped
# grep looking at half a token.
fold_constructions() { # fold_constructions < prod_view
  awk '
    function unbalanced(s,   t, o, c) {
      t = s; o = gsub(/\(/, "", t)
      t = s; c = gsub(/\)/, "", t)
      return o > c
    }
    { L[NR] = $0 }
    END {
      for (i = 1; i <= NR; i++) {
        t = L[i]
        p = match(t, /Kind::(Custom|from)\(/)
        if (p > 0) {
          j = i
          # Bounded: an argument list that has not closed after eight lines is
          # not a kind construction this guard can reason about anyway.
          while (unbalanced(substr(t, p)) && j < NR && j - i < 8) {
            j++
            s = L[j]; sub(/^[0-9]+:/, "", s)
            t = t " " s
          }
        }
        print t
      }
    }
  '
}

# `<line-no>\t<arg>\t<text>` for every kind CONSTRUCTION in a file's production
# view — both `Kind::Custom(<arg>)` and `Kind::from(<arg>)`, which the pinned
# nostr crate makes interchangeable (`impl From<u16> for Kind`).
#
# `<arg>` is normalized so one number has one spelling: surrounding whitespace
# and rustfmt's trailing comma removed, then a numeric literal reduced to its
# decimal digits (`9`, `9u16`, `9_u16`, `1_210`). Anything else — a name, an
# expression, or the empty string when the guard cannot read the argument at all
# — is passed through verbatim for check 5 to look up.
kind_construction_sites() { # kind_construction_sites <file>
  prod_view "$1" | fold_constructions | awk '
    {
      line = $0; sub(/:.*/, "", line)
      text = $0; sub(/^[0-9]+:/, "", text)
      rest = $0
      while (match(rest, /(^|[^A-Za-z0-9_])Kind::(Custom|from)\([^)]*\)/)) {
        arg = substr(rest, RSTART, RLENGTH)
        rest = substr(rest, RSTART + RLENGTH)
        sub(/^.*Kind::(Custom|from)\(/, "", arg)
        sub(/\)$/, "", arg)
        sub(/^[[:space:]]+/, "", arg); sub(/[[:space:]]+$/, "", arg)
        sub(/,$/, "", arg); sub(/[[:space:]]+$/, "", arg)
        if (arg ~ /^[0-9][0-9_]*(_?u16)?$/) { sub(/_?u16$/, "", arg); gsub(/_/, "", arg) }
        printf "%s\t%s\t%s\n", line, arg, text
      }
    }
  '
}

# The shipped source of one function on one line, literals kept, whitespace and
# a call's trailing comma dropped, so an assertion about its shape survives
# rustfmt. The view says which lines are the function's.
shipped_fn() { # shipped_fn <view> <root> <file> <fn>
  awk -F'\t' -v f="$3" -v fn="$4" '$1 == f && $3 == fn { print $2 }' <<<"$1" \
    | awk 'NR == FNR { keep[$1] = 1; next } FNR in keep { gsub(/[[:space:]]/, ""); printf "%s", $0 }' \
        - "$2/$3" \
    | sed 's/,)/)/g'
}

# `NAME=VALUE` for every kind-named `u16` constant declared in production, with
# `_` separators stripped from the value.
kind_constants() { # kind_constants <file>...
  local f
  for f in "$@"; do
    prod_view "${f}" \
      | sed -nE 's/.*(^|[^A-Za-z0-9_])const[[:space:]]+([A-Za-z0-9_]*KIND[A-Za-z0-9_]*)[[:space:]]*:[[:space:]]*u16[[:space:]]*=[[:space:]]*([0-9_]+)[[:space:]]*;.*/\2=\3/p'
  done | awk -F= '{ v = $2; gsub(/_/, "", v); print $1 "=" v }' | sort -u
}

# ---------------------------------------------------------------------------
# run_checks <root>
#
# Every path is resolved under <root> so the self-test can drive the same code
# over fixture trees. Checks accumulate rather than short-circuit: one red run
# should report every violation, the way the repo-guards job does.
# ---------------------------------------------------------------------------
# The repository's api.rs, walked, still reaches its live-sync bridge near the
# end of its production code: a brace inside a literal once cut the walk short
# at about line 11282, and everything after was silently out of this guard's
# reach. Checked on the real tree only; the fixtures test the walk itself.
view_reaches_late_api_line() {
  if [[ "$(prod_view "${REPO_ROOT}/haven/rust_builder/src/api.rs")" != *"fn live_event_to_ffi("* ]]; then
    fail_msg "[view] the production view of api.rs ends before its live-sync bridge \
(fn live_event_to_ffi): the brace walk was cut short, or the function was renamed."
    return 1
  fi
}

run_checks() {
  local root="$1" fail=0
  local event_rs="${root}/${EVENT_RS}"

  # --- Checks 1 & 2: the constant is declared once, and holds 25442 ---------
  if [[ ! -f "${event_rs}" ]]; then
    fail_msg "[1] ${EVENT_RS} not found — the inner location kind cannot be read, so this \
guard is scanning nothing."
    return 1
  fi
  local decls
  decls="$(prod_view "${event_rs}" \
    | grep -cE "(^|[^A-Za-z0-9_])const[[:space:]]+${KIND_CONST}[[:space:]]*:[[:space:]]*u16[[:space:]]*=" \
    || true)"
  if (( decls == 0 )); then
    fail_msg "[1] no \`const ${KIND_CONST}: u16 = …;\` in ${EVENT_RS}. The inner location \
kind must be declared there as a named u16 constant; a renamed or relocated declaration \
leaves this guard, and rule 13's token declaration in the privacy manifest, describing \
nothing."
    fail=1
  elif (( decls > 1 )); then
    fail_msg "[1] ${KIND_CONST} is declared ${decls} times in ${EVENT_RS}. Which one the \
send path picks up is a matter of scope resolution, not of anybody's decision."
    fail=1
  fi

  local raw value=""
  raw="$(prod_view "${event_rs}" \
    | sed -nE "s/.*(^|[^A-Za-z0-9_])const[[:space:]]+${KIND_CONST}[[:space:]]*:[[:space:]]*u16[[:space:]]*=[[:space:]]*([0-9_]+)[[:space:]]*;.*/\2/p" \
    | head -1)"
  value="${raw//_/}"
  if [[ -z "${value}" ]]; then
    if (( decls > 0 )); then
      fail_msg "[1] ${KIND_CONST} is declared in ${EVENT_RS} but its value could not be \
read as a decimal literal — the declaration changed shape, so its number is unpinned."
      fail=1
    fi
  else
    if [[ "${value}" != "${EXPECTED_KIND}" ]]; then
      fail_msg "[2] ${KIND_CONST} is ${value}, not ${EXPECTED_KIND}. The inner location \
kind is the dispatch token every OTHER Marmot client in the circle renders on, so it is a \
wire decision, not a local one: moving it needs the new number checked against the kind \
registry, this guard re-pinned, and the privacy manifest's event_kinds row re-derived."
      fail=1
    fi
    if is_reserved "${value}"; then
      fail_msg "[2] ${KIND_CONST} is ${value}, which is RESERVED (see this guard's header). \
A location rumor at an allocated kind is rendered as that kind by every other client in the \
circle: at kind 9, MDK's chat message, as a chat bubble full of coordinates."
      fail=1
    fi
  fi

  # --- Check 3: the one rumor, and the one gate -----------------------------
  local view sites body
  if ! view="$(rust_tree_view "${root}" "${PROD_DIRS[@]}" tooling/soak/src)"; then
    fail_msg "[3] the shipped Rust could not be read, so neither the rumor nor its gate was found."
    fail=1
  else
    sites="$(view_sites "${view}" '(^|[^A-Za-z0-9_])MarmotAppEvent(>?::|[[:space:]]*[{])')"
    if [[ "${sites}" != "${SEND_RS}:seal_location_driven" ]]; then
      fail_msg "[3] an inner rumor is built at [${sites//$'\n'/; }], expected exactly once, in \
\`seal_location_driven\` (${SEND_RS}): what another builds is pinned by nothing."
      fail=1
    fi
    sites="$(view_sites "${view}" '(^|[^A-Za-z0-9_])(MarmotAppEvent[[:space:]]+as|type .*=.*[^A-Za-z0-9_]MarmotAppEvent)([^A-Za-z0-9_]|$)' | cut -d: -f1)"
    if [[ -n "${sites}" ]]; then
      fail_msg "[3] \`MarmotAppEvent\` is given another name in [${sites//$'\n'/; }]: a rumor built \
under it is seen by nothing here."
      fail=1
    fi
    body="$(shipped_fn "${view}" "${root}" "${SEND_RS}" seal_location_driven)"
    if [[ "${body}" != *"MarmotAppEvent::new("*",u64::from(${KIND_CONST}),vec![],content)"* ]]; then
      fail_msg "[3] \`seal_location_driven\` does not build the rumor at \`u64::from(${KIND_CONST})\` \
with an empty tag vector. Checks 1-2 pin that constant alone, and a tag is one more thing another \
member's client can render."
      fail=1
    fi
    body="$(shipped_fn "${view}" "${root}" "${RECEIVE_RS}" inner_location_content)"
    if [[ "${body}" != *"ifinner.get(\"kind\").and_then(serde_json::Value::as_u64)!=Some(u64::from(${KIND_CONST})){returnString::new();}"*'.get("content")'* \
      || "${body%%'.get("kind")'*}" == *content\"* ]]; then
      fail_msg "[3] \`inner_location_content\` (${RECEIVE_RS}) does not return nothing for a \
payload whose kind is not ${KIND_CONST} before it reads the content: another client's message \
would be read as a location."
      fail=1
    fi
    sites="$(awk -F'\t' '$4 ~ /[.]get[(][)]|[A-Za-z0-9_)\]?]\[\]/ { print $1 "\t" $2 "\t" $3 }' <<<"${view}" \
      | while IFS=$'\t' read -r f line fn; do
          sed -n "${line}p" "${root}/${f}" | grep -E '(\.get\(|\[)"content"[])]' >/dev/null && printf '%s:%s\n' "${f}" "${fn}"
        done || true)"
    if [[ "${sites}" != "${RECEIVE_RS}:inner_location_content" ]]; then
      fail_msg "[3] a payload's \`content\` is read at [${sites//$'\n'/; }], expected only behind \
the kind gate of \`inner_location_content\`."
      fail=1
    fi
  fi

  # --- Checks 4-6: the whole production tree -------------------------------
  local -a files=()
  local f
  while IFS= read -r f; do [[ -n "${f}" ]] && files+=("${f}"); done < <(prod_files "${root}")
  if (( ${#files[@]} == 0 )); then
    fail_msg "[4] no production Rust found under $(printf '%s ' "${PROD_DIRS[@]}")— with \
nothing to scan, checks 4-6 would pass vacuously."
    return 1
  fi

  # A reserved kind reached through a CONSTANT is invisible to check 4, and is
  # how a location constant at kind 9 comes back under a new name. Declaring one
  # stays legal — a receive-side comparison — but BUILDING one does not.
  local reserved_consts="" pair name value
  while IFS= read -r pair; do
    [[ -n "${pair}" ]] || continue
    name="${pair%%=*}"; value="${pair##*=}"
    is_reserved "${value}" && reserved_consts+="${name}"$'\n'
  done < <(kind_constants "${files[@]}")

  # One pass over the construction stream feeds both checks, so a construction
  # shape either guard can read is a shape BOTH read.
  local hits="" const_hits="" line arg text
  for f in "${files[@]}"; do
    while IFS=$'\t' read -r line arg text; do
      [[ -n "${arg}" ]] || continue
      if [[ "${arg}" =~ ^[0-9]+$ ]]; then
        is_reserved "${arg}" && hits+="    * ${f#"${root}/"}:${line}  ${text}"$'\n'
      elif [[ -n "${reserved_consts}" ]] && grep -qxF "${arg}" <<< "${reserved_consts}"; then
        const_hits+="    * ${f#"${root}/"}:${line}  ${text}"$'\n'
      fi
    done < <(kind_construction_sites "${f}")
  done

  # `<n>_u16.into()` names no `Kind` at all, so it has no construction site to
  # normalize; it stays a literal-only grep.
  local alt
  alt="$(reserved_alternation)"
  for f in "${files[@]}"; do
    while IFS= read -r line; do
      [[ -n "${line}" ]] && hits+="    * ${f#"${root}/"}:${line%%:*}  ${line#*:}"$'\n'
    done < <(prod_view "${f}" | grep -E "(^|[^A-Za-z0-9_.])(${alt})(u16|_u16)?\.into\(\)" || true)
  done

  if [[ -n "${hits}" ]]; then
    fail_msg "[4] production Rust constructs an event at a RESERVED kind, spelled as a bare \
number. Every allocated kind in that set is rendered or acted on by other clients; \
name the kind (the nostr crate's own variant, or a Haven constant) and pick a number nobody \
owns:"
    printf '%s' "${hits}" >&2
    fail=1
  fi

  if [[ -n "${const_hits}" ]]; then
    fail_msg "[5] production Rust builds an event at a RESERVED kind, reached through a \
constant ($(tr '\n' ' ' <<< "${reserved_consts}")). Naming a \
reserved number does not unreserve it, and a constant hides it from check 4:"
    printf '%s' "${const_hits}" >&2
    fail=1
  fi

  # --- Check 6: the receive gate has no legacy arm ---------------------------
  local legacy_hits=""
  for f in "${files[@]}"; do
    while IFS= read -r line; do
      [[ -n "${line}" ]] && legacy_hits+="    * ${f#"${root}/"}:${line%%:*}  ${line#*:}"$'\n'
    done < <(prod_view "${f}" | grep -E "(^|[^A-Za-z0-9_])${LEGACY_CONST}([^A-Za-z0-9_]|$)" || true)
  done
  if [[ -n "${legacy_hits}" ]]; then
    fail_msg "[6] ${LEGACY_CONST} is in production Rust: a second accepted kind only widens \
what the receive gate reads as a location:"
    printf '%s' "${legacy_hits}" >&2
    fail=1
  fi

  (( fail == 0 ))
}

# ---------------------------------------------------------------------------
# Self-test — hermetic fixture trees, no repo state, no toolchain.
#
# One fixture per violation class this guard claims to catch, plus the
# fail-closed "declaration moved" paths, plus the false-positive directions
# (a decoy kind inside `#[cfg(test)]`, and the unreserved literals 443/445/30443
# that production legitimately carries today).
# ---------------------------------------------------------------------------
self_test() {
  local tmp fails=0 checked=0
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN

  local good_event='pub const KIND_GROUP_MESSAGE: u16 = 445;
pub const KIND_LOCATION_UPDATE: u16 = 25442;'
  local good_send='impl CircleManager {
    pub async fn seal_location_driven(&self, location: &LocationMessage) -> Result<SealOutcome> {
        let content = location.to_string()?;
        let payload = MarmotAppEvent::new(
            self.host.identity_pubkey().to_hex(),
            now_secs(),
            u64::from(KIND_LOCATION_UPDATE),
            vec![],
            content,
        )
        .encode()?;
        self.seal(payload).await
    }
}'
  local good_gate='pub fn inner_location_content(payload: &[u8]) -> String {
    let Ok(inner) = serde_json::from_slice::<serde_json::Value>(payload) else {
        return String::new();
    };
    if inner.get("kind").and_then(serde_json::Value::as_u64)
        != Some(u64::from(KIND_LOCATION_UPDATE))
    {
        return String::new();
    }
    inner
        .get("content")
        .and_then(|c| c.as_str().map(String::from))
        .unwrap_or_default()
}'

  # The expected CHECK MARKER is asserted alongside the exit code, not just the
  # code: a fixture that goes red for an unrelated reason reports coverage of a
  # violation class the guard may no longer catch at all. Markers are this
  # guard's documented contract (see "What it enforces"), not incidental prose.
  _case() { # _case <label> <expect-rc> <marker|""> <event.rs> <circle/manager.rs> [extra-rel] [extra-body]
    local label="$1" want="$2" marker="$3" event="$4" send="$5" extra_rel="${6:-}" extra="${7:-}"
    local got=0 out
    checked=$(( checked + 1 ))
    local root="${tmp}/case"
    rm -rf "${root}"
    mkdir -p "${root}/haven-core/src/nostr/mls" "${root}/haven-core/src/circle" \
      "${root}/haven/rust_builder/src"
    printf '%s\n' "${event}" > "${root}/${EVENT_RS}"
    printf '%s\n' "${send}" > "${root}/${SEND_RS}"
    printf '%s\n' "${good_gate}" > "${root}/${RECEIVE_RS}"
    [[ -n "${extra_rel}" ]] && printf '%s\n' "${extra}" > "${root}/${extra_rel}"
    out="$( ( run_checks "${root}" ) 2>&1 )" || got=$?
    if [[ "${got}" -ne "${want}" ]]; then
      printf '  \033[1;31mFAIL\033[0m %s (want rc=%d, got rc=%d)\n' "${label}" "${want}" "${got}" >&2
      fails=1
    elif [[ -n "${marker}" ]] && ! grep -qF "${marker}" <<< "${out}"; then
      printf '  \033[1;31mFAIL\033[0m %s (rc=%d, but no %s failure — it went red for the wrong reason)\n' \
        "${label}" "${got}" "${marker}" >&2
      fails=1
    else
      printf '  \033[1;32mPASS\033[0m %s (rc=%d)\n' "${label}" "${got}"
    fi
  }

  log "self-test: inner location kind"

  # The shape this guard is written to accept.
  _case "the pinned kind with a constant-named send site passes" 0 "" \
    "${good_event}" "${good_send}"

  # THE CRITICAL FIXTURE — the constant re-pointed at the chat kind. Every
  #     construction and every call site is unchanged.
  _case "the constant re-pointed at kind 9 FAILS" 1 "[2]" \
    'pub const KIND_LOCATION_UPDATE: u16 = 9;' "${good_send}"

  # ...and at any other allocated kind, here MDK's in-445 system rows.
  _case "the constant re-pointed at kind 1210 FAILS" 1 "[2]" \
    'pub const KIND_LOCATION_UPDATE: u16 = 1210;' "${good_send}"

  # ...and inside the Marmot band around the identity proof.
  _case "the constant re-pointed into the 446-463 band FAILS" 1 "[2]" \
    'pub const KIND_LOCATION_UPDATE: u16 = 449;' "${good_send}"

  # An unallocated number that is simply not the pinned one: the wire
  #     decision was taken unilaterally, which is its own finding.
  _case "the constant moved to an unallocated but unpinned kind FAILS" 1 "[2]" \
    'pub const KIND_LOCATION_UPDATE: u16 = 25443;' "${good_send}"

  # The underscore-separated literal Rust permits must read as 25442, not
  #     fail as unparseable.
  _case "an underscore-separated 25_442 passes" 0 "" \
    'pub const KIND_LOCATION_UPDATE: u16 = 25_442;' "${good_send}"

  # Fail-closed: the declaration renamed away, or duplicated.
  _case "a renamed constant FAILS" 1 "[1]" \
    'pub const KIND_LOCATION_DATA_V2: u16 = 25442;' "${good_send}"
  _case "a duplicated constant FAILS" 1 "[1]" \
    'pub const KIND_LOCATION_UPDATE: u16 = 25442;
pub const KIND_LOCATION_UPDATE: u16 = 25442;' "${good_send}"

  # The rumor itself: a number, a computed kind, another constant, a tag.
  local swap
  for swap in 'u64::from(KIND_LOCATION_UPDATE)|9|a bare literal' \
    'u64::from(KIND_LOCATION_UPDATE)|kind|a computed kind' \
    'KIND_LOCATION_UPDATE|KIND_SOMETHING_ELSE|a different named constant' \
    'vec![]|vec![vec!["t".into(), "location".into()]]|a tag'; do
    IFS='|' read -r from to label <<<"${swap}"
    _case "${label} at the rumor build FAILS" 1 "[3]" "${good_event}" "${good_send/"${from}"/"${to}"}"
  done
  _case "the rumor build leaving seal_location_driven FAILS" 1 "[3]" "${good_event}" \
    "${good_send/seal_location_driven/seal_later}"
  _case "a second rumor built elsewhere FAILS" 1 "[3]" "${good_event}" "${good_send}" \
    'haven/rust_builder/src/api.rs' \
    'pub fn ping() { MarmotAppEvent::new(pk, now, u64::from(KIND_LOCATION_UPDATE), vec![], content); }'
  _case "a rumor written out field by field FAILS" 1 "[3]" "${good_event}" "${good_send}" \
    'haven/rust_builder/src/api.rs' \
    'pub fn ping() { let e = MarmotAppEvent { kind: 9, tags, content }; }'

  # The gate: gone, on another field, on another kind, or after the content.
  local gate='if inner.get("kind").and_then(serde_json::Value::as_u64)'
  _case "a gate that reads another field FAILS" 1 "[3]" "${good_event}" "${good_send}" \
    "${RECEIVE_RS}" "${good_gate/'.get("kind")'/'.get("created_at")'}"
  _case "a gate open to another kind FAILS" 1 "[3]" "${good_event}" "${good_send}" \
    "${RECEIVE_RS}" "${good_gate/"${gate}"/"if false && inner.get(\"kind\").and_then(serde_json::Value::as_u64)"}"
  _case "content read before the gate FAILS" 1 "[3]" "${good_event}" "${good_send}" \
    "${RECEIVE_RS}" "${good_gate/"${gate}"/"let early = inner.get(\"content\");
    ${gate}"}"
  _case "a payload read past the gate FAILS" 1 "[3]" "${good_event}" "${good_send}" \
    'haven/rust_builder/src/api.rs' \
    'pub fn peek(v: &Value) -> Option<&Value> { v.get("content") }'
  _case "a payload indexed past the gate FAILS" 1 "[3]" "${good_event}" "${good_send}" \
    'haven/rust_builder/src/api.rs' 'pub fn peek(v: &Value) -> &Value { &v["content"] }'
  local other
  for other in 'use cgka_traits::app_event::MarmotAppEvent as Rumor;' \
    'use cgka_traits::app_event::{MarmotAppEvent as Rumor, MARMOT_APP_EVENT_KIND_CHAT};' \
    'pub use cgka_traits::app_event::MarmotAppEvent as Rumor;' \
    'type Rumor = cgka_traits::app_event::MarmotAppEvent;'; do
    _case "${other} FAILS" 1 "another name" "${good_event}" "${good_send}" \
      'haven/rust_builder/src/api.rs' "${other}
pub fn ping() { Rumor::new(pk, now, 9, vec![], content); }"
  done
  _case "a second rumor under a glob import FAILS" 1 "[3]" "${good_event}" "${good_send}" \
    'haven/rust_builder/src/api.rs' 'use cgka_traits::app_event::*;
pub fn ping() { MarmotAppEvent::new(pk, now, 9, vec![], content); }'
  local shape text
  for shape in "${SHIPPED_SHAPES[@]}"; do
    text="${shape#*|}"
    _case "a second rumor ${shape%%|*} FAILS" 1 "[3]" "${good_event}" "${good_send}" \
      'haven/rust_builder/src/api.rs' "${text//@/"MarmotAppEvent::new(k, 0, 9, vec![], c)"}"
  done
  for shape in "${NO_CODE_SHAPES[@]}"; do
    text="${shape#*|}"
    _case "a second rumor ${shape%%|*} passes" 0 "" "${good_event}" "${good_send}" \
      'haven/rust_builder/src/api.rs' "${text//@/"MarmotAppEvent::new(k, 0, 9, vec![], c)"}"
  done
  _case "Rust that cannot be read FAILS" 1 "[3]" "${good_event}" "${good_send}" \
    'haven/rust_builder/src/api.rs' 'const A: &str = "{;'

  # Check 4 over the WHOLE production tree, not just the send path:
  #           a reserved literal in either construction shape, in a file this
  #           guard names nowhere.
  _case "a reserved literal elsewhere in production FAILS" 1 "[4]" \
    "${good_event}" "${good_send}" \
    'haven/rust_builder/src/api.rs' \
    'pub fn probe() -> Filter { Filter::new().kind(Kind::Custom(1200)) }'
  for shape in "${SHIPPED_SHAPES[@]}"; do
    text="${shape#*|}"
    _case "a reserved literal ${shape%%|*} FAILS" 1 "[4]" "${good_event}" "${good_send}" \
      'haven/rust_builder/src/api.rs' "${text//@/"Kind::Custom(9)"}"
  done
  for shape in "${NO_CODE_SHAPES[@]}"; do
    text="${shape#*|}"
    _case "a reserved literal ${shape%%|*} passes" 0 "" "${good_event}" "${good_send}" \
      'haven/rust_builder/src/api.rs' "${text//@/"Kind::Custom(9)"}"
  done
  _case "a reserved kind via .into() elsewhere in production FAILS" 1 "[4]" \
    "${good_event}" "${good_send}" \
    'haven/rust_builder/src/api.rs' \
    'pub fn probe() -> Kind { 1009_u16.into() }'

  # Check 5: a kind-9 constant under a new name, and BUILT. No literal is
  #      left, so only check 5 can see it.
  _case "building a reserved kind through a constant FAILS" 1 "[5]" \
    "${good_event}
pub const KIND_LEGACY_LOCATION: u16 = 9;" \
    "${good_send}
pub fn legacy() -> Kind { Kind::Custom(KIND_LEGACY_LOCATION) }"

  # The ways a construction hides from a LINE-SCOPED, EXACTLY-SPELLED
  #           grep.

  # The typed literal Rust permits everywhere a `u16` is expected.
  _case "a typed reserved literal (9u16) elsewhere in production FAILS" 1 "[4]" \
    "${good_event}" "${good_send}" \
    'haven/rust_builder/src/api.rs' \
    'pub fn probe() -> Filter { Filter::new().kind(Kind::Custom(9u16)) }'

  # `Kind::from` is `impl From<u16> for Kind` — the pinned nostr crate's
  #      primary constructor, and `Kind::Custom`'s equal in every way that
  #      matters here.
  _case "a reserved kind via Kind::from elsewhere in production FAILS" 1 "[4]" \
    "${good_event}" "${good_send}" \
    'haven/rust_builder/src/api.rs' \
    'pub fn probe() -> Kind { Kind::from(9) }'

  # The same constructor over a constant.
  _case "a reserved constant built via Kind::from FAILS" 1 "[5]" \
    "${good_event}
pub const KIND_LEGACY_LOCATION: u16 = 9;" \
    "${good_send}
fn legacy() -> Kind { Kind::from(KIND_LEGACY_LOCATION) }"

  # rustfmt splits the call the moment it exceeds the width.
  _case "a reserved literal split across lines FAILS" 1 "[4]" \
    "${good_event}" "${good_send}
fn legacy(content: String) -> EventBuilder {
    nostr::EventBuilder::new(
        Kind::Custom(
            9,
        ),
        content,
    )
}"

  # Check 6: the gate accepts one kind.
  _case "a legacy accepted kind in production FAILS" 1 "[6]" \
    "${good_event}
pub const LEGACY_KIND_LOCATION_UPDATE: u16 = 9;" "${good_send}"

  # FALSE-POSITIVE DIRECTION: a reserved kind may be DECLARED and compared
  #      against an inbound kind. Only building it is a finding.
  _case "a reserved kind constant that is only compared, never built, passes" 0 "" \
    "${good_event}
pub const KIND_CHAT: u16 = 9;" \
    "${good_send}
fn is_chat(kind: u64) -> bool { kind == u64::from(KIND_CHAT) }"

  # FALSE-POSITIVE DIRECTION: the kinds production legitimately builds by
  #      literal today (443, 445, 30443) are not reserved and must stay silent.
  _case "unreserved production literals pass" 0 "" \
    "${good_event}" "${good_send}" \
    'haven/rust_builder/src/api.rs' \
    'pub const KEY_PACKAGE_KIND: u16 = 30443;
pub fn legacy() -> Kind { Kind::Custom(443) }
pub fn group() -> Kind { Kind::Custom(445) }'

  # FALSE-POSITIVE DIRECTION: test fixtures build decoy kinds on purpose
  #      (giftwrap.rs builds Kind::Custom(1) to prove a non-wrap is rejected),
  #      and a `#[cfg(test)]` module is not something this app ships.
  _case "a decoy kind inside a #[cfg(test)] module passes" 0 "" \
    "${good_event}" "${good_send}" \
    'haven-core/src/nostr/giftwrap.rs' \
    '#[cfg(test)]
mod tests {
    #[test]
    fn rejects_a_non_wrap() {
        let not_a_wrap = EventBuilder::new(Kind::Custom(1), "hello");
        assert!(unwrap(not_a_wrap).is_err());
    }
}'

  # FALSE-POSITIVE DIRECTION: prose naming a reserved kind is not a finding.
  _case "a comment naming a reserved kind passes" 0 "" \
    "${good_event}" "${good_send}" \
    'haven-core/src/nostr/mod.rs' \
    '// Kind::Custom(9) is a chat message; see event.rs.
pub use event::KIND_LOCATION_UPDATE;'

  # Fail-closed: a tree with no production Rust at all.
  local empty="${tmp}/empty"
  mkdir -p "${empty}"
  checked=$(( checked + 1 ))
  local got=0
  ( run_checks "${empty}" ) >/dev/null 2>&1 || got=$?
  if (( got == 1 )); then
    printf '  \033[1;32mPASS\033[0m %s (rc=%d)\n' "a tree with no production Rust FAILS" "${got}"
  else
    printf '  \033[1;31mFAIL\033[0m %s (want rc=1, got rc=%d)\n' \
      "a tree with no production Rust FAILS" "${got}" >&2
    fails=1
  fi

  # The reserved-set expansion is data this guard derives twice — once as
  #      a membership test, once as a regex. They must agree, or check 2 and
  #      checks 4/5 would enforce different sets.
  checked=$(( checked + 1 ))
  local alt drift=0 n
  alt="$(reserved_alternation)"
  for n in 1 2 5 7 9 442 446 449 453 463 473 475 478 490 1009 1111 1159 1200 1202 1209 1210 4891; do
    is_reserved "${n}" || drift=1
    grep -qxE "(${alt})" <<< "${n}" || drift=1
  done
  for n in 0 3 4 6 8 10 443 445 464 474 479 1008 1199 1203 1208 1211 25442 30443; do
    is_reserved "${n}" && drift=1
    grep -qxE "(${alt})" <<< "${n}" && drift=1
  done
  if (( drift == 0 )); then
    printf '  \033[1;32mPASS\033[0m %s\n' "the membership test and the regex describe the same set"
  else
    printf '  \033[1;31mFAIL\033[0m %s\n' \
      "the membership test and the regex describe DIFFERENT sets" >&2
    fails=1
  fi

  if (( fails )); then
    fail_msg "self-test failed — this guard cannot be trusted until it is fixed"
    exit 2
  fi
  log "OK: self-test passed (${checked} fixtures)."
}

# ---------------------------------------------------------------------------
main() {
  if [[ "${1:-}" == "--self-test" ]]; then
    self_test
    exit 0
  fi
  (( $# == 0 )) || misconfig "usage: ${SCRIPT_NAME}.sh [--self-test]"

  view_reaches_late_api_line || exit 1
  if run_checks "${REPO_ROOT}"; then
    log "OK: the inner location kind is pinned at ${EXPECTED_KIND}, named at the send site, \
and no production Rust builds a reserved kind."
    exit 0
  fi
  fail_msg "the inner location kind is not what this repository claims (see above)."
  exit 1
}

main "$@"
