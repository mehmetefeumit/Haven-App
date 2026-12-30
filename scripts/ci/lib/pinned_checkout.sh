# Where cargo checked out a git dependency at the rev Haven pins. Sourced,
# never run.
#
#   pinned_checkout <repository name> <40-digit rev>
#     prints the directory; returns 2, saying so, when cargo has none at
#     exactly that rev.

pinned_checkout() { # <repository name> <rev>
  local dir
  for dir in "${CARGO_HOME:-${HOME}/.cargo}/git/checkouts/$1"-*/"${2:0:7}"*/; do
    if [[ -n "$2" && "$(git -C "${dir}" rev-parse HEAD 2>/dev/null)" == "$2" ]]; then
      printf '%s\n' "${dir%/}"
      return 0
    fi
  done
  echo "ERROR: cargo has no checkout of $1 at the pinned rev; resolve the crates first (cargo metadata --locked)" >&2
  return 2
}
