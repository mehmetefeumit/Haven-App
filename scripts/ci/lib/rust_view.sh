# The shipped Rust of the source trees, as lines a guard can match a symbol in.
# Sourced, never run.
#
#   rust_tree_view <root> <dir>...   prints
#       <file><TAB><line><TAB><enclosing fn><TAB><code>
#     for every shipped line of the `.rs` files under each <root>/<dir>:
#     literals and comments dropped; every item under `#[cfg(test)]` or
#     `#[cfg(any(test, feature = "test-utils"))]` walked out, and so is the
#     whole file of a `mod x;` so gated; `frb_generated*.rs` excluded.
#     Returns 2, naming the file, when a file's braces do not balance: the
#     walk lost its place there, and what follows could be read as either.
#     So too when a file ends inside a literal or a block comment.
#
#   view_sites <view> <regex>        prints `<file>:<fn>`, one line per match;
#     a function's own name in its signature is not one.
#
#   RUST_CODE                        awk: `rust_code(line)`, called on every
#     line of one file in order, is the line without its comments and the
#     contents of its literals, those that began on an earlier line included.
#     `closer` or `blocks` still set after the last line: the file was misread.
#     Nothing else is dropped, whatever the line starts with.
#
#   SHIPPED_SHAPES, NO_CODE_SHAPES   `<label>|<Rust>` with `@` where a call
#     goes, for the self-tests of the guards that read this view: the call is
#     code in every one of the first, in none of the second.
RUST_CODE="$(cat <<'AWK'
function rust_code(t,    out, n, i, c, two) {
  out = ""; n = length(t)
  for (i = 1; i <= n; i++) {
    c = substr(t, i, 1); two = substr(t, i, 2)
    if (blocks) {
      if (two == "*/") { blocks--; i++; if (!blocks) out = out " " }
      else if (two == "/*") { blocks++; i++ }
    } else if (closer != "") {
      if (!raw && c == "\\") i++
      else if (substr(t, i, length(closer)) == closer) { i += length(closer) - 1; closer = "" }
    } else if (two == "//") {
      break
    } else if (two == "/*") {
      blocks = 1; i++
    } else if (c == "\"") {
      closer = "\""
      raw = match(out, /(^|[^A-Za-z0-9_])[bc]?r#*$/)
      if (raw && match(out, /#+$/)) closer = "\"" substr(out, RSTART)
    } else if (c == "'" && match(substr(t, i), /^'([^\\']|\\(x..|u[{][^}]*[}]|.))'/)) {
      i += RLENGTH - 1
    } else {
      out = out c
    }
  }
  return out
}
AWK
)"
readonly RUST_CODE
# shellcheck disable=SC2034
readonly SHIPPED_SHAPES=(
  'assigned through a reference|fn undo(out: &mut R) {
    *out = @;
}'
  'added through a reference|fn undo(out: &mut R) {
    *out += @;
}'
  'assigned through two references|fn undo(out: &mut &mut R) {
    **out = @;
}'
  'assigned into a guard|fn undo(&self) {
    *self.f.lock() = @;
}'
  'multiplied|fn undo() -> u64 {
    2
        * @
}'
  'behind a comment on its line|fn undo() {
    /* why */ @;
}'
  'behind the end of a comment|fn undo() {
    /* why
     */ @;
}'
  'between the end of a long string and another|fn undo() {
    log("one
        two", @, "three");
}'
  'behind a brace in a long string|const A: &str = "{
";
fn undo() {
    @;
}'
  'behind a test-only last parameter|fn undo(
    a: A,
    #[cfg(test)]
    b: B
) {
    @;
}'
  'behind a test-only item with an attribute on its line|#[cfg(test)]
#[inline] fn t() {}
fn undo() {
    @;
}'
)
# shellcheck disable=SC2034
readonly NO_CODE_SHAPES=(
  'in a block comment of every style|/* @
 * @
 *
   @
 @ */
/** @
*/
fn undo() {}'
  'in a comment inside a comment|/* /* why */
 * @
 */
fn undo() {}'
  'in a string over several lines|const A: &str = "one
    @
    * @";
const B: &str = r#"one "
    @"#;'
)

