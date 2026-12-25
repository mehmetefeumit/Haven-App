#!/usr/bin/env python3
"""Every dependency finding Haven's audits report, judged as owner decision D1 rules.

A finding is any of:
  cargo         a RustSec vulnerability or informational warning (unmaintained,
                unsound, notice) or a yanked crate, in any Cargo lockfile, after
                the reviewed ignores in haven-core/.cargo/audit.toml
  cargo-ignore  an ignore in that file that matches no advisory in any lockfile:
                it silences nothing today and would silence the advisory's return
  cargo-ignore-review
                an ignore whose `# review-by:` date has passed: its reason is
                re-checked and the date moved, or the ignore goes
  cargo-ignore-liftable (full only)
                an ignored advisory that taking every compatible update
                (`cargo update`, in a copy of the tree) clears from a lockfile:
                take the update, and the ignore goes once no lockfile needs it
  pub           a reviewed GitHub advisory against a package a pubspec.lock
                resolves (check_pub_advisories.py)
  maven         a reviewed GitHub advisory against a Maven module the release
                APK packages, as haven/android/app/gradle.lockfile locks it
                (check_maven_advisories.py, whose live canaries and second
                judgement of GitHub's version match are cannot-vouch when they
                fail)
  vendored      a vendored package behind its latest upstream release
                (check_vendored_current.sh)
  swift         a reviewed GitHub advisory against a Swift package the iOS
                app pins (check_swift_packages.py): the workspace's and the
                project's Package.resolved must hold the same pins, judged
                once and named by the workspace's
  swift-upstream
                a pinned Swift package behind the newest release the
                requirement of the plugin depending on it allows
  flutter       the Flutter SDK scripts/ci/flutter_pin.env pins is behind the
                current stable release, which the release list Flutter
                publishes names, and the owner has not declined that release
  flutter-exception
                a declined release that is not the current stable one: it
                silences nothing today and would silence that release's return
  flutter-exception-review
                a declined release whose `# review-by:` date has passed

Usage:
  python3 -I scripts/ci/dependency_audit.py full [--out FILE]
      every finding in this tree fails: the daily run and the release gate,
      so nothing with a finding is ever released
  python3 -I scripts/ci/dependency_audit.py change <base-commit> [--out FILE]
      only a finding this tree has and the base does not fails: a pull request
      or push is judged by what it brings, never by an advisory published
      against what it found, which the daily run files and the release refuses
  python3 -I scripts/ci/dependency_audit.py --self-test

Both trees of a change are judged against one advisory snapshot: a first pass
fetches the RustSec database and the crates.io index entries of every lockfile,
the second reads them offline from the one database on disk, and the pub and
Swift advisories are fetched once, as are GitHub's answer for every Maven module
either tree locks, each Swift package's tags and each plugin archive its
requirement is read from. cargo-audit skips a crate it cannot look up in the
index with no more than a line on stderr, so any stderr in the second pass, a
planted yanked crate it fails to report, an ignore list other than the one the
tree declares, or settings other than cargo-audit's full defaults is "cannot
vouch", never a pass. audit.toml may hold the ignore list and nothing else: any
other key can turn off a class of findings, select targets or move the database.
A Swift pin is judged only at a released version whose upstream tag is its
revision, against the requirement read from the pub.dev archive pubspec.lock
resolves for its plugin, and only when both Package.resolved files hold it;
anything else is "cannot vouch" too.

The ignores are reviewed exceptions the release honours (owner decision,
2026-12-20), kept from being forgotten: each carries a `# review-by:
YYYY-MM-DD` line in the comment block above its id, at most REVIEW_WINDOW_DAYS
out; CLAUDE.md's "Audit exceptions" line names exactly the ignored ids; and
--out lists each with its reason, so the daily run keeps an issue open for it.
A Flutter release the pin declines is the same kind of exception: a comment
block above its `HAVEN_FLUTTER_DECLINED=` line with its reason and review-by
date, named in that CLAUDE.md line as `Flutter <version>`. The pin itself must
be a stable release at its own framework revision, or the audit cannot vouch.

Exit: 0 nothing (or nothing new) found, 1 a finding, 2 cannot vouch.
"""

import importlib.util
import json
import os
import re
import subprocess
import shutil
import sys
import tempfile
import tomllib
import urllib.request
from datetime import date, datetime, timedelta, timezone

SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
REPO_ROOT = os.path.normpath(os.path.join(SCRIPT_DIR, "..", ".."))

CARGO_LOCKFILES = (
    "haven-core/Cargo.lock",
    "haven/rust_builder/Cargo.lock",
    "tooling/logscan/Cargo.lock",
    "tooling/e2e/local-relay/Cargo.lock",
    "tooling/e2e/local-blossom/Cargo.lock",
    "tooling/soak/Cargo.lock",
)
PUB_LOCKFILES = (
    "haven/pubspec.lock",
    "haven/rust_builder/cargokit/build_tool/pubspec.lock",
)
MAVEN_LOCKFILES = ("haven/android/app/gradle.lockfile",)
# The workspace's and the project's (flutter_tools' prefetch resolves in the
# project): one set of pins, judged once, its findings named by the first.
SWIFT_RESOLVED = (
    "haven/ios/Runner.xcworkspace/xcshareddata/swiftpm/Package.resolved",
    "haven/ios/Runner.xcodeproj/project.xcworkspace/xcshareddata/swiftpm/Package.resolved",
)
AUDIT_TOML = "haven-core/.cargo/audit.toml"
# cargo-audit reads `.cargo/audit.toml` from where it runs.
POLICY_DIR = "haven-core"
# Yanked on crates.io; the offline pass must report at least one of them.
CANARY = (("chacha20", "0.10.1"), ("yoke-derive", "0.8.3"))
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
REVIEW_WINDOW_DAYS = 90
EXCEPTIONS_LINE = "- **Audit exceptions**"  # the CLAUDE.md bullet naming every ignore
ID_LINE = re.compile(r'\s*"(RUSTSEC-\d{4}-\d{4})",?\s*(#.*)?')
REVIEW_BY = re.compile(r"review-by:\s*(\S+)")
SELF_TEST_CASES = 118
FLUTTER_PIN = "scripts/ci/flutter_pin.env"
FLUTTER_RELEASES = "https://storage.googleapis.com/flutter_infra_release/releases/releases_linux.json"
PIN_LINE = re.compile(r"HAVEN_FLUTTER_(VERSION|REVISION|DECLINED)=(\S+)")
FLUTTER_NAMED = re.compile(r"\bFlutter (\d+\.\d+\.\d+)\b")


class CannotVouch(Exception):
    pass


def finding(check, scope, ident, package="", version="", detail=""):
    return {"check": check, "scope": scope, "id": ident, "package": package,
            "version": version, "detail": detail}


def key(f):
    """What makes a finding the same one in another tree: its version moves with
    any bump, so only a yanked crate, whose version is the finding, keeps it."""
    pkg = f["package"] + ("@" + f["version"] if f["id"] == "yanked" else "")
    return (f["check"], f["scope"], f["id"], pkg)


def ignore_ids(tree):
    path = os.path.join(tree, AUDIT_TOML)
    if not os.path.exists(path):
        return []
    try:
        with open(path, "rb") as fh:
            policy = tomllib.load(fh)
    except (OSError, tomllib.TOMLDecodeError) as e:
        raise CannotVouch(f"{AUDIT_TOML} does not parse ({type(e).__name__})") from e
    if set(policy) - {"advisories"} or not isinstance(policy.get("advisories", {}), dict) or set(
            policy.get("advisories", {})) - {"ignore"}:
        raise CannotVouch(f"{AUDIT_TOML} may hold [advisories] ignore and nothing else")
    ids = policy.get("advisories", {}).get("ignore", [])
    if not isinstance(ids, list) or not all(
            isinstance(i, str) and re.fullmatch(r"RUSTSEC-\d{4}-\d{4}", i) for i in ids):
        raise CannotVouch(f"{AUDIT_TOML}: an ignore entry is not a RUSTSEC id")
    return ids


def exception_notes(tree, ids):
    """{id: (review-by date or None, the comment block above it)} for every ignore."""
    path = os.path.join(tree, AUDIT_TOML)
    lines = open(path, encoding="utf-8").read().splitlines() if os.path.exists(path) else []
    notes = {}
    for ident in ids:
        at = next((i for i, ln in enumerate(lines) if (m := ID_LINE.fullmatch(ln)) and m.group(1) == ident), None)
        if at is None:
            raise CannotVouch(f"{AUDIT_TOML}: {ident} is not on a line of its own under its reason")
        block, j = [], at - 1
        while j >= 0 and (lines[j].lstrip().startswith("#") or ID_LINE.fullmatch(lines[j])):
            if lines[j].lstrip().startswith("#"):
                block.append(lines[j].lstrip()[1:].strip())
            j -= 1
        block.reverse()
        notes[ident] = (review_due(block), "\n".join(block))
    return notes


def review_due(block):
    due = None
    for text in block:
        if m := REVIEW_BY.search(text):
            try:
                due = date.fromisoformat(m.group(1))
            except ValueError:
                due = None
    return due


def review_findings(notes, today, strict, where=AUDIT_TOML, check="cargo-ignore-review"):
    """An exception past its review date. `strict` (the tree under judgement, not
    its base) also refuses one with no date or one set beyond the window."""
    found = []
    for ident, (due, _) in sorted(notes.items()):
        if due is None:
            if strict:
                raise CannotVouch(f"{where}: {ident} has no '# review-by: YYYY-MM-DD' line above it")
            continue
        if strict and due > today + timedelta(days=REVIEW_WINDOW_DAYS):
            raise CannotVouch(f"{where}: {ident}'s review-by is more than {REVIEW_WINDOW_DAYS} days out")
        if today > due:
            found.append(finding(check, where, ident,
                                 detail=f"its review was due {due}: re-check the reason above it, then move the date "
                                        f"(at most {REVIEW_WINDOW_DAYS} days out) or delete the ignore"))
    return found


