#!/usr/bin/env python3
"""Phase 1 of docs/CI_RESTRUCTURE_PLAN.md: the registry covers every old step.

While repo-guards.yml runs each guard both ways — the old `guards` and
`harness` jobs, one step per command, and the registry jobs through
run_guards.sh — this holds the registry to the old steps:

  - every command an old step runs is a registry row with the same command,
    in the same group (`guards` -> static, `harness` -> harness);
  - an old step's `timeout-minutes` is its row's timeout;
  - the privacy ratchet's inline step is the ratchet wrapper's row;
  - the registry jobs install the same tools first (ensure_ci_tools.sh, and
    the same pinned Dart for the harness), and run their group whole: no
    `--fast`, and the static job compares with the run's baseline;
  - an old step whose command this cannot read is a failure, not a pass.

Rows the old steps never ran are printed, not failed: the registry runs
self-tests the old steps missed. Deleted with the old steps at the end of
phase 1.

Usage:
  check_guard_parity.py [--workflow <file>] [--rows <file>]
  check_guard_parity.py --self-test

--rows reads `run_guards.sh --list` output from a file instead of running it.
Exit: 0 covered; 1 an old step is not; 2 the workflow could not be read.
"""

import os
import re
import subprocess
import sys
import tempfile

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", "..", ".."))
WORKFLOW = os.path.join(ROOT, ".github", "workflows", "repo-guards.yml")
OLD_JOBS = {"guards": "static", "harness": "harness"}
NEW_JOBS = {"guards-registry": "static", "harness-registry": "harness"}
PREREQ = "scripts/ci/ensure_ci_tools.sh"
PRIVACY = "scripts/ci/check_privacy_invariants.sh"
PRIVACY_CMD = "bash scripts/ci/privacy_invariants_ratchet.sh"
RUNNER = "scripts/ci/run_guards.sh"
COMMAND = re.compile(
    r"(?:^|[\s;&|(])(bash|python3 -I|dart)\s+((?:scripts|tooling)/[^\s\"';&|)]+)((?:\s+--?[a-z][a-z-]*)*)"
)


def steps_by_job(text):
    """{job id: [step text]}, steps split at their `      - ` line."""
    jobs, job, in_jobs = {}, None, False
    for line in text.splitlines():
        if line.startswith("jobs:"):
            in_jobs = True
            continue
        if not in_jobs:
            continue
        m = re.match(r"^  ([A-Za-z0-9_-]+):\s*$", line)
        if m:
            job = m.group(1)
            jobs[job] = []
            continue
        if job is None:
            continue
        if re.match(r"^      - ", line):
            jobs[job].append([line[8:]])
        elif jobs[job] and (line.startswith("        ") or not line.strip()):
            jobs[job][-1].append(line[8:])
    return {j: ["\n".join(s) for s in steps] for j, steps in jobs.items()}


def step_commands(step):
    """[(launcher, path, flags)] for every command the step's `run:` holds."""
    out, in_run = [], False
    for line in step.splitlines():
        if re.match(r"^run:", line):
            in_run = True
            rest = line[4:].strip()
            if rest and rest not in ("|", ">"):
                out += [m.groups() for m in COMMAND.finditer(rest)]
            continue
        if in_run:
            if re.match(r"^\S", line):
                in_run = False
                continue
            if line.strip().startswith("#"):
                continue
            out += [m.groups() for m in COMMAND.finditer(line)]
    return [(launch, path, " ".join(flags.split())) for launch, path, flags in out]


def run_lines(step):
    """The non-comment lines of the step's `run:`."""
    out, in_run = [], False
    for line in step.splitlines():
        if re.match(r"^run:", line):
            in_run = True
            rest = line[4:].strip()
            if rest and rest not in ("|", ">"):
                out.append(rest)
            continue
        if in_run:
            if re.match(r"^\S", line):
                in_run = False
            elif line.strip() and not line.strip().startswith("#"):
                out.append(line)
    return out