# _rust_view_file <path> <file, as printed>
_rust_view_file() {
  awk -v rel="$2" "${RUST_CODE}"'
    { L[NR] = $0 }
    END {
      depth = 0; pending = 0; skipping = 0; itemdepth = 0; opened = 0; fn_name = ""
      for (j = 1; j <= NR; j++) {
        t = L[j]
        code = rust_code(t); tmp = code; o = gsub(/[{]/, "", tmp)
        tmp = code; c = gsub(/[}]/, "", tmp)
        attr = code ~ /^[[:space:]]*#/ && (t ~ /^[[:space:]]*#\[cfg\(test\)\]/ \
          || t ~ /^[[:space:]]*#\[cfg\(any\(test, feature = "test-utils"\)\)\]/)
        if (!skipping && attr) pending = 1
        if (pending && !skipping) {
          # What stands behind an attribute on its own line is the gated item.
          rest = code
          while (sub(/^[[:space:]]*#\[[^\]]*\]/, "", rest)) { }
          if (rest ~ /^[[:space:]]*$/) { depth += o - c; continue }
          skipping = 1; itemdepth = depth; opened = 0; pending = 0; parens = 0
        }
        if (skipping) {
          depth += o - c
          tmp = code; parens += gsub(/[(]/, "", tmp); tmp = code; parens -= gsub(/[)]/, "", tmp)
          if (o) opened = 1
          # An item with no body (a field, a `use`, a statement) ends at its
          # own `;` or `,`, not at one inside a signature still open; the
          # last one of a block or of a parameter list, at what closes that.
          if (depth < itemdepth || parens < 0 || (opened && depth <= itemdepth) \
              || (!opened && parens <= 0 && code ~ /[;,][[:space:]]*$/)) skipping = 0
          continue
        }
        depth += o - c
        if (code ~ /^[[:space:]]*$/) continue
        if (match(code, /(^|[^A-Za-z0-9_])fn [a-z_0-9]+/)) {
          f = substr(code, RSTART, RLENGTH); sub(/^.*fn /, "", f); fn_name = f
        }
        printf "%s\t%d\t%s\t%s\n", rel, j, fn_name, code
      }
      if (depth != 0 || skipping || closer != "" || blocks) exit 2
    }
  ' "$1"
}

# The files (`x.rs`) and directories (`x/`), relative to <root>, that a gated
# `mod x;` makes test-only. `#[path = "…"]` is relative to the file's directory.
_rust_test_only_files() { # <root> <file>...
  local root="$1" f dir kids kind name
  shift
  for f in "$@"; do
    dir="$(dirname "${f}")"
    case "$(basename "${f}")" in
      mod.rs|lib.rs|main.rs) kids="${dir}" ;;
      *) kids="${f%.rs}" ;;
    esac
    while read -r kind name; do
      if [[ "${kind}" == path ]]; then printf '%s\n' "${dir}/${name}"
      else printf '%s\n' "${kids}/${name}.rs" "${kids}/${name}/"; fi
    done < <(awk '
      /^[[:space:]]*#\[cfg\((test|any\(test, feature = "test-utils"\))\)\]/ {
        gated = 1; path = ""; sub(/^[[:space:]]*#\[cfg\([^]]*\]/, "")
      }
      gated && /^[[:space:]]*#\[path = "/ { split($0, q, "\""); path = q[2]; next }
      gated && /^[[:space:]]*(#\[|\/\/|$)/ { next }
      gated && /(^|[[:space:]])mod [a-z_0-9]+;/ {
        name = $0; sub(/;.*$/, "", name); sub(/^.*mod /, "", name)
        print (path == "" ? "mod " name : "path " path)
      }
      { gated = 0 }
    ' "${root}/${f}")
  done
}

rust_tree_view() { # <root> <dir>...
  local root="$1" dir f g bad=0
  shift
  local -a files=() test_only=()
  for dir in "$@"; do
    [[ -d "${root}/${dir}" ]] || continue
    while IFS= read -r f; do files+=("${f}"); done \
      < <(cd "${root}" && find "${dir}" -name '*.rs' ! -name 'frb_generated*.rs' | sort)
  done
  if (( ${#files[@]} == 0 )); then
    echo "rust_view: no Rust file under: $*" >&2
    return 2
  fi
  while IFS= read -r g; do test_only+=("${g}"); done \
    < <(_rust_test_only_files "${root}" "${files[@]}")
  for f in "${files[@]}"; do
    for g in ${test_only[@]+"${test_only[@]}"}; do
      [[ "${f}" == "${g}" || ( "${g}" == */ && "${f}" == "${g}"* ) ]] && continue 2
    done
    if ! _rust_view_file "${root}/${f}" "${f}"; then
      echo "rust_view: the braces of ${f} do not balance as read, or it ends inside a literal or a comment, so what ships in it cannot be told" >&2
      bad=2
    fi
  done
  return "${bad}"
}

view_sites() { # <view> <regex>
  RE="$2" awk -F'\t' '
    { code = $4; gsub(/fn [a-z_0-9]+/, "fn ", code)
      for (n = gsub(ENVIRON["RE"], "&", code); n > 0; n--) print $1 ":" $3 }
  ' <<<"$1"
}