def require_documented(root, ids, declined=()):
    """CLAUDE.md, which every agent reads first, names every reviewed exception."""
    path = os.path.join(root, "CLAUDE.md")
    lines = open(path, encoding="utf-8").read().splitlines() if os.path.exists(path) else []
    named = [ln for ln in lines if ln.startswith(EXCEPTIONS_LINE)]
    if len(named) != 1 or set(re.findall(r"RUSTSEC-\d{4}-\d{4}", named[0])) != set(ids):
        raise CannotVouch(f"CLAUDE.md's \"Audit exceptions\" line must name exactly the ignores of {AUDIT_TOML}")
    if set(FLUTTER_NAMED.findall(named[0])) != set(declined):
        raise CannotVouch(f"CLAUDE.md's \"Audit exceptions\" line must name exactly the releases {FLUTTER_PIN} "
                          "declines, each as `Flutter <version>`")


def flutter_pin(tree):
    """(version, revision, {declined version: (review-by, reason)}) of a tree's
    pin, or None for a tree without one."""
    path = os.path.join(tree, FLUTTER_PIN)
    if not os.path.exists(path):
        return None
    lines = open(path, encoding="utf-8").read().splitlines()
    fields, declined = {"VERSION": [], "REVISION": [], "DECLINED": []}, {}
    for i, ln in enumerate(lines):
        if not ln or ln.startswith("#"):
            continue
        if not (m := PIN_LINE.fullmatch(ln)):
            raise CannotVouch(f"{FLUTTER_PIN}: line {i + 1} is neither a comment nor a pin")
        fields[m.group(1)].append(m.group(2))
        if m.group(1) == "DECLINED":
            j = i
            while j > 0 and lines[j - 1].startswith("#"):
                j -= 1
            block = [t[1:].strip() for t in lines[j:i]]
            declined[m.group(2)] = (review_due(block), "\n".join(block))
    if len(fields["VERSION"]) != 1 or len(fields["REVISION"]) != 1 or len(fields["DECLINED"]) != len(declined):
        raise CannotVouch(f"{FLUTTER_PIN} must name one version, one revision and each declined release once")
    return fields["VERSION"][0], fields["REVISION"][0], declined


def fetch_flutter_releases():
    with urllib.request.urlopen(FLUTTER_RELEASES, timeout=60) as resp:
        return json.load(resp)


def flutter_stable(releases):
    """(the current stable version, {version: framework revision} of every stable release)."""
    try:
        current = releases["current_release"]["stable"]
        stable = {r["version"]: r["hash"] for r in releases["releases"] if r["channel"] == "stable"}
    except (KeyError, TypeError) as e:
        raise CannotVouch("Flutter's release list does not parse") from e
    named = [v for v, h in stable.items() if h == current]
    if not named:
        raise CannotVouch("Flutter's release list does not name its current stable release")
    return named[0], stable


def flutter_findings(tree, stable, today, strict):
    pin = flutter_pin(tree)
    if pin is None:
        if strict:
            raise CannotVouch(f"{FLUTTER_PIN} is missing: nothing says which Flutter SDK Haven ships")
        return []
    version, revision, declined = pin
    current, releases = stable
    if releases.get(version) != revision:
        if strict:
            raise CannotVouch(f"{FLUTTER_PIN}: {version} at that revision is not a stable Flutter release")
        return []
    found = []
    if version != current and current not in declined:
        found.append(finding("flutter", FLUTTER_PIN, "behind-stable", "flutter", version,
                             f"the current stable release is {current}: move the pin to it (version and "
                             "revision), or the owner declines it as a reviewed exception"))
    found += [finding("flutter-exception", FLUTTER_PIN, f"Flutter {v}",
                      detail=f"declines {v}, which is not the current stable release ({current}): it silences "
                             "nothing today; delete it")
              for v in sorted(declined) if v != current]
    return found + review_findings({f"Flutter {v}": n for v, n in declined.items()}, today, strict,
                                   FLUTTER_PIN, "flutter-exception-review")


# What the app is built from: cargokit's cargo build, its build tool's
# `pub get`, and the `flutter pub get` of the release and of the iOS launch
# gate, whose simulator build is a release asset.
CARGOKIT_YAML = "haven/rust_builder/cargokit.yaml"
BUILD_TOOL_RUNNER = "haven/rust_builder/cargokit/run_build_tool.sh"
RELEASE_WORKFLOW = ".github/workflows/release-build.yml"
LAUNCH_GATE_IOS = ".github/workflows/launch-gate-ios.yml"


def require_pinned_builds(root):
    """The app is built from the lockfiles audited here, or not at all: an
    audit of a lockfile the build re-resolves vouches for nothing."""
    def text(rel):
        path = os.path.join(root, rel)
        return open(path, encoding="utf-8").read() if os.path.exists(path) else ""
    for conf in ("debug", "profile", "release"):
        block = re.search(rf"^  {conf}:\n((?:    .*\n)*)", text(CARGOKIT_YAML), re.M)
        if not block or "      - --locked\n" not in block.group(1):
            raise CannotVouch(f"{CARGOKIT_YAML} must pass --locked to the {conf} build")
    for rel, cmd in ((BUILD_TOOL_RUNNER, "pub get"), (RELEASE_WORKFLOW, "flutter pub get"), (LAUNCH_GATE_IOS, "flutter pub get")):
        gets = [ln for ln in text(rel).splitlines() if cmd in ln and not ln.lstrip().startswith("#")]
        if not gets or any("--enforce-lockfile" not in ln for ln in gets):
            raise CannotVouch(f"every `{cmd}` in {rel} must pass --enforce-lockfile")
    require_locked_maven(root)


# The Gradle lockfile is what the release resolves only while every one of
# these holds; each pattern is the one spelling the check accepts or refuses.
APP_GRADLE = "haven/android/app/build.gradle.kts"
# The one place locking is configured: STRICT, and only the engine left out
# (the Flutter pin covers it).
LOCK_BLOCK = re.compile(r'dependencyLocking\s*\{\s*lockMode\s*=\s*LockMode\.STRICT\s*'
                        r'(?:ignoredDependencies\.add\("io\.flutter:\*"\)\s*)?\}')
LOCK_ACTIVATED = re.compile(r'configurations\.matching\s*\{\s*it\.name\s*==\s*"releaseRuntimeClasspath"\s*\}'
                            r"\s*\.configureEach\s*\{\s*resolutionStrategy\.activateDependencyLocking\(\)\s*\}")
# Anything else that touches locking, in any spelling Gradle takes (a getter,
# a setter, another mode, another lockfile, locking off), in any build file.
LOCKING = re.compile(r"dependencylocking|lockmode|ignoreddependencies|\blockfile\b", re.I)
# Rewrites the lockfile from whatever resolves, so STRICT never refuses.
LOCK_WRITE = re.compile(r"--(?:write|update)-locks|[wW]riteDependencyLocks|[lL]ockedDependenciesToUpdate")
BUILD_RELEASE = "scripts/build_release.sh"
BUILD_APK = "scripts/ci/build_apk_with_retry.sh"
# build_release.sh runs build_apk_with_retry.sh in this mode alone.
PROVISION_ONLY = re.compile(r'^if \[\[ "\$1" == "--provision-only".*?^fi$', re.M | re.S)
# Every build file of the app and its in-tree plugins (cargokit included)
# joins the release build; generated and cache directories do not.
GRADLE_ROOTS = ("haven", "third_party")
NOT_SOURCE = {"build", ".gradle", ".dart_tool", ".cxx", "node_modules"}


def gradle_files(root):
    found = []
    for top in GRADLE_ROOTS:
        for d, dirs, files in os.walk(os.path.join(root, top)):
            dirs[:] = sorted(x for x in dirs if x not in NOT_SOURCE and not x.startswith("."))
            found += [os.path.relpath(os.path.join(d, f), root) for f in sorted(files)
                      if f.endswith((".gradle", ".gradle.kts"))]
    return found


def require_locked_maven(root):
    """The release APK packages exactly the Maven modules the audited lockfile
    lists: Gradle refuses any other (STRICT on releaseRuntimeClasspath), only the
    engine is left out, and nothing on the release path rewrites the lockfile."""
    def code(text):
        return "\n".join(ln for ln in text.splitlines() if not ln.lstrip().startswith(("#", "//")))

    def read(rel):
        path = os.path.join(root, rel)
        return open(path, encoding="utf-8").read() if os.path.exists(path) else ""
    release = code(read(BUILD_RELEASE))
    if any("build_apk_with_retry.sh" in ln and "--provision-only" not in ln for ln in release.splitlines()):
        raise CannotVouch(f"{BUILD_RELEASE} may run {BUILD_APK} only with --provision-only")
    provision = PROVISION_ONLY.search(read(BUILD_APK))
    if not provision:
        raise CannotVouch(f"{BUILD_APK} has no --provision-only branch to judge")
    inits = sorted(set(re.findall(r"scripts/ci/[\w.-]+\.init\.gradle\.kts", release)))
    gradle = {rel: code(read(rel)) for rel in gradle_files(root) + inits}
    app = gradle.get(APP_GRADLE, "")
    if len(LOCK_BLOCK.findall(app)) != 1 or len(LOCK_ACTIVATED.findall(app)) != 1:
        raise CannotVouch(f"{APP_GRADLE} must lock releaseRuntimeClasspath in one dependencyLocking block, "
                          "lockMode LockMode.STRICT, leaving only io.flutter:* out")
    gradle[APP_GRADLE] = LOCK_ACTIVATED.sub("", LOCK_BLOCK.sub("", app))
    for rel, text in gradle.items():
        if LOCKING.search(text):
            raise CannotVouch(f"{rel} changes dependency locking outside {APP_GRADLE}'s one block")
    paths = {RELEASE_WORKFLOW: code(read(RELEASE_WORKFLOW)), BUILD_RELEASE: release,
             BUILD_APK + " --provision-only": code(provision.group(0)), **gradle}
    for rel, text in paths.items():
        if LOCK_WRITE.search(text):
            raise CannotVouch(f"{rel} is on the release path and rewrites the Gradle lockfile")