def step_field(step, key):
    m = re.search(r"^" + re.escape(key) + r":\s*(.+?)\s*$", step, re.M)
    return m.group(1) if m else None


def read_rows(path):
    rows = {}
    with open(path) as f:
        for line in f:
            fields = line.rstrip("\n").split("\t")
            if len(fields) == 6:
                rows[fields[5]] = fields
    return rows


def check(workflow_text, rows):
    """[problem], [row commands the old steps never ran]."""
    problems, covered = [], set()
    jobs = steps_by_job(workflow_text)
    for job in list(OLD_JOBS) + list(NEW_JOBS):
        if job not in jobs:
            problems.append(f"repo-guards.yml has no job `{job}`")
    if problems:
        return problems, []

    for job, group in OLD_JOBS.items():
        for step in jobs[job]:
            name = step_field(step, "name") or "(unnamed step)"
            cmds = step_commands(step)
            minutes = step_field(step, "timeout-minutes")
            if not cmds and re.search(r"^run:", step, re.M):
                problems.append(f"{job}: step '{name}' runs a command this check cannot read")
            for launch, path, flags in cmds:
                if path == PREREQ and flags != "--self-test":
                    want = f"{launch} {path}"
                    if not any(
                        want in "\n".join(step_commands_text(s)) for s in jobs[_new(job)]
                    ):
                        problems.append(f"{_new(job)} does not run {path} before the registry")
                    continue
                if path == PRIVACY and flags != "--self-test":
                    cmd = PRIVACY_CMD
                else:
                    cmd = f"{launch} {path}" + (f" {flags}" if flags else "")
                row = rows.get(cmd)
                if row is None:
                    problems.append(f"{job}: step '{name}' runs `{launch} {path} {flags}`, which no registry row runs")
                    continue
                covered.add(cmd)
                if row[1] != group:
                    problems.append(f"{job}: `{cmd}` runs in group {row[1]}, not {group}")
                if row[2] not in ("enforce", "self-test"):
                    problems.append(f"{job}: `{cmd}` is a {row[2]} row, which the registry does not run")
                if minutes is not None and len(cmds) == 1 and row[3] != str(int(minutes) * 60):
                    problems.append(
                        f"{job}: step '{name}' is capped at {minutes} min, its row at {row[3]} s"
                    )

    for job, group in NEW_JOBS.items():
        calls = [c for s in jobs[job] for c in run_lines(s) if RUNNER in c]
        want = [f"--group {group}"] + (["--baseline auto"] if group == "static" else [])
        if len(calls) != 1:
            problems.append(f"{job} runs {RUNNER} {len(calls)} times, not once")
        elif "--fast" in calls[0].split() or not all(w in calls[0] for w in want):
            problems.append(f"{job} runs `{calls[0].strip()}`; it must run {' '.join(want)}, without --fast")

    old_dart = [step_field(s, "uses") for s in jobs["harness"] if "setup-dart" in (step_field(s, "uses") or "")]
    new_dart = [step_field(s, "uses") for s in jobs["harness-registry"] if "setup-dart" in (step_field(s, "uses") or "")]
    if old_dart != new_dart:
        problems.append(f"harness-registry sets up Dart as {new_dart}, the old job as {old_dart}")

    added = sorted(c for c, r in rows.items() if r[2] in ("enforce", "self-test") and c not in covered)
    return problems, added


def _new(job):
    return {"guards": "guards-registry", "harness": "harness-registry"}[job]


def step_commands_text(step):
    return [f"{launch} {path}" for launch, path, _ in step_commands(step)]


def list_rows():
    out = subprocess.run(
        ["bash", os.path.join(ROOT, "scripts", "ci", "run_guards.sh"), "--list"],
        capture_output=True, text=True, cwd=ROOT,
    )
    if out.returncode != 0:
        sys.stderr.write(out.stderr)
        sys.exit(2)
    with tempfile.NamedTemporaryFile("w", delete=False) as f:
        f.write(out.stdout)
    try:
        return read_rows(f.name)
    finally:
        os.unlink(f.name)


