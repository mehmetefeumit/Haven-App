#!/usr/bin/env bash
# CI guard: no tracked text names a workflow file that does not exist.
#
# Renaming or deleting a workflow leaves its name behind in documents, script
# headers and test comments, where it reads as a lane that still runs. A list
# of the places to edit always misses some (docs/CI_RESTRUCTURE_PLAN.md C.4).
#
# Rule: a `<name>.yml` in tracked text, bare or under .github/workflows/, is a
# workflow file, or (bare) some other tracked file's name, or is history and
# says so: the name is followed by `(deleted`, with nothing between them but
# quotes, a line number and further names, so one mark covers a list.
#
# Not read: in *.sh and *.py, anything but whole-line comments, because their
# self-tests invent workflow names and code that opens a missing workflow
# fails by itself; and vendored trees. Not seen: a name whose file was replaced
# by another of the same name, a workflow named without `.yml` (every workflow
# here has that extension), or whether what is said of a file that exists is true.
#
# Usage:
#   check_workflow_names_exist.sh [<root>]
#   check_workflow_names_exist.sh --self-test
#
# Exit: 0 holds; 1 a name resolves to nothing; 2 no name was read at all, the
# tree cannot be read, or a failed self-test.

set -euo pipefail
export LC_ALL=C

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
readonly REPO_ROOT

# check <root>
check() (
  cd "$1"
  local tracked files
  tracked="$(git ls-files '*.yml')" || exit 2
  files="$(git grep -lIF .yml -- . ':!third_party' ':!haven/rust_builder/cargokit')" || {
    echo "FAIL no tracked file names a .yml file, so nothing was checked"
    exit 2
  }
  TRACKED="${tracked}" perl -e '
    use strict;
    my (%workflow, %name);
    for (split /\n/, $ENV{TRACKED}) {
      $workflow{$1} = 1 if m{^\.github/workflows/([^/]+\.yml)$};
      $name{$1} = 1 if m{([^/]+)$};
    }
    $name{"action.yml"} = 1;    # what GitHub calls the file of any action
    my ($seen, $bad) = (0, 0);
    for my $file (split /\n/, do { local $/; <STDIN> }) {
      open(my $fh, "<", $file) or do { print "FAIL $file: $!\n"; exit 2 };
      my $text = do { local $/; <$fh> };
      $text =~ s/^(?!\s*#).*$//mg if $file =~ /\.(sh|py)$/;
      while ($text =~ m{(?<![\w<\$\}*./-])(?:\./)?(\.github/workflows/)?(\w[\w.-]*\.yml)\b}g) {
        my ($path, $yml, $at) = ($1, $2, pos $text);
        $seen++ if $workflow{$yml};
        next if $path ? $workflow{$yml} : $name{$yml};
        next if substr($text, $at) =~ m{^(?:[\s`\x27"*,:#0-9-]|and\s|(?:\.github/workflows/)?\w[\w.-]*\.yml)*\(deleted};
        my $line = 1 + (substr($text, 0, $at) =~ tr/\n//);
        print "FAIL $file:$line: names $yml, which is no workflow here: name the one that took its place, or write (deleted...) after it; if it never was one, write its path or leave out .yml\n";
        $bad = 1;
      }
    }
    if (!$seen) { print "FAIL no text names a workflow that exists, so nothing was checked\n"; exit 2 }
    print "OK: $seen mentions of a workflow file resolve, and every other one is marked deleted\n" if !$bad;
    exit $bad;
  ' <<<"${files}"
)

self_test() {
  local tmp failures=0 cases=0
  tmp="$(mktemp -d)"
  trap 'rm -rf "${tmp:?}"' RETURN

  # _case <name> <want rc> <want text> <file> <line>...: a tree of one workflow
  # and a script, with <file> holding the lines.
  _case() {
    local name="$1" want="$2" text="$3" file="$4" d out got=0
    shift 4
    cases=$(( cases + 1 ))
    d="${tmp}/${cases}"
    mkdir -p "${d}/.github/workflows" "${d}/$(dirname "${file}")"
    printf 'name: CI\n' > "${d}/.github/workflows/ci.yml"
    printf 'flutter: {}\n' > "${d}/deps.yml"
    printf '# ci.yml runs this.\n' > "${d}/run.sh"
    printf '%s\n' "$@" > "${d}/${file}"
    git -C "${d}" init -q && git -C "${d}" add -A
    out="$(check "${d}" 2>&1)" || got=$?
    if [[ "${got}" != "${want}" || "${out}" != *"${text}"* ]]; then
      echo "self-test FAILED [${name}]: want exit ${want} saying '${text}', got ${got}: ${out}" >&2
      failures=$(( failures + 1 ))
    fi
  }

  _case "a workflow, by name and by path, passes" 0 "OK: 3 " d.md 'See `ci.yml` and .github/workflows/ci.yml.'
  _case "another tracked file's name passes" 0 "OK" d.md 'See `deps.yml`.'
  _case "another file's name under the workflows' path fails" 1 "names deps.yml" d.md 'See .github/workflows/deps.yml.'
  _case "a name that is gone fails, with its place" 1 "d.md:2: names e2e-old.yml" d.md 'One.' 'See `e2e-old.yml`.'
  _case "its path fails too" 1 "names e2e-old.yml" d.md 'See `.github/workflows/e2e-old.yml`.'
  _case "so does a call of it" 1 "names e2e-old.yml" .github/workflows/n.yml '    uses: ./.github/workflows/e2e-old.yml'
  _case "marked deleted, it passes" 0 "OK" d.md 'See `e2e-old.yml` (deleted 2026-12-28).'
  _case "with a line number and a line break before the mark, too" 0 "OK" run2.sh '# see `e2e-old.yml:12`' '# (deleted)'
  _case "one mark covers a list" 0 "OK" d.md 'See `a.yml`, `.github/workflows/b.yml` and `c.yml` (deleted).'
  _case "a mark after other words covers nothing" 1 "names a.yml" d.md 'See `a.yml`, now in `c.yml` (deleted).'
  _case "a mark before the name covers nothing" 1 "names a.yml" d.md 'It is (deleted) `a.yml`.'
  _case "a second, unmarked mention fails" 1 "d.md:2: names a.yml" d.md '`a.yml` (deleted).' '`a.yml` runs it.'
  _case "a script's comment is read" 1 "names e2e-old.yml" x.sh '  # as e2e-old.yml does'
  _case "a script's code is not" 0 "OK" x.sh 'cat > "${d}/e2e-old.yml"' "printf e2e-old.yml"
  _case "a workflow's own text is read" 1 "names e2e-old.yml" .github/workflows/n.yml '# as e2e-old.yml does'
  _case "a glob, a placeholder and another tree's path are no names" 0 "OK" d.md 'e2e-*.yml <wf.yml> ${x}.yml theirs/dev/x.yml'
  _case "a vendored tree is not read" 0 "OK" third_party/a.md '`e2e-old.yml`'

  local got=0
  git -C "${tmp}" init -q none
  check "${tmp}/none" >/dev/null 2>&1 || got=$?
  [[ "${got}" == 2 ]] || { echo "self-test FAILED [a tree that names nothing is no pass]: got ${got}" >&2; failures=$(( failures + 1 )); }

  if (( failures )); then
    echo "check_workflow_names_exist.sh --self-test: FAILED (${failures})" >&2
    return 2
  fi
  echo "check_workflow_names_exist.sh --self-test: OK ($(( cases + 1 )) cases)"
}

case "${1:-}" in
  --self-test) self_test ;;
  *) check "${1:-${REPO_ROOT}}" ;;
esac