def run_cargo_audit(lock, cwd, fetch, yanked=True):
    cmd = (["cargo", "audit", "--json", "--file", lock] + ([] if fetch else ["--no-fetch"])
           + ([] if yanked else ["--no-yanked"]))
    p = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, stdin=subprocess.DEVNULL, check=False)
    return p.returncode, p.stdout, p.stderr


# cargo-audit's defaults: every informational kind, every severity, every target.
FULL_SETTINGS = {"informational_warnings": ["notice", "unmaintained", "unsound"], "severity": None,
                 "target_arch": [], "target_os": []}


def report_of(run, lock, label, cwd, ignores, yanked=True):
    """One offline cargo-audit report, refused unless it is whole, ran with the
    full defaults and applied `ignores`."""
    rc, out, err = run(lock, cwd, False, yanked)
    if err.strip():
        raise CannotVouch(f"cargo audit {label}: {err.strip().splitlines()[0]}")
    if rc not in (0, 1):
        raise CannotVouch(f"cargo audit {label} exited {rc}")
    try:
        report = json.loads(out)
        vulns = report["vulnerabilities"]["list"]
        warnings = report["warnings"]
        settings = report["settings"]
        applied = settings["ignore"]
        narrowed = {k: (sorted(settings[k]) if isinstance(v, list) else settings[k]) for k, v in FULL_SETTINGS.items()}
    except (ValueError, KeyError, TypeError) as e:
        raise CannotVouch(f"cargo audit {label}: not a cargo-audit JSON report") from e
    if sorted(applied) != sorted(ignores):
        raise CannotVouch(f"cargo audit {label} applied another ignore list than {AUDIT_TOML}")
    if narrowed != FULL_SETTINGS:
        raise CannotVouch(f"cargo audit {label} ran with narrowed settings")
    return vulns, warnings


GIT_SOURCE = "git+"
# A fork's version may not show a fix it carries, or may claim one it lacks.
GIT_NOTE = " (git source, matched by name and version)"


def git_copy(lock, d):
    """`lock`'s git-sourced packages, each named as crates.io's, in one lockfile
    (None when it has none): cargo-audit judges only default-registry packages.
    A source that is none of crates.io, git or a path (no source) is judged by
    nothing here, so it cannot be vouched for."""
    try:
        with open(lock, "rb") as fh:
            packages = tomllib.load(fh).get("package", [])
        named = sorted({(p["name"], p["version"]) for p in packages
                        if p.get("source", "").startswith(GIT_SOURCE)})
        other = sorted({p["name"] for p in packages if p.get("source", REGISTRY) != REGISTRY
                        and not p["source"].startswith(GIT_SOURCE)})
    except (OSError, tomllib.TOMLDecodeError, KeyError, TypeError, AttributeError) as e:
        raise CannotVouch(f"{lock} is not a lockfile ({type(e).__name__})") from e
    if other:
        raise CannotVouch(f"{lock}: no audit judges the source of {', '.join(other)}")
    if not named:
        return None
    path = os.path.join(d, "Cargo.lock")
    with open(path, "w", encoding="utf-8") as fh:
        fh.write("version = 4\n")
        for name, version in named:
            fh.write(f'\n[[package]]\nname = "{name}"\nversion = "{version}"\nsource = "{REGISTRY}"\n')
    return path


def reports(run, lock, label, cwd, ignores, yanked=True):
    """report_of over `lock`, and over its git-sourced packages as if crates.io
    served them, without the yanked check: no index holds a git revision."""
    vulns, warnings = report_of(run, lock, label, cwd, ignores, yanked)
    with tempfile.TemporaryDirectory() as d:
        if copy := git_copy(lock, d):
            gv, gw = report_of(run, copy, label + " (git sources)", cwd, ignores, False)
            for item in gv + [w for ws in gw.values() for w in ws]:
                item["git"] = True
            vulns = vulns + gv
            warnings = {k: warnings.get(k, []) + gw.get(k, []) for k in set(warnings) | set(gw)}
    return vulns, warnings


def advisory_ids(vulns, warnings):
    """Ids of advisories a report names as its own (an alias or related id is not one)."""
    ids = {v["advisory"]["id"] for v in vulns}
    for items in warnings.values():
        ids.update(w["advisory"]["id"] for w in items if w.get("advisory"))
    return ids


def cargo_findings(tree, rels, run):
    """The findings, and {lockfile: the ignored ids that match in it}."""
    found = []
    ignores = ignore_ids(tree)
    seen, matched = set(), {}
    with tempfile.TemporaryDirectory() as bare:
        for rel in rels:
            lock = os.path.join(tree, rel)
            vulns, warnings = reports(run, lock, rel, os.path.join(tree, POLICY_DIR), ignores)
            for v in vulns:
                a = v["advisory"]
                found.append(finding("cargo", rel, a["id"], v["package"]["name"], v["package"]["version"],
                                     "vulnerability: " + (a.get("title") or "") + GIT_NOTE * bool(v.get("git"))))
            for kind, items in warnings.items():
                for w in items:
                    a = w.get("advisory")
                    found.append(finding("cargo", rel, a["id"] if a else kind, w["package"]["name"],
                                         w["package"]["version"], kind + (": " + (a.get("title") or "") if a else "")
                                         + GIT_NOTE * bool(w.get("git"))))
            # From an empty directory no audit.toml applies: what the ignores must still match.
            ids = advisory_ids(*reports(run, lock, rel + " (no ignores)", bare, []))
            seen |= ids
            matched[rel] = ids & set(ignores)
    found += [finding("cargo-ignore", AUDIT_TOML, i, detail="matches no advisory in any lockfile")
              for i in ignores if i not in seen]
    return found, matched


def update_locks(tree, rels, dest):
    """{lockfile: its copy with every compatible update taken}, resolved in a copy
    of the tree's tracked files so the checkout is never written."""
    listed = subprocess.run(["git", "-C", tree, "ls-files", "-z"], capture_output=True, check=True).stdout
    for rel in listed.decode().split("\0"):
        src = os.path.join(tree, rel)
        if rel and os.path.lexists(src):
            os.makedirs(os.path.dirname(os.path.join(dest, rel)), exist_ok=True)
            shutil.copy2(src, os.path.join(dest, rel), follow_symlinks=False)
    for rel in rels:
        p = subprocess.run(["cargo", "update", "-q", "--manifest-path",
                            os.path.join(dest, os.path.dirname(rel), "Cargo.toml")],
                           capture_output=True, text=True, stdin=subprocess.DEVNULL, check=False)
        if p.returncode != 0:
            raise CannotVouch(f"cargo update for {rel} failed: " + (p.stderr.strip().splitlines() or ["no output"])[-1])
    return {rel: os.path.join(dest, rel) for rel in rels}


def liftable_findings(tree, matched, run, update):
    """An ignored advisory that taking every compatible update clears from a lockfile."""
    rels = [r for r in CARGO_LOCKFILES if matched.get(r)]
    if not rels:
        return []
    found = []
    with tempfile.TemporaryDirectory() as d, tempfile.TemporaryDirectory() as bare:
        locks = update(tree, rels, d)
        for rel in rels:
            # Only which advisories still match is asked; the updated crates'
            # index entries are not in the snapshot, so no yanked check.
            still = advisory_ids(*reports(run, locks[rel], rel + " (all compatible updates)", bare, [], False))
            found += [finding("cargo-ignore-liftable", rel, i,
                              detail="taking every compatible update (cargo update) clears it here: take the update, "
                                     "then delete the ignore once no lockfile needs it")
                      for i in sorted(matched[rel] - still)]
    return found


def write_canary(d):
    lock = os.path.join(d, "Cargo.lock")
    with open(lock, "w", encoding="utf-8") as fh:
        fh.write("version = 4\n")
        for name, version in CANARY:
            fh.write(f'\n[[package]]\nname = "{name}"\nversion = "{version}"\nsource = "{REGISTRY}"\n')
    return lock


def check_canary(run, lock):
    _, warnings = report_of(run, lock, "canary", os.path.dirname(lock), [])
    reported = {(w["package"]["name"], w["package"]["version"]) for w in warnings.get("yanked", [])}
    if not reported & set(CANARY):
        raise CannotVouch("the planted yanked crates were not reported: the yanked check did not run")


def warm(run, locks):
    """Fetch the database and every lockfile's crates.io index entries. The
    verdict comes from the offline pass; a failure here shows up there."""
    for lock in locks:
        run(lock, os.path.dirname(lock), True)