def self_test():
    wf = """name: x
jobs:
  guards:
    steps:
      - name: Checkout
        id: checkout
        uses: actions/checkout@x
      - name: Tools
        run: bash scripts/ci/ensure_ci_tools.sh jq=jq
      - name: A
        run: bash scripts/ci/check_a.sh
      - name: A self-test
        run: |
          # bash scripts/ci/check_commented.sh
          bash scripts/ci/check_a.sh --self-test
      - name: Ratchet
        run: |
          bash scripts/ci/check_privacy_invariants.sh --baseline-ref "${b}"
      - name: Ratchet self-test
        run: bash scripts/ci/check_privacy_invariants.sh --self-test
      - name: Tools self-test
        run: bash scripts/ci/ensure_ci_tools.sh --self-test
  harness:
    steps:
      - name: Dart
        uses: dart-lang/setup-dart@aaa # v1
      - name: H
        timeout-minutes: 12
        run: bash tooling/e2e/ci/h.sh --self-test
  guards-registry:
    steps:
      - name: Tools
        run: bash scripts/ci/ensure_ci_tools.sh jq=jq
      - name: Registry
        run: bash scripts/ci/run_guards.sh --group static --baseline auto --out "${o}"
  harness-registry:
    steps:
      - name: Tools
        run: bash scripts/ci/ensure_ci_tools.sh jq=jq
      - name: Dart
        uses: dart-lang/setup-dart@aaa # v1
      - name: Registry
        run: |
          bash scripts/ci/run_guards.sh --group harness --out "${o}"
"""
    rows = {
        "bash scripts/ci/check_a.sh": ["scripts/ci/check_a.sh", "static", "enforce", "600", "-", "bash scripts/ci/check_a.sh"],
        "bash scripts/ci/check_a.sh --self-test": ["x", "static", "self-test", "600", "-", "bash scripts/ci/check_a.sh --self-test"],
        PRIVACY_CMD: [PRIVACY, "static", "enforce", "600", "network", PRIVACY_CMD],
        "bash tooling/e2e/ci/h.sh --self-test": ["y", "harness", "self-test", "720", "-", "bash tooling/e2e/ci/h.sh --self-test"],
        "bash scripts/ci/check_privacy_invariants.sh --self-test": ["p", "static", "self-test", "600", "-", ""],
        "bash scripts/ci/ensure_ci_tools.sh --self-test": ["e", "static", "self-test", "600", "-", ""],
        "bash scripts/ci/new.sh --self-test": ["z", "static", "self-test", "600", "-", "bash scripts/ci/new.sh --self-test"],
    }
    cases, fails = [], 0

    def case(label, text, rws, want_problem):
        nonlocal fails
        problems, added = check(text, rws)
        hit = [p for p in problems if want_problem and re.search(want_problem, p)]
        ok = (not problems) if want_problem is None else bool(hit)
        cases.append(label)
        print(f"  {'PASS' if ok else 'FAIL'} {label}" + ("" if ok else f" — {problems}"))
        if not ok:
            fails += 1
        return added

    print("check_guard_parity --self-test")
    added = case("every old step covered, as it ran", wf, rows, None)
    ok = added == ["bash scripts/ci/new.sh --self-test"]
    print(f"  {'PASS' if ok else 'FAIL'} a row the old steps never ran is reported as added")
    fails += 0 if ok else 1
    r = dict(rows); del r["bash scripts/ci/check_a.sh --self-test"]
    case("an old step no row runs FAILS", wf, r, r"step 'A self-test' runs .*check_a\.sh --self-test")
    case("a commented-out command is not a step's command", wf, rows, None)
    r = dict(rows); r["bash tooling/e2e/ci/h.sh --self-test"] = ["y", "static", "self-test", "720", "-", ""]
    case("a row in another group FAILS", wf, r, r"runs in group static, not harness")
    r = dict(rows); r["bash tooling/e2e/ci/h.sh --self-test"] = ["y", "harness", "self-test", "600", "-", ""]
    case("a row with another timeout FAILS", wf, r, r"capped at 12 min, its row at 600 s")
    r = dict(rows); r[PRIVACY_CMD] = [PRIVACY, "static", "elsewhere", "600", "-", ""]
    case("a row the registry does not run FAILS", wf, r, r"is a elsewhere row")
    r = dict(rows); del r["bash scripts/ci/check_privacy_invariants.sh --self-test"]
    case("the privacy guard's self-test needs its own row, not the wrapper's", wf, r,
         r"'Ratchet self-test' runs .*check_privacy_invariants\.sh --self-test")
    r = dict(rows); del r["bash scripts/ci/ensure_ci_tools.sh --self-test"]
    case("the tool installer's self-test is a row like any other", wf, r, r"'Tools self-test' runs")
    r = dict(rows); del r[PRIVACY_CMD]
    case("the ratchet step needs the wrapper's row", wf, r, r"check_privacy_invariants\.sh --baseline-ref")
    case("a registry job without the tools FAILS",
         wf.replace("  guards-registry:\n    steps:\n      - name: Tools\n        run: bash scripts/ci/ensure_ci_tools.sh jq=jq\n",
                    "  guards-registry:\n    steps:\n      - name: Other\n        run: echo\n"),
         rows, r"guards-registry does not run scripts/ci/ensure_ci_tools\.sh")
    cut = wf.index("  harness-registry:")
    case("another Dart FAILS", wf[:cut] + wf[cut:].replace("setup-dart@aaa", "setup-dart@bbb"), rows,
         r"sets up Dart as")
    case("an old step whose command cannot be read FAILS",
         wf.replace("        run: bash scripts/ci/check_a.sh\n", "        run: ./scripts/ci/check_a.sh\n"), rows,
         r"step 'A' runs a command this check cannot read")
    case("a registry job run with --fast FAILS",
         wf.replace("--group harness --out", "--group harness --fast --out"), rows,
         r"harness-registry runs .*without --fast")
    case("a static registry job that does not compare with the baseline FAILS",
         wf.replace(" --baseline auto", ""), rows, r"guards-registry runs .*--baseline auto")
    case("a registry job that runs the other group FAILS",
         wf.replace("--group harness", "--group static"), rows, r"harness-registry runs .*--group harness")
    case("a registry job that does not run the runner FAILS",
         wf.replace("          bash scripts/ci/run_guards.sh --group harness --out \"${o}\"\n", "          echo\n"), rows,
         r"harness-registry runs scripts/ci/run_guards\.sh 0 times")
    case("a missing registry job FAILS", wf.split("  guards-registry:")[0], rows, r"has no job `guards-registry`")

    if fails:
        print(f"check_guard_parity --self-test: {fails} case(s) FAILED", file=sys.stderr)
        return 1
    print(f"OK: check_guard_parity --self-test passed ({len(cases) + 1}/{len(cases) + 1})")
    return 0


def main(argv):
    if argv[1:2] == ["--self-test"]:
        return self_test()
    workflow, rows_file = WORKFLOW, None
    args = argv[1:]
    while args:
        if args[0] == "--workflow" and len(args) > 1:
            workflow, args = args[1], args[2:]
        elif args[0] == "--rows" and len(args) > 1:
            rows_file, args = args[1], args[2:]
        else:
            print(__doc__, file=sys.stderr)
            return 2
    try:
        with open(workflow) as f:
            text = f.read()
    except OSError as e:
        print(f"check_guard_parity: cannot read {workflow}: {e.strerror}", file=sys.stderr)
        return 2
    rows = read_rows(rows_file) if rows_file else list_rows()
    problems, added = check(text, rows)
    for p in problems:
        print(f"FAIL: {p}")
    for c in added:
        print(f"added: {c}")
    if problems:
        print(f"check_guard_parity: {len(problems)} old step(s) not covered by the registry")
        return 1
    print(f"check_guard_parity: OK — every old step is a registry row ({len(added)} row(s) added)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
