# The shipped Rust of the source trees, as lines a guard can match a symbol in.
# Sourced, never run; needs LITERAL_FREE (lib/literal_free.awk) read first.
#
#   rust_tree_view <root> <dir>...   prints
#       <file><TAB><line><TAB><enclosing fn><TAB><code>
#     for every shipped line of the `.rs` files under each <root>/<dir>:
#     literals and comments dropped; every item under `#[cfg(test)]` or
#     `#[cfg(any(test, feature = "test-utils"))]` walked out, and so is the
#     whole file of a `mod x;` so gated; `frb_generated*.rs` excluded.
#     Returns 2, naming the file, when a file's braces do not balance: the
#     walk lost its place there, and what follows could be read as either.
#
#   view_sites <view> <regex>        prints `<file>:<fn>`, one line per match;
#     a function's own name in its signature is not one.

# _rust_view_file <path> <file, as printed>
_rust_view_file() {
  awk -v rel="$2" "${LITERAL_FREE}"'
    { L[NR] = $0 }
    END {
      depth = 0; pending = 0; skipping = 0; itemdepth = 0; opened = 0; fn_name = ""
      for (j = 1; j <= NR; j++) {
        t = L[j]
        lfree = literal_free(t); tmp = lfree; o = gsub(/[{]/, "", tmp)
        tmp = lfree; c = gsub(/[}]/, "", tmp)
        attr = (t ~ /^[[:space:]]*#\[cfg\(test\)\]/ \
          || t ~ /^[[:space:]]*#\[cfg\(any\(test, feature = "test-utils"\)\)\]/)
        rest = t
        # What stands on the attribute line itself is the gated item.
        if (!skipping && attr) { pending = 1; sub(/^[[:space:]]*#\[cfg\([^\]]*\]/, "", rest) }
        if (pending && !skipping) {
          if (rest ~ /^[[:space:]]*(#\[|\/\/|$)/) { depth += o - c; continue }
          skipping = 1; itemdepth = depth; opened = 0; pending = 0; parens = 0
        }
        if (skipping) {
          depth += o - c
          tmp = lfree; parens += gsub(/[(]/, "", tmp); tmp = lfree; parens -= gsub(/[)]/, "", tmp)
          if (depth > itemdepth) opened = 1
          # An item with no body (a field, a `use`, a statement) ends at its
          # own `;` or `,`, not at one inside a signature still open; the
          # last one of a block, at the brace that closes the block.
          if (depth < itemdepth || (opened && depth <= itemdepth) || (!opened && parens <= 0 && lfree ~ /[;,][[:space:]]*$/)) skipping = 0
          continue
        }
        depth += o - c
        if (t ~ /^[[:space:]]*(\/\/|\*|\/\*)/) continue
        if (match(lfree, /(^|[^A-Za-z0-9_])fn [a-z_0-9]+/)) {
          f = substr(lfree, RSTART, RLENGTH); sub(/^.*fn /, "", f); fn_name = f
        }
        printf "%s\t%d\t%s\t%s\n", rel, j, fn_name, lfree
      }
      if (depth != 0 || skipping) exit 2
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
      /^[[:space:]]*#\[cfg\((test|any\(test, feature = "test-utils"\))\)\]/ { gated = 1; path = ""; next }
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
      echo "rust_view: the braces of ${f} do not balance as read, so what ships in it cannot be told" >&2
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