def load_pub_module():
    sys.dont_write_bytecode = True  # no __pycache__ in the checkout
    spec = importlib.util.spec_from_file_location("check_pub_advisories", os.path.join(SCRIPT_DIR, "check_pub_advisories.py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def pub_findings(tree, rels, pub, advisories):
    found = []
    for rel in rels:
        packages = pub.read_packages(os.path.join(tree, rel))
        if packages is None:
            raise CannotVouch(f"{rel} holds nothing to judge")
        try:
            hits = pub.findings(packages, advisories)
        except ValueError as e:
            raise CannotVouch("a pub advisory range did not parse") from e
        found += [finding("pub", rel, ghsa, name, version, "reviewed GitHub advisory")
                  for name, version, ghsa in hits]
    return found


def load_maven_module():
    sys.dont_write_bytecode = True
    spec = importlib.util.spec_from_file_location("check_maven_advisories",
                                                  os.path.join(SCRIPT_DIR, "check_maven_advisories.py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def load_swift_module():
    sys.dont_write_bytecode = True
    spec = importlib.util.spec_from_file_location("check_swift_packages", os.path.join(SCRIPT_DIR, "check_swift_packages.py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def maven_findings(trees, maven):
    """{tree: findings} from one judgement of every Maven module any tree locks.
    The tree under judgement must have its lockfile; a base from before it has none."""
    locked = {}
    try:
        for t in trees:
            for rel in MAVEN_LOCKFILES:
                if os.path.exists(os.path.join(t, rel)):
                    locked[(t, rel)] = maven.read_lockfile(os.path.join(t, rel))
                elif t == trees[0]:
                    raise CannotVouch(f"{rel} is missing: nothing records which Maven modules the release APK packages")
        hits = maven.judge(set().union(*locked.values()))
    except maven.NoVerdict as e:
        raise CannotVouch(str(e)) from e
    found = {t: [] for t in trees}
    for (t, rel), modules in sorted(locked.items()):
        found[t] += [finding("maven", rel, ghsa, name, version, "reviewed GitHub advisory, "
                             + (f"first patched in {patched}" if patched else "no patched release"))
                     for name, version in sorted(modules) for ghsa, patched in hits.get((name, version), [])]
    return found


def swift_findings(tree, swift, advisories, strict):
    """A tree with any Package.resolved needs every one, holding the same pins.
    Pins the tree under judgement holds that cannot be judged are cannot-vouch;
    in its base, they are judged as having no finding."""
    if not any(os.path.exists(os.path.join(tree, r)) for r in SWIFT_RESOLVED):
        return []
    try:
        return [finding(check, SWIFT_RESOLVED[0], ident, package, version, detail)
                for check, ident, package, version, detail in swift.judge(tree, SWIFT_RESOLVED, advisories)]
    except swift.Unjudgeable as e:
        if strict:
            raise CannotVouch(str(e)) from e
        return []


def run_vendored(roots):
    p = subprocess.run(["bash", os.path.join(SCRIPT_DIR, "check_vendored_current.sh"), "--latest", *roots],
                       capture_output=True, text=True, stdin=subprocess.DEVNULL, check=False)
    return p.returncode, p.stdout, p.stderr


def vendored_findings(roots, run):
    """{root: findings} from one check_vendored_current.sh call judging every root."""
    rc, out, err = run(roots)
    if rc not in (0, 1):
        raise CannotVouch("check_vendored_current.sh: " + (err.strip().splitlines() or ["no verdict"])[0])
    found = {r: [] for r in roots}
    for line in out.splitlines():
        for root in roots:
            m = re.fullmatch(re.escape(root) + r" (\S+): vendored (\S+), pub\.dev's latest is (\S+) .*",
                             line[5:]) if line.startswith("FAIL ") else None
            if m:
                found[root].append(finding("vendored", "third_party/" + m.group(1), "behind-upstream", m.group(1),
                                           m.group(2), "latest release is " + m.group(3)))
    if (rc == 1) != any(found.values()):
        raise CannotVouch("check_vendored_current.sh: its exit code and its lines disagree")
    return found


def tracked(pattern):
    out = subprocess.run(["git", "-C", REPO_ROOT, "ls-files", "--", pattern],
                         capture_output=True, text=True, check=True).stdout.split()
    return set(out)


def require_complete(cargo, pub, swift, maven=frozenset(MAVEN_LOCKFILES)):
    """Every lockfile in the tree is audited, and every audited one exists. A
    Gradle lockfile is written beside the build file whose configuration it
    locks, and plugins' build files live outside haven/android, so every
    *.lockfile counts."""
    for listed, found, what in ((set(CARGO_LOCKFILES), cargo, "Cargo.lock"), (set(PUB_LOCKFILES), pub, "pubspec.lock"),
                                (set(SWIFT_RESOLVED), swift, "Package.resolved"),
                                (set(MAVEN_LOCKFILES), maven, "Gradle lockfile")):
        if listed != found:
            raise CannotVouch(f"the {what} files in the tree ({sorted(found)}) are not the ones audited ({sorted(listed)})")


def base_tree(commit, dest, repo=REPO_ROOT):
    present = [p for p in CARGO_LOCKFILES + PUB_LOCKFILES + SWIFT_RESOLVED + MAVEN_LOCKFILES
               + (AUDIT_TOML, FLUTTER_PIN, "third_party")
               if subprocess.run(["git", "-C", repo, "cat-file", "-e", f"{commit}:{p}"],
                                 capture_output=True, check=False).returncode == 0]
    archive = subprocess.run(["git", "-C", repo, "archive", "--format=tar", commit, "--", *present],
                             capture_output=True, check=False)
    if archive.returncode != 0:
        raise CannotVouch(f"cannot read the base commit {commit}")
    subprocess.run(["tar", "-x", "-C", dest], input=archive.stdout, check=True)


def audit(trees, cargo_run, pub_fetch, vendored_run, pub, today, update=None, flutter_fetch=fetch_flutter_releases,
          swift=None, maven=None):
    """{tree: findings} for every tree, against one snapshot of every database.
    `trees[0]` is the tree under judgement; with `update`, it alone is asked
    which ignores a compatible update would lift."""
    present = {t: ([r for r in CARGO_LOCKFILES if os.path.exists(os.path.join(t, r))],
                   [r for r in PUB_LOCKFILES if os.path.exists(os.path.join(t, r))]) for t in trees}
    with tempfile.TemporaryDirectory() as d:
        canary = write_canary(d)
        warm(cargo_run, [canary] + [os.path.join(t, r) for t in trees for r in present[t][0]])
        check_canary(cargo_run, canary)
    advisories = pub.fetch_checked(pub_fetch)
    if advisories is None:
        raise CannotVouch("the pub advisory database gave no verdict")
    vendored = vendored_findings(list(trees), vendored_run)
    swift = swift or load_swift_module()
    swift_advisories = swift.fetch_checked()
    if swift_advisories is None:
        raise CannotVouch("the swift advisory database gave no verdict")
    try:
        stable = flutter_stable(flutter_fetch())
    except OSError as e:
        raise CannotVouch("Flutter's release list could not be fetched") from e
    maven_found = maven_findings(trees, maven)
    result = {}
    for t in trees:
        cargo, matched = cargo_findings(t, present[t][0], cargo_run)
        result[t] = (cargo + review_findings(exception_notes(t, ignore_ids(t)), today, t == trees[0])
                     + pub_findings(t, present[t][1], pub, advisories) + vendored[t]
                     + flutter_findings(t, stable, today, t == trees[0]) + maven_found[t]
                     + swift_findings(t, swift, swift_advisories, t == trees[0]))
        if update and t == trees[0]:
            result[t] += liftable_findings(t, matched, cargo_run, update)
    return result


def line(f):
    pkg = f" {f['package']} {f['version']}".rstrip()
    return f"{f['scope']}: {f['id']}{pkg} — {f['detail']}"


def write_out(path, mode, verdict, findings, introduced, exceptions=()):
    if path:
        with open(path, "w", encoding="utf-8") as fh:
            json.dump({"mode": mode, "verdict": verdict, "findings": findings, "introduced": introduced,
                       "exceptions": list(exceptions)}, fh, indent=1)


def main(argv, cargo_run=run_cargo_audit, vendored_run=run_vendored, pub=None, pub_fetch=None, head=REPO_ROOT,
         update=update_locks, today=None, flutter_fetch=fetch_flutter_releases, swift=None, maven=None):
    args = list(argv)
    out = None
    if "--out" in args:
        i = args.index("--out")
        out = args[i + 1] if i + 1 < len(args) else None
        del args[i:i + 2]
    if not args or args[0] not in ("full", "change") or len(args) != (1 if args[0] == "full" else 2) or (
            "--out" in argv and not out):
        print("usage: dependency_audit.py full | change <base-commit> [--out FILE] | --self-test", file=sys.stderr)
        return 2
    mode = args[0]
    pub = pub or load_pub_module()
    today = today or datetime.now(timezone.utc).date()
    try:
        if head == REPO_ROOT:
            require_complete(tracked("*Cargo.lock"), tracked("*pubspec.lock"), tracked("*Package.resolved"),
                             tracked("*.lockfile"))
            require_documented(REPO_ROOT, ignore_ids(REPO_ROOT), (flutter_pin(REPO_ROOT) or ("", "", {}))[2])
            require_pinned_builds(REPO_ROOT)
        with tempfile.TemporaryDirectory() as base:
            trees = [head]
            if mode == "change":
                base_tree(args[1], base)
                trees.append(base)
            result = audit(trees, cargo_run, pub_fetch or pub.fetch_all, vendored_run, pub, today,
                           update if mode == "full" else None, flutter_fetch, swift, maven or load_maven_module())
        exceptions = [{"id": i, "file": AUDIT_TOML, "review_by": str(due) if due else None, "reason": reason}
                      for i, (due, reason) in sorted(exception_notes(head, ignore_ids(head)).items())]
        exceptions += [{"id": f"Flutter {v}", "file": FLUTTER_PIN, "review_by": str(due) if due else None,
                        "reason": reason}
                       for v, (due, reason) in sorted((flutter_pin(head) or ("", "", {}))[2].items())]
    except Exception as e:  # noqa: BLE001 - whatever stopped the audit, it found nothing
        reason = str(e) if isinstance(e, CannotVouch) else f"the audit stopped ({type(e).__name__})"
        print(f"::error title=Dependency audit cannot vouch::{reason}")
        write_out(out, mode, "unknown", [], [])
        return 2
    found = result[head]
    if mode == "full":
        for f in found:
            print(f"::error title=Dependency finding::{line(f)}")
        print(f"dependency audit: {len(found)} finding(s) in this tree")
        write_out(out, mode, "findings" if found else "clean", found, found, exceptions)
        return 1 if found else 0
    before = {key(f) for f in result[trees[1]]}
    introduced = [f for f in found if key(f) not in before]
    for f in found:
        if key(f) in before:
            print(f"::notice title=Dependency finding the base has too::{line(f)} (the daily audit files it; the release refuses it)")
        else:
            print(f"::error title=Dependency finding this change brings::{line(f)}")
    print(f"dependency audit: {len(introduced)} finding(s) this change brings, {len(found) - len(introduced)} the base has too")
    write_out(out, mode, "findings" if found else "clean", found, introduced, exceptions)
    return 1 if introduced else 0


# ---------------------------------------------------------------------------
# Self-test: fixture trees and a fake cargo-audit, so every verdict path runs
# without the network. The report fields are the ones cargo-audit 0.23 writes.
# ---------------------------------------------------------------------------
def self_test():
    fails, checked = 0, 0

    def expect(label, got, want):
        nonlocal fails, checked
        checked += 1
        if got == want:
            print("  ok   " + label)
        else:
            print(f"  FAIL {label}: got {got!r}, want {want!r}")
            fails += 1

    def vuln(ident, name, version):
        return {"advisory": {"id": ident, "title": "t", "aliases": ["GHSA-x"], "related": ["RUSTSEC-2099-0001"]},
                "package": {"name": name, "version": version}}

    def warn(kind, ident, name, version):
        return {"kind": kind, "package": {"name": name, "version": version},
                "advisory": {"id": ident, "title": "t", "aliases": [], "related": []} if ident else None}

    def report(vulns=(), warnings=None, ignore=()):
        settings = {"target_arch": [], "target_os": [], "severity": None, "ignore": list(ignore),
                    "informational_warnings": ["unmaintained", "unsound", "notice"]}
        return json.dumps({"database": {"last-commit": None}, "settings": settings,
                           "vulnerabilities": {"found": bool(vulns), "list": list(vulns)},
                           "warnings": warnings or {}})

    class FakeCargo:
        """cargo-audit over fixture trees: each lockfile's text names its fixture."""
        def __init__(self, fixtures, stderr="", canary=True):
            self.fixtures, self.stderr, self.canary = fixtures, stderr, canary
            self.offline_before_warm = False
            self.warmed = set()

        def __call__(self, lock, cwd, fetch, yanked=True):
            text = open(lock, encoding="utf-8").read()
            if fetch:
                self.warmed.add(lock)
                return 0, "", "Fetching advisory database\n"
            if lock not in self.warmed:
                self.offline_before_warm = True
            policy = os.path.exists(os.path.join(cwd, ".cargo", "audit.toml"))
            applied = ignore_ids(os.path.dirname(cwd)) if policy else []
            if f'name = "{CANARY[0][0]}"' in text:  # the canary
                y = {"yanked": [warn("yanked", None, n, v) for n, v in CANARY]} if self.canary else {}
                return 0, report(warnings=y), ""
            if not text.startswith("# "):  # a git copy: no crates.io index holds these
                if yanked:
                    return 0, report(ignore=applied), "error: couldn't check if the package is yanked: x\n"
                vulns = [vuln("RUSTSEC-2026-0004", "forked", "1.0.0")] if 'name = "forked"' in text else []
                vulns = [v for v in vulns if v["advisory"]["id"] not in applied]
                return (1 if vulns else 0), report(vulns, {}, applied), ""
            vulns, warnings = self.fixtures[text.splitlines()[0][2:]]
            vulns = [v for v in vulns if v["advisory"]["id"] not in applied]
            warnings = {k: [w for w in ws if not (w["advisory"] and w["advisory"]["id"] in applied)]
                        for k, ws in warnings.items()}
            return (1 if vulns else 0), report(vulns, warnings, applied), self.stderr

    class FakePub:
        def read_packages(self, path):
            return {"http": open(path, encoding="utf-8").read().strip()}

        def fetch_checked(self, fetch):
            return fetch() or None

        def findings(self, packages, advisories):
            return [("http", packages["http"], g) for g, bad in advisories if packages["http"] == bad]

    class FakeMaven:
        """Each fixture lockfile line is `module version`; `hits` is GitHub's answer."""
        class NoVerdict(Exception):
            pass

        hits = {("m:affected", "1.0"): [("GHSA-m", "1.1")], ("m:affected", "1.0.1"): [("GHSA-m", "1.1")]}

        def __init__(self, verdict=True):
            self.verdict, self.asked = verdict, []

        def read_lockfile(self, path):
            return {tuple(ln.split()) for ln in open(path, encoding="utf-8").read().splitlines()}

        def judge(self, modules):
            self.asked.append(set(modules))
            if not self.verdict:
                raise self.NoVerdict("the advisory database refused a query (HTTP 429)")
            return {m: self.hits[m] for m in modules if m in self.hits}

    class FakeSwift:
        """check_swift_packages over fixture trees: each Package.resolved's text names its verdict."""
        Unjudgeable = type("Unjudgeable", (Exception,), {})

        def __init__(self, answers=True):
            self.answers = answers

        def fetch_checked(self):
            return [{"ghsa_id": "GHSA-s"}] if self.answers else None

        def judge(self, tree, rels, advisories):
            pkg = "github.com/timoliver/tocropviewcontroller"
            if not all(os.path.exists(os.path.join(tree, r)) for r in rels):
                raise self.Unjudgeable("a Package.resolved is missing")
            states = {open(os.path.join(tree, r), encoding="utf-8").read().strip() for r in rels}
            state = states.pop()
            if states or state == "unjudgeable":
                raise self.Unjudgeable("pinned to no released version")
            return {"clean": [], "advisory": [("swift", advisories[0]["ghsa_id"], pkg, "3.3.0", "reviewed")],
                    "behind": [("swift-upstream", "behind-upstream", pkg, "3.2.0", "3.3.0 is the newest")],
                    "behind-further": [("swift-upstream", "behind-upstream", pkg, "3.1.0", "3.4.0 is the newest")]}[state]

    today = date(2026, 12, 20)
    GIT_FORK = '\n[[package]]\nname = "forked"\nversion = "1.0.0"\nsource = "git+https://example.invalid/f?rev=1#1"\n'
    OTHER_SOURCE = '\n[[package]]\nname = "elsewhere"\nversion = "1.0.0"\nsource = "sparse+https://example.invalid/index/"\n'

    H3, H2, HB = "3" * 40, "2" * 40, "b" * 40
    RELEASES = {"current_release": {"stable": H3, "beta": HB},
                "releases": [{"channel": "stable", "version": "3.50.3", "hash": H3},
                             {"channel": "beta", "version": "3.51.0-0.1.pre", "hash": HB},
                             {"channel": "stable", "version": "3.50.2", "hash": H2}]}

    def tree(root, cargo, pub="1.0.0", ignores=(), vendored=True, policy="", review="2027-01-15",
             flutter=("3.50.3", H3), declined=(), swift=None, swift_project=None, maven="m:clean 2.0"):
        for rel in CARGO_LOCKFILES:
            os.makedirs(os.path.dirname(os.path.join(root, rel)), exist_ok=True)
            with open(os.path.join(root, rel), "w", encoding="utf-8") as fh:
                name = cargo.get(rel, "clean")
                fh.write(f"# {name}\nversion = 4\n" + (GIT_FORK if name == "gitvuln" else "")
                         + (OTHER_SOURCE if name == "othersource" else ""))
        for rel in PUB_LOCKFILES:
            os.makedirs(os.path.dirname(os.path.join(root, rel)), exist_ok=True)
            with open(os.path.join(root, rel), "w", encoding="utf-8") as fh:
                fh.write(pub + "\n")
        os.makedirs(os.path.join(root, POLICY_DIR, ".cargo"), exist_ok=True)
        with open(os.path.join(root, AUDIT_TOML), "w", encoding="utf-8") as fh:
            fh.write("# policy\n[advisories]\nignore = [\n" + "".join(f'  "{i}",  # why\n' for i in ignores) + "]\n" + policy)
        if review is not None:
            with open(os.path.join(root, AUDIT_TOML), encoding="utf-8") as fh:
                text = fh.read()
            for i in ignores[:1]:  # one block above the first id covers the ids under it
                text = text.replace(f'  "{i}"', f"  # why\n  # review-by: {review}\n  \"{i}\"", 1)
            with open(os.path.join(root, AUDIT_TOML), "w", encoding="utf-8") as fh:
                fh.write(text)
        if vendored:
            os.makedirs(os.path.join(root, "third_party", "pkg"), exist_ok=True)
        if maven is not None:
            os.makedirs(os.path.dirname(os.path.join(root, MAVEN_LOCKFILES[0])), exist_ok=True)
            with open(os.path.join(root, MAVEN_LOCKFILES[0]), "w", encoding="utf-8") as fh:
                fh.write(maven + "\n")
        for rel, state in zip(SWIFT_RESOLVED, (swift, swift_project or swift)) if swift else ():
            if state != "missing":
                os.makedirs(os.path.dirname(os.path.join(root, rel)), exist_ok=True)
                with open(os.path.join(root, rel), "w", encoding="utf-8") as fh:
                    fh.write(state + "\n")
        if flutter:
            os.makedirs(os.path.join(root, os.path.dirname(FLUTTER_PIN)), exist_ok=True)
            with open(os.path.join(root, FLUTTER_PIN), "w", encoding="utf-8") as fh:
                fh.write(f"# pin\n\nHAVEN_FLUTTER_VERSION={flutter[0]}\nHAVEN_FLUTTER_REVISION={flutter[1]}\n"
                         + "".join(f"\n# why\n" + (f"# review-by: {due}\n" if due else "")
                                   + f"HAVEN_FLUTTER_DECLINED={v}\n" for v, due in declined))

    fixtures = {
        "clean": ([], {}),
        "vuln": ([vuln("RUSTSEC-2026-0001", "a", "1.0.0")], {}),
        "vuln-bumped": ([vuln("RUSTSEC-2026-0001", "a", "1.0.1")], {}),
        "warn": ([], {"unmaintained": [warn("unmaintained", "RUSTSEC-2026-0002", "b", "0.1.0")],
                      "unsound": [warn("unsound", "RUSTSEC-2026-0003", "c", "2.0.0")]}),
        "yanked": ([], {"yanked": [warn("yanked", None, "d", "0.3.1")]}),
        "yanked-other": ([], {"yanked": [warn("yanked", None, "d", "0.3.3")]}),
        "gitvuln": ([], {}),
        "othersource": ([], {}),
    }

    def vend_ok(roots):
        return 0, "".join(f"ok {r} pkg 1.0.0 is the latest release\n" for r in roots), ""

    def run_tree(mode, head_spec, base_spec=None, cargo=None, vendored_run=vend_ok, advisories=(("GHSA-p", "9.9.9"),),
                 update=None, when=today, releases=RELEASES, flutter_fetch=None, swift=None, maven=None):
        with tempfile.TemporaryDirectory() as d:
            head = os.path.join(d, "head")
            tree(head, **head_spec)
            trees = [head]
            if base_spec is not None:
                base = os.path.join(d, "base")
                tree(base, **base_spec)
                trees.append(base)
            fake = cargo or FakeCargo(fixtures)
            try:
                result = audit(trees, fake, lambda: list(advisories), vendored_run, FakePub(), when, update,
                               flutter_fetch or (lambda: releases), swift or FakeSwift(), maven or FakeMaven())
            except CannotVouch:
                return 2, fake
            found = result[head]
            if mode == "full":
                return (1 if found else 0), fake
            before = {key(f) for f in result[trees[1]]}
            return (1 if any(key(f) not in before for f in found) else 0), fake

    print("dependency_audit.py --self-test")
    expect("a clean tree passes", run_tree("full", {"cargo": {}})[0], 0)
    expect("a vulnerability in any lockfile fails", run_tree("full", {"cargo": {"tooling/soak/Cargo.lock": "vuln"}})[0], 1)
    expect("an unmaintained or unsound warning fails", run_tree("full", {"cargo": {"haven/rust_builder/Cargo.lock": "warn"}})[0], 1)
    expect("a yanked crate fails", run_tree("full", {"cargo": {"haven-core/Cargo.lock": "yanked"}})[0], 1)
    expect("a reviewed ignore silences its advisory",
           run_tree("full", {"cargo": {"haven-core/Cargo.lock": "vuln"}, "ignores": ["RUSTSEC-2026-0001"]})[0], 0)
    expect("an ignore that matches nothing fails",
           run_tree("full", {"cargo": {}, "ignores": ["RUSTSEC-2026-0001"]})[0], 1)
    expect("an ignore matched in any one lockfile is live",
           run_tree("full", {"cargo": {"tooling/logscan/Cargo.lock": "warn"},
                             "ignores": ["RUSTSEC-2026-0002", "RUSTSEC-2026-0003"]})[0], 0)
    expect("an id named only as an alias or related id keeps an ignore stale",
           run_tree("full", {"cargo": {"haven-core/Cargo.lock": "vuln"}, "ignores": ["RUSTSEC-2099-0001"]})[0], 1)
    expect("a pub advisory fails", run_tree("full", {"cargo": {}, "pub": "9.9.9"})[0], 1)
    expect("a vendored package behind upstream fails",
           run_tree("full", {"cargo": {}}, vendored_run=lambda roots: (
               1, "".join(f"FAIL {r} pkg: vendored 1.0.0, pub.dev's latest is 1.1.0 — upgrade\n" for r in roots), ""))[0], 1)

    expect("a change that brings nothing passes over the base's findings",
           run_tree("change", {"cargo": {"haven-core/Cargo.lock": "warn"}, "pub": "9.9.9"},
                    {"cargo": {"haven-core/Cargo.lock": "warn"}, "pub": "9.9.9"})[0], 0)
    expect("a change that brings an advisory fails",
           run_tree("change", {"cargo": {"haven-core/Cargo.lock": "vuln"}}, {"cargo": {}})[0], 1)
    expect("a bump inside an advisory's range is not a new finding",
           run_tree("change", {"cargo": {"haven-core/Cargo.lock": "vuln-bumped"}},
                    {"cargo": {"haven-core/Cargo.lock": "vuln"}})[0], 0)
    expect("a move to another yanked version is a new finding",
           run_tree("change", {"cargo": {"haven-core/Cargo.lock": "yanked-other"}},
                    {"cargo": {"haven-core/Cargo.lock": "yanked"}})[0], 1)
    expect("the same advisory reaching another lockfile is a new finding",
           run_tree("change", {"cargo": {"haven-core/Cargo.lock": "vuln", "tooling/soak/Cargo.lock": "vuln"}},
                    {"cargo": {"haven-core/Cargo.lock": "vuln"}})[0], 1)
    expect("an ignore a change makes stale is a new finding",
           run_tree("change", {"cargo": {}, "ignores": ["RUSTSEC-2026-0001"]},
                    {"cargo": {"haven-core/Cargo.lock": "vuln"}, "ignores": ["RUSTSEC-2026-0001"]})[0], 1)
    expect("a vendored package a change adds behind upstream is a new finding",
           run_tree("change", {"cargo": {}}, {"cargo": {}, "vendored": False}, vendored_run=lambda roots: (
               1, f"FAIL {roots[0]} pkg: vendored 1.0.0, pub.dev's latest is 1.1.0 — upgrade\n"
                  f"skip {roots[1]} pkg: not vendored in this tree\n", ""))[0], 1)

    rc, fake = run_tree("full", {"cargo": {}}, cargo=FakeCargo(fixtures, stderr="error: couldn't check if the package is yanked: x\n"))
    expect("any stderr from the offline pass is cannot-vouch", rc, 2)
    _, fake = run_tree("change", {"cargo": {}}, {"cargo": {}})
    expect("every lockfile of both trees is fetched before any is read offline", fake.offline_before_warm, False)
    expect("a canary cargo-audit does not report is cannot-vouch",
           run_tree("full", {"cargo": {}}, cargo=FakeCargo(fixtures, canary=False))[0], 2)
    expect("an audit.toml that turns off the yanked check is cannot-vouch",
           run_tree("full", {"cargo": {"haven-core/Cargo.lock": "yanked"}, "policy": "[yanked]\nenabled = false\n"})[0], 2)
    expect("an audit.toml that narrows the informational warnings is cannot-vouch",
           run_tree("full", {"cargo": {"haven-core/Cargo.lock": "warn"},
                             "policy": "informational_warnings = []\n"})[0], 2)

    class Narrowed(FakeCargo):
        def __call__(self, lock, cwd, fetch, yanked=True):
            rc, out, err = super().__call__(lock, cwd, fetch, yanked)
            if not fetch and out:
                r = json.loads(out)
                r["settings"]["informational_warnings"] = ["notice"]
                out = json.dumps(r)
            return rc, out, err
    expect("a report run with narrowed settings is cannot-vouch",
           run_tree("full", {"cargo": {}}, cargo=Narrowed(fixtures))[0], 2)

    class WrongPolicy(FakeCargo):
        def __call__(self, lock, cwd, fetch, yanked=True):
            rc, out, err = super().__call__(lock, cwd, fetch, yanked)
            if not fetch and out:
                r = json.loads(out)
                r["settings"]["ignore"] = ["RUSTSEC-2026-0009"]
                out = json.dumps(r)
            return rc, out, err
    expect("a report filtered through another ignore list is cannot-vouch",
           run_tree("full", {"cargo": {}}, cargo=WrongPolicy(fixtures))[0], 2)

    class Garbage(FakeCargo):
        def __call__(self, lock, cwd, fetch, yanked=True):
            return (0, "", "") if fetch else (0, "not json", "")
    expect("a report that is not cargo-audit JSON is cannot-vouch", run_tree("full", {"cargo": {}}, cargo=Garbage(fixtures))[0], 2)
    expect("an unreadable pub database is cannot-vouch", run_tree("full", {"cargo": {}}, advisories=())[0], 2)
    expect("a vendored verdict whose code and lines disagree is cannot-vouch",
           run_tree("full", {"cargo": {}}, vendored_run=lambda roots: (1, "", ""))[0], 2)

    with tempfile.TemporaryDirectory() as d:
        with open(os.path.join(d, "audit.toml"), "w", encoding="utf-8") as fh:
            fh.write('[advisories]\nignore = ["RUSTSEC-2026-73"]\n')
        os.makedirs(os.path.join(d, POLICY_DIR, ".cargo"))
        os.replace(os.path.join(d, "audit.toml"), os.path.join(d, AUDIT_TOML))
        try:
            ignore_ids(d)
            got = "accepted"
        except CannotVouch:
            got = "refused"
        expect("a malformed ignore id is refused", got, "refused")

    try:
        require_complete({"a/Cargo.lock", *CARGO_LOCKFILES}, set(PUB_LOCKFILES), set(SWIFT_RESOLVED))
        got = "accepted"
    except CannotVouch:
        got = "refused"
    expect("a tracked lockfile the audit does not list is refused", got, "refused")
    try:
        require_complete(set(CARGO_LOCKFILES), set(PUB_LOCKFILES), set(SWIFT_RESOLVED),
                         {*MAVEN_LOCKFILES, "third_party/geolocator_android/android/gradle.lockfile"})
        got = "accepted"
    except CannotVouch:
        got = "refused"
    expect("a tracked Gradle lockfile the audit does not list is refused", got, "refused")

    def missing_tool(lock, cwd, fetch, yanked=True):
        raise FileNotFoundError("cargo")
    with tempfile.TemporaryDirectory() as d:
        tree(d, {})
        with open(os.devnull, "w", encoding="utf-8") as quiet:
            saved, sys.stdout = sys.stdout, quiet
            try:
                rc = main(["full"], cargo_run=missing_tool, vendored_run=vend_ok, pub=FakePub(),
                          pub_fetch=lambda: [("GHSA-p", "9.9.9")], head=d, today=today,
                          flutter_fetch=lambda: RELEASES, swift=FakeSwift(), maven=FakeMaven())
            finally:
                sys.stdout = saved
        expect("an audit that stops on an unexpected error is cannot-vouch", rc, 2)

    vulned = {"cargo": {"haven-core/Cargo.lock": "vuln"}, "ignores": ["RUSTSEC-2026-0001"]}
    expect("an ignore with no review-by date is cannot-vouch", run_tree("full", {**vulned, "review": None})[0], 2)
    expect("a review-by beyond the window is cannot-vouch", run_tree("full", {**vulned, "review": "2027-03-21"})[0], 2)
    expect("a review-by at the window's end is accepted", run_tree("full", {**vulned, "review": "2027-03-20"})[0], 0)
    expect("an ignore past its review date fails", run_tree("full", {**vulned, "review": "2026-12-19"})[0], 1)
    expect("a review due in the base too is not a new finding",
           run_tree("change", {**vulned, "review": "2026-12-19"}, {**vulned, "review": "2026-12-19"})[0], 0)
    expect("a base with no review dates is still judged", run_tree("change", vulned, {**vulned, "review": None})[0], 0)
    expect("an id under another ignore shares that ignore's review date",
           run_tree("full", {"cargo": {"haven-core/Cargo.lock": "warn"},
                             "ignores": ["RUSTSEC-2026-0002", "RUSTSEC-2026-0003"]})[0], 0)

    def updated_to(text):
        def update(tree, rels, dest):
            locks = {}
            for rel in rels:
                locks[rel] = os.path.join(dest, rel.replace("/", "_"))
                with open(locks[rel], "w", encoding="utf-8") as fh:
                    fh.write(f"# {text}\nversion = 4\n" + (GIT_FORK if text == "gitvuln" else ""))
            return locks
        return update
    expect("an ignored advisory a compatible update clears fails",
           run_tree("full", vulned, update=updated_to("clean"))[0], 1)
    expect("one the update leaves in place passes", run_tree("full", vulned, update=updated_to("vuln-bumped"))[0], 0)

    with tempfile.TemporaryDirectory() as d:
        verdicts = []
        for text in (f"{EXCEPTIONS_LINE}: RUSTSEC-2026-0001 (a), RUSTSEC-2026-0002 (b)\n",
                     f"{EXCEPTIONS_LINE}: RUSTSEC-2026-0001 (a)\n"):
            with open(os.path.join(d, "CLAUDE.md"), "w", encoding="utf-8") as fh:
                fh.write("# CLAUDE.md\n\n" + text)
            try:
                require_documented(d, ["RUSTSEC-2026-0001", "RUSTSEC-2026-0002"])
                verdicts.append("accepted")
            except CannotVouch:
                verdicts.append("refused")
        expect("CLAUDE.md naming every ignore is accepted", verdicts[0], "accepted")
        expect("CLAUDE.md missing an ignore is refused", verdicts[1], "refused")

    gradle_ok = {
        APP_GRADLE: ("// gradle.lockfile: scripts/ci/gradle_lock.sh rewrites it with --write-locks\n"
                     "dependencyLocking {\n    lockMode = LockMode.STRICT\n"
                     '    ignoredDependencies.add("io.flutter:*")\n}\n'
                     'configurations.matching { it.name == "releaseRuntimeClasspath" }.configureEach {\n'
                     "    resolutionStrategy.activateDependencyLocking()\n}\n"),
        "haven/android/build.gradle.kts": "allprojects { repositories { google() } }\n",
        "haven/android/settings.gradle.kts": 'include(":app")\n',
        "third_party/geolocator_android/android/build.gradle": "android { namespace 'com.baseflow.geolocator' }\n",
        "haven/rust_builder/android/build.gradle": "apply from: '../cargokit/gradle/plugin.gradle'\n",
        "haven/rust_builder/cargokit/gradle/plugin.gradle": "class CargoKitPlugin implements Plugin<Project> { }\n",
        BUILD_RELEASE: ('# never --write-locks: the release builds from the committed lockfile\n'
                        'cp "${REPO_ROOT}/scripts/ci/maven-central-fallback.init.gradle.kts" "${init_d}/f.init.gradle.kts"\n'
                        'bash "${REPO_ROOT}/scripts/ci/build_apk_with_retry.sh" --provision-only \\\n'
                        '  || fail "no NDK" 4\nflutter build "${build_args[@]}" --release\n'),
        "scripts/ci/maven-central-fallback.init.gradle.kts": "settingsEvaluated { }\n",
        BUILD_APK: ('if [[ "$1" == "--provision-only" && $# -eq 1 ]]; then\n  provision_sdk\n  exit $?\nfi\n'
                    "build_with_retry ./gradlew havenResolveAll --write-locks\n"),
    }

    def pinned_verdict(cargokit, runner, release, gate=None, files=None):
        with tempfile.TemporaryDirectory() as d:
            for rel, body in ((CARGOKIT_YAML, cargokit), (BUILD_TOOL_RUNNER, runner), (RELEASE_WORKFLOW, release),
                              (LAUNCH_GATE_IOS, release if gate is None else gate),
                              *{**gradle_ok, **(files or {})}.items()):
                os.makedirs(os.path.dirname(os.path.join(d, rel)), exist_ok=True)
                with open(os.path.join(d, rel), "w", encoding="utf-8") as fh:
                    fh.write(body)
            try:
                require_pinned_builds(d)
                return "accepted"
            except CannotVouch:
                return "refused"

    locked = "cargo:\n" + "".join(f"  {c}:\n    extra_flags:\n      - --locked\n      - --config\n"
                                   for c in ("debug", "profile", "release"))
    runner = '  (cd build_tool && "$DART" pub get --enforce-lockfile --no-precompile)\n'
    release = "      - run: flutter pub get --enforce-lockfile\n      - run: flutter pub get --enforce-lockfile\n"
    expect("a build pinned to the audited lockfiles is accepted", pinned_verdict(locked, runner, release), "accepted")
    expect("a cargokit configuration without --locked is refused",
           pinned_verdict(locked.replace("  release:\n    extra_flags:\n      - --locked\n",
                                         "  release:\n    extra_flags:\n"), runner, release), "refused")
    expect("a build tool resolved without its lockfile is refused",
           pinned_verdict(locked, runner + '"$DART" pub get --no-precompile\n', release), "refused")
    expect("a release pub get without --enforce-lockfile is refused",
           pinned_verdict(locked, runner, release + "      - run: flutter pub get\n"), "refused")
    expect("the iOS launch gate's pub get without --enforce-lockfile is refused",
           pinned_verdict(locked, runner, release, "        run: flutter pub get\n"), "refused")
    expect("an iOS launch gate with no pub get is refused", pinned_verdict(locked, runner, release, ""), "refused")

    def gradle_verdict(rel, old, new):
        assert old in gradle_ok[rel]
        return pinned_verdict(locked, runner, release, files={rel: gradle_ok[rel].replace(old, new)})
    for label, rel, old, new in (
            ("a lenient lock", APP_GRADLE, "LockMode.STRICT", "LockMode.LENIENT"),
            ("a second lockMode", APP_GRADLE, "}\nconfigurations", "}\ndependencyLocking.lockMode.set(LockMode.DEFAULT)\n"
                                                                    "configurations"),
            ("a lockMode set from the root build file", "haven/android/build.gradle.kts", "google() }",
             "google() }; dependencyLocking { lockMode = LockMode.STRICT }"),
            ("locking another configuration than releaseRuntimeClasspath", APP_GRADLE,
             '"releaseRuntimeClasspath"', '"debugRuntimeClasspath"'),
            ("a module beside the engine left out of the lockfile", APP_GRADLE, '"io.flutter:*")',
             '"io.flutter:*")\n    ignoredDependencies.add("androidx.*:*")'),
            ("a lockfile moved elsewhere", APP_GRADLE, "lockMode = LockMode.STRICT",
             'lockMode = LockMode.STRICT\n    lockFile = file("elsewhere.lockfile")'),
            ("locking turned off in the root build file", "haven/android/build.gradle.kts", "google() }",
             "google() }; configurations.all { resolutionStrategy.deactivateDependencyLocking() }"),
            ("a release build that rewrites the lockfile", BUILD_RELEASE, "--release", "--release --write-locks"),
            ("an init script the release installs that rewrites it", "scripts/ci/maven-central-fallback.init.gradle.kts",
             "{ }", "{ gradle.startParameter.isWriteDependencyLocks = true }"),
            ("a release build through another mode of build_apk_with_retry.sh", BUILD_RELEASE, "--provision-only",
             "arm64"),
            ("the release path of build_apk_with_retry.sh rewriting it", BUILD_APK, "provision_sdk",
             "./gradlew --update-locks 'x:*'"),
            ("a build_apk_with_retry.sh with no --provision-only branch", BUILD_APK, '"--provision-only"',
             '"--provision"'),
            ("another module left out through the getter", APP_GRADLE, '"io.flutter:*")\n}',
             '"io.flutter:*")\n}\ndependencyLocking.getIgnoredDependencies().add("com.google.guava:*")'),
            ("a module left out from the root build file", "haven/android/build.gradle.kts", "google() }",
             'google() }\nallprojects { dependencyLocking { ignoredDependencies.add("com.google.guava:*") } }'),
            ("a lenient lock set through the getter", APP_GRADLE, "configurations.matching",
             "dependencyLocking.getLockMode().set(LockMode.LENIENT)\nconfigurations.matching"),
            ("a lenient lock set from the settings file after evaluation", "haven/android/settings.gradle.kts",
             'include(":app")', 'include(":app")\ngradle.allprojects { afterEvaluate { '
                                'dependencyLocking.getLockMode().set(LockMode.LENIENT) } }'),
            ("a module left out from a plugin's build file", "third_party/geolocator_android/android/build.gradle",
             "}\n", '}\nrootProject.allprojects { dependencyLocking { ignoredDependencies.add("androidx.*:*") } }\n'),
            ("locking changed from cargokit's plugin script", "haven/rust_builder/cargokit/gradle/plugin.gradle",
             "{ }", "{ void apply(Project p) { p.rootProject.allprojects { dependencyLocking.lockMode = "
                    "LockMode.LENIENT } } }")):
        expect(f"{label} is refused", gradle_verdict(rel, old, new), "refused")
    expect("a build with no locking block is refused",
           gradle_verdict(APP_GRADLE, gradle_ok[APP_GRADLE][gradle_ok[APP_GRADLE].index("dependencyLocking"):
                                                            gradle_ok[APP_GRADLE].index("configurations")], ""),
           "refused")
    expect("a build that activates locking on no configuration is refused",
           gradle_verdict(APP_GRADLE, gradle_ok[APP_GRADLE][gradle_ok[APP_GRADLE].index("configurations"):], ""),
           "refused")
    expect("a generated file under a build directory is not read as a build file",
           pinned_verdict(locked, runner, release, files={"haven/build/generated/x.gradle": "dependencyLocking { }\n",
                                                    "haven/android/.gradle/y.gradle.kts": "lockMode = x\n"}),
           "accepted")
    expect("a release workflow that rewrites the lockfile is refused",
           pinned_verdict(locked, runner, release + "      - run: ./gradlew assembleRelease --write-locks\n"), "refused")

    gitvulned = {"cargo": {"haven/rust_builder/Cargo.lock": "gitvuln"}, "ignores": ["RUSTSEC-2026-0004"]}
    expect("an advisory against a git-sourced crate fails",
           run_tree("full", {"cargo": {"haven/rust_builder/Cargo.lock": "gitvuln"}})[0], 1)
    expect("an ignore matched only by a git-sourced crate silences it and is live", run_tree("full", gitvulned)[0], 0)
    expect("a compatible update does not lift an ignore a git-sourced crate still needs",
           run_tree("full", gitvulned, update=updated_to("gitvuln"))[0], 0)
    expect("a git-sourced advisory the base has too is not a new finding",
           run_tree("change", {"cargo": {"tooling/soak/Cargo.lock": "gitvuln"}},
                    {"cargo": {"tooling/soak/Cargo.lock": "gitvuln"}})[0], 0)
    expect("a change that brings a git-sourced advisory fails",
           run_tree("change", {"cargo": {"tooling/soak/Cargo.lock": "gitvuln"}}, {"cargo": {}})[0], 1)
    expect("a package from a source no audit judges cannot be vouched for",
           run_tree("full", {"cargo": {"haven/rust_builder/Cargo.lock": "othersource"}})[0], 2)
    behind = {"cargo": {}, "flutter": ("3.50.2", H2)}
    expect("a Flutter pin at the current stable release passes", run_tree("full", {"cargo": {}})[0], 0)
    expect("a Flutter pin behind the current stable release fails", run_tree("full", behind)[0], 1)
    expect("a pin the base has behind too is not a new finding", run_tree("change", behind, behind)[0], 0)
    expect("a change that moves the pin behind stable fails", run_tree("change", behind, {"cargo": {}})[0], 1)
    expect("a base with no pin is judged as having no finding",
           run_tree("change", {"cargo": {}}, {"cargo": {}, "flutter": None})[0], 0)
    expect("a tree with no pin is cannot-vouch", run_tree("full", {"cargo": {}, "flutter": None})[0], 2)
    expect("a pin at a revision Flutter did not release it at is cannot-vouch",
           run_tree("full", {"cargo": {}, "flutter": ("3.50.3", H2)})[0], 2)
    expect("a beta pin is cannot-vouch", run_tree("full", {"cargo": {}, "flutter": ("3.51.0-0.1.pre", HB)})[0], 2)
    expect("a release list without its current stable release is cannot-vouch",
           run_tree("full", {"cargo": {}}, releases={**RELEASES, "current_release": {"stable": "f" * 40}})[0], 2)

    def unreachable():
        raise OSError("down")
    expect("an unreachable release list is cannot-vouch", run_tree("full", {"cargo": {}}, flutter_fetch=unreachable)[0], 2)
    expect("a declined current release silences the pin behind it",
           run_tree("full", {**behind, "declined": [("3.50.3", "2027-01-15")]})[0], 0)
    expect("a declined release that is not the current one fails",
           run_tree("full", {"cargo": {}, "declined": [("3.50.4", "2027-01-15")]})[0], 1)
    expect("a declined release past its review date fails",
           run_tree("full", {**behind, "declined": [("3.50.3", "2026-12-19")]})[0], 1)
    expect("a declined release with no review-by is cannot-vouch",
           run_tree("full", {**behind, "declined": [("3.50.3", None)]})[0], 2)
    expect("a declined release reviewed beyond the window is cannot-vouch",
           run_tree("full", {**behind, "declined": [("3.50.3", "2027-03-21")]})[0], 2)

    with tempfile.TemporaryDirectory() as d:
        verdicts = []
        for text in (f"{EXCEPTIONS_LINE}: RUSTSEC-2026-0001 (a); Flutter 3.50.4 (b)\n",
                     f"{EXCEPTIONS_LINE}: RUSTSEC-2026-0001 (a)\n"):
            with open(os.path.join(d, "CLAUDE.md"), "w", encoding="utf-8") as fh:
                fh.write("# CLAUDE.md\n\n" + text)
            try:
                require_documented(d, ["RUSTSEC-2026-0001"], {"3.50.4": (None, "")})
                verdicts.append("accepted")
            except CannotVouch:
                verdicts.append("refused")
        expect("CLAUDE.md naming every declined Flutter release is accepted", verdicts[0], "accepted")
        expect("CLAUDE.md missing a declined Flutter release is refused", verdicts[1], "refused")
    affected = {"cargo": {}, "maven": "m:affected 1.0"}
    expect("a Maven advisory fails", run_tree("full", affected)[0], 1)
    expect("a Maven finding the base has too is not a new finding", run_tree("change", affected, affected)[0], 0)
    expect("a bump inside the Maven advisory's range is not a new finding",
           run_tree("change", {"cargo": {}, "maven": "m:affected 1.0.1"}, affected)[0], 0)
    expect("a change that brings a Maven advisory fails", run_tree("change", affected, {"cargo": {}})[0], 1)
    expect("a base with no Gradle lockfile is judged as having no Maven finding",
           run_tree("change", {"cargo": {}}, {"cargo": {}, "maven": None})[0], 0)
    expect("a tree with no Gradle lockfile is cannot-vouch", run_tree("full", {"cargo": {}, "maven": None})[0], 2)
    expect("a Maven judgement the database could not give is cannot-vouch",
           run_tree("full", {"cargo": {}}, maven=FakeMaven(verdict=False))[0], 2)
    with tempfile.TemporaryDirectory() as d:
        repo, base = os.path.join(d, "repo"), os.path.join(d, "base")
        tree(repo, {})
        os.makedirs(base)
        git = ["git", "-C", repo, "-c", "user.name=t", "-c", "user.email=t@invalid", "-c", "commit.gpgsign=false"]
        for cmd in (["init", "-q"], ["add", "-A"], ["commit", "-q", "-m", "base"]):
            subprocess.run(git + cmd, capture_output=True, check=True)
        base_tree("HEAD", base, repo)
        expect("the base tree holds the Gradle lockfile, so its Maven findings are the base's",
               os.path.exists(os.path.join(base, MAVEN_LOCKFILES[0])), True)
    fake_maven = FakeMaven()
    run_tree("change", affected, {"cargo": {}, "maven": "m:clean 2.0"}, maven=fake_maven)
    expect("every Maven module of both trees is judged in one set of answers",
           fake_maven.asked, [{("m:affected", "1.0"), ("m:clean", "2.0")}])
    expect("a Swift advisory against a pinned package fails", run_tree("full", {"cargo": {}, "swift": "advisory"})[0], 1)
    expect("a pinned Swift package behind upstream fails", run_tree("full", {"cargo": {}, "swift": "behind"})[0], 1)
    expect("a Swift package the base has behind upstream too is not a new finding",
           run_tree("change", {"cargo": {}, "swift": "behind-further"}, {"cargo": {}, "swift": "behind"})[0], 0)
    expect("a change that brings a Swift advisory fails",
           run_tree("change", {"cargo": {}, "swift": "advisory"}, {"cargo": {}, "swift": "clean"})[0], 1)
    expect("a change that adds a Package.resolved behind upstream fails",
           run_tree("change", {"cargo": {}, "swift": "behind"}, {"cargo": {}})[0], 1)
    expect("a Swift pin that cannot be judged is cannot-vouch",
           run_tree("full", {"cargo": {}, "swift": "unjudgeable"})[0], 2)
    expect("a base Swift pin that cannot be judged is judged as having no finding",
           run_tree("change", {"cargo": {}, "swift": "clean"}, {"cargo": {}, "swift": "unjudgeable"})[0], 0)
    expect("an unreadable Swift advisory database is cannot-vouch",
           run_tree("full", {"cargo": {}}, swift=FakeSwift(answers=False))[0], 2)
    try:
        require_complete(set(CARGO_LOCKFILES), set(PUB_LOCKFILES), {"haven/ios/Other.xcworkspace/Package.resolved"})
        got = "accepted"
    except CannotVouch:
        got = "refused"
    expect("a tracked Package.resolved the audit does not list is refused", got, "refused")

    with tempfile.TemporaryDirectory() as d:
        repo, dest = os.path.join(d, "repo"), os.path.join(d, "base")
        os.makedirs(dest)
        tree(repo, {}, swift="clean")
        git = ["git", "-C", repo, "-c", "user.name=t", "-c", "user.email=t@t.invalid", "-c", "commit.gpgsign=false"]
        for cmd in (["init", "-q"], ["add", "-A"], ["commit", "-q", "-m", "t"]):
            subprocess.run(git + cmd, check=True, capture_output=True)
        base_tree("HEAD", dest, repo)
        expect("the base a change is judged against holds its Package.resolved",
               all(os.path.exists(os.path.join(dest, r)) for r in SWIFT_RESOLVED), True)
    with tempfile.TemporaryDirectory() as d:
        tree(d, {}, swift="advisory")
        found = [f for f in audit([d], FakeCargo(fixtures), lambda: [("GHSA-p", "9.9.9")], vend_ok, FakePub(), today,
                                  flutter_fetch=lambda: RELEASES, swift=FakeSwift(), maven=FakeMaven())[d]
                 if f["check"] == "swift"]
        expect("the two Package.resolved files are judged once, named by the workspace's",
               [f["scope"] for f in found], [SWIFT_RESOLVED[0]])
    expect("a tree holding only the workspace's Package.resolved is cannot-vouch",
           run_tree("full", {"cargo": {}, "swift": "clean", "swift_project": "missing"})[0], 2)
    expect("a tree holding only the project's Package.resolved is cannot-vouch",
           run_tree("full", {"cargo": {}, "swift": "missing", "swift_project": "clean"})[0], 2)
    expect("Package.resolved files that disagree are cannot-vouch",
           run_tree("full", {"cargo": {}, "swift": "clean", "swift_project": "behind"})[0], 2)
    try:
        require_complete(set(CARGO_LOCKFILES), set(PUB_LOCKFILES), set(SWIFT_RESOLVED[:1]))
        got = "accepted"
    except CannotVouch:
        got = "refused"
    expect("a tree tracking one Package.resolved of the two is refused", got, "refused")
    expect("every case ran", checked, SELF_TEST_CASES - 1)
    print("self-test: all cases passed" if fails == 0 else f"self-test: {fails} case(s) failed")
    return 1 if fails else 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--self-test"]:
        sys.exit(self_test())
    sys.exit(main(sys.argv[1:]))
