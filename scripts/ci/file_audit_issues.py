#!/usr/bin/env python3
"""One open issue per finding of the daily dependency audit (owner decision D1).

A pull request is judged only by the findings it brings, so what a new advisory
finds in code already merged is surfaced here instead: every finding in
dependency_audit.py's --out file is kept as one open issue labelled
`dependency-audit` (one per advisory, yanked crate, stale ignore, vendored
package or Swift package behind upstream, listing every lockfile it reaches),
found again by the marker line in its body and rewritten only when what it
lists changes. An issue whose finding the audit no longer reports is closed
with a comment. An audit that could not vouch changes nothing, so a broken run
never closes an issue.

Each reviewed exception (an ignore in haven-core/.cargo/audit.toml, or a Flutter
release scripts/ci/flutter_pin.env declines, which the release honours) is kept
as an open issue of its own too, holding the reason and lift condition written
above it, so it stays in sight until it is deleted.

Usage:
  python3 -I scripts/ci/file_audit_issues.py <findings.json>
      (GH_TOKEN, GITHUB_REPOSITORY; issues: write)
  python3 -I scripts/ci/file_audit_issues.py --self-test

Exit: 0 the open issues match the findings, 2 no verdict to file or an API call failed.
"""

import json
import os
import re
import sys
import urllib.error
import urllib.request

LABEL = "dependency-audit"
MARKER = re.compile(r"<!-- dependency-audit: (.+?) -->")
SELF_TEST_CASES = 23
SWIFT_RESOLVED = "haven/ios/Runner.xcworkspace/xcshareddata/swiftpm/Package.resolved"


def issue_key(f):
    if f["check"] == "cargo" and f["id"] == "yanked":
        return f"yanked {f['package']} {f['version']}"
    if f["check"] == "cargo-ignore":
        return f"stale ignore {f['id']}"
    if f["check"] == "cargo-ignore-review":
        return f"review due {f['id']}"
    if f["check"] == "cargo-ignore-liftable":
        return f"liftable ignore {f['id']}"
    if f["check"] == "vendored":
        return f"vendored {f['package']} behind upstream"
    if f["check"] == "flutter":
        return "flutter behind stable"
    if f["check"] == "swift-upstream":
        return f"swift {f['package']} behind upstream"
    if f["check"] == "flutter-exception":
        return f"stale exception {f['id']}"
    if f["check"] == "flutter-exception-review":
        return f"review due {f['id']}"
    if f["check"] == "maven":
        return f"maven {f['id']}"
    return f["id"]


def link(f):
    if f["id"].startswith("RUSTSEC-"):
        return f"https://rustsec.org/advisories/{f['id']}.html"
    if f["id"].startswith("GHSA-"):
        return f"https://github.com/advisories/{f['id']}"
    return ""


def render(k, group):
    first = group[0]
    what = f" ({first['package']}, {first['detail'].split(':')[0]})" if first["package"] else ""
    rows = "".join(f"| `{f['scope']}` | {f['package'] or '—'} | {f['version'] or '—'} | {f['detail']} |\n"
                   for f in sorted(group, key=lambda f: (f["scope"], f["package"], f["version"])))
    ref = link(first)
    if first["check"] == "flutter":
        how = ("It is resolved by moving `scripts/ci/flutter_pin.env` to the current stable release. Declining "
               "that release instead is a reviewed exception, and is the owner's call.")
    elif first["check"] in ("swift", "swift-upstream"):
        how = (f"It is resolved by moving the pin in `{SWIFT_RESOLVED}`, version and revision, to "
               + ("the newest release the plugin's requirement allows." if first["check"] == "swift-upstream" else
                  "a release the advisory does not reach."))
    elif first["check"] == "maven":
        how = ("It is resolved by moving the module, or the dependency that brings it, to a release the advisory "
               "does not reach and locking it in `haven/android/app/gradle.lockfile`. No reviewed exception exists "
               "for a Maven finding.")
    else:
        how = ("It is resolved by a version the finding does not reach. A reviewed ignore in "
               "`haven-core/.cargo/audit.toml` is for code proven unreachable, and is the owner's call.")
    body = (f"<!-- dependency-audit: {k} -->\n"
            "The daily dependency audit reports this finding. While it stands, "
            "`release-build.yml` refuses every release (owner decision D1, "
            "`docs/CI_RESTRUCTURE_PLAN.md` §7).\n\n"
            "| Where | Package | Version | Finding |\n|---|---|---|---|\n" + rows
            + (f"\nAdvisory: {ref}\n" if ref else "")
            + f"\n{how}\n")
    return f"Dependency audit: {k}{what}", body


def render_exception(e):
    k = f"exception {e['id']}"
    quoted = "\n".join("> " + ln for ln in e["reason"].splitlines())
    if e.get("file") == "scripts/ci/flutter_pin.env":
        body = (f"<!-- dependency-audit: {k} -->\n"
                "`scripts/ci/flutter_pin.env` declines this Flutter release: the pin stays behind it, and the "
                "release honours that (owner decision, 2026-12-20). This issue stays open while the exception "
                "does. The daily audit reports it as a finding when its review date passes or when a newer stable "
                "release replaces it; delete it as soon as its lift condition holds.\n\n"
                f"The reason and lift condition in `flutter_pin.env`:\n\n{quoted}\n")
        return k, f"Audit exception {e['id']}: reviewed, re-review by {e['review_by']}", body
    body = (f"<!-- dependency-audit: {k} -->\n"
            "`haven-core/.cargo/audit.toml` ignores this advisory: a review found it cannot reach Haven, and "
            "the release honours it (owner decision, 2026-12-20). This issue stays open while the ignore does. "
            "The daily audit reports it as a finding when its review date passes, when `cargo update` would "
            "clear it, or when it matches nothing; delete it as soon as its lift condition holds.\n\n"
            f"Advisory: {link(e)}\n\nThe reason and lift condition in `audit.toml`:\n\n{quoted}\n")
    return k, f"Audit exception {e['id']}: reviewed, re-review by {e['review_by']}", body


def api_call(method, path, body=None):
    req = urllib.request.Request(
        "https://api.github.com/" + path, method=method,
        data=None if body is None else json.dumps(body).encode(),
        headers={"Accept": "application/vnd.github+json", "X-GitHub-Api-Version": "2022-11-28",
                 "Authorization": "Bearer " + os.environ["GH_TOKEN"]})
    with urllib.request.urlopen(req, timeout=30) as resp:
        text = resp.read()
    return json.loads(text) if text else None


def open_issues(api, repo):
    issues, page = [], 1
    while True:
        batch = api("GET", f"repos/{repo}/issues?state=open&labels={LABEL}&per_page=100&page={page}")
        issues += [i for i in batch if "pull_request" not in i]
        if len(batch) < 100:
            return issues
        page += 1


def reconcile(path, api, repo):
    try:
        with open(path, encoding="utf-8") as fh:
            result = json.load(fh)
        verdict, found, exceptions = result["verdict"], result["findings"], result["exceptions"]
    except (OSError, ValueError, KeyError) as e:
        print(f"file_audit_issues: no readable audit verdict ({type(e).__name__}); nothing changed", file=sys.stderr)
        return 2
    if verdict not in ("clean", "findings"):
        print("file_audit_issues: the audit could not vouch; nothing changed", file=sys.stderr)
        return 2
    groups = {}
    for f in found:
        groups.setdefault(issue_key(f), []).append(f)
    wanted = {k: render(k, group) for k, group in groups.items()}
    wanted.update((k, (title, body)) for k, title, body in map(render_exception, exceptions))
    try:
        try:
            api("POST", f"repos/{repo}/labels", {"name": LABEL, "color": "b60205",
                                                 "description": "A finding of the daily dependency audit"})
        except urllib.error.HTTPError as e:
            if e.code != 422:  # 422: the label exists
                raise
        existing = {}
        for issue in open_issues(api, repo):
            m = MARKER.search(issue.get("body") or "")
            if m:
                existing[m.group(1)] = issue
        for k, (title, body) in sorted(wanted.items()):
            if k not in existing:
                n = api("POST", f"repos/{repo}/issues", {"title": title, "body": body, "labels": [LABEL]})["number"]
                print(f"opened #{n}: {title}")
            elif existing[k].get("body") != body or existing[k].get("title") != title:
                api("PATCH", f"repos/{repo}/issues/{existing[k]['number']}", {"title": title, "body": body})
                print(f"updated #{existing[k]['number']}: {title}")
        for k, issue in sorted(existing.items()):
            if k not in wanted:
                api("POST", f"repos/{repo}/issues/{issue['number']}/comments",
                    {"body": "The daily dependency audit no longer reports this."})
                api("PATCH", f"repos/{repo}/issues/{issue['number']}", {"state": "closed", "state_reason": "completed"})
                print(f"closed #{issue['number']}: {k}")
    except (urllib.error.URLError, OSError, ValueError, KeyError) as e:
        print(f"file_audit_issues: the issue API failed ({type(e).__name__})", file=sys.stderr)
        return 2
    print(f"file_audit_issues: {len(groups)} finding(s) and {len(exceptions)} exception(s) open as issues")
    return 0


def self_test():
    import tempfile

    fails, checked = 0, 0

    def expect(label, got, want):
        nonlocal fails, checked
        checked += 1
        if got == want:
            print("  ok   " + label)
        else:
            print(f"  FAIL {label}: got {got!r}, want {want!r}")
            fails += 1

    class FakeApi:
        def __init__(self):
            self.issues, self.calls, self.fail = {}, [], False

        def __call__(self, method, path, body=None):
            if self.fail:
                raise urllib.error.URLError("down")
            self.calls.append((method, path))
            if path.endswith("/labels"):
                raise urllib.error.HTTPError(path, 422, "exists", {}, None)
            if method == "GET":
                page = int(path.rsplit("page=", 1)[1])
                rows = [i for i in self.issues.values() if i["state"] == "open"]
                return rows[(page - 1) * 100:page * 100] if page == 1 else []
            if method == "POST" and path.endswith("/issues"):
                n = len(self.issues) + 1
                self.issues[n] = {"number": n, "state": "open", **body}
                return {"number": n}
            n = int(path.split("/issues/")[1].split("/")[0])
            if method == "PATCH":
                self.issues[n].update(body)
            return {}

    def f(check, scope, ident, package="", version="", detail="unsound: t"):
        return {"check": check, "scope": scope, "id": ident, "package": package, "version": version, "detail": detail}

    def run(api, verdict, found, exceptions=()):
        with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False) as fh:
            json.dump({"verdict": verdict, "findings": found, "exceptions": list(exceptions)}, fh)
        try:
            return reconcile(fh.name, api, "o/r")
        finally:
            os.unlink(fh.name)

    def open_keys(api):
        return sorted(MARKER.search(i["body"]).group(1) for i in api.issues.values() if i["state"] == "open")

    print("file_audit_issues.py --self-test")
    a = FakeApi()
    two = [f("cargo", "haven-core/Cargo.lock", "RUSTSEC-2026-0001", "a", "1.0.0"),
           f("cargo", "tooling/soak/Cargo.lock", "RUSTSEC-2026-0001", "a", "1.0.0"),
           f("cargo", "haven-core/Cargo.lock", "yanked", "d", "0.3.1", "yanked")]
    expect("each advisory and yanked crate gets one issue", (run(a, "findings", two), open_keys(a)),
           (0, ["RUSTSEC-2026-0001", "yanked d 0.3.1"]))
    expect("both lockfiles an advisory reaches are listed in its one issue",
           all(s in a.issues[1]["body"] for s in ("haven-core/Cargo.lock", "tooling/soak/Cargo.lock")), True)
    before = len(a.calls)
    expect("a second run with the same findings writes nothing",
           (run(a, "findings", two), [c for c in a.calls[before:] if c[0] != "GET" and not c[1].endswith("/labels")]),
           (0, []))
    expect("an issue is rewritten when what it lists changes",
           (run(a, "findings", two[:1] + two[2:]), "tooling/soak" in a.issues[1]["body"]), (0, False))
    expect("an issue whose finding is gone is closed",
           (run(a, "findings", two[:1]), open_keys(a)), (0, ["RUSTSEC-2026-0001"]))
    a.issues[9] = {"number": 9, "state": "open", "title": "by hand", "body": "no marker"}
    rc = run(a, "clean", [])
    expect("a clean verdict closes every audit issue and leaves others alone",
           (rc, sorted(i["number"] for i in a.issues.values() if i["state"] == "open")), (0, [9]))
    a = FakeApi()
    run(a, "findings", two)
    expect("an audit that could not vouch changes nothing", (run(a, "unknown", []), open_keys(a)),
           (2, ["RUSTSEC-2026-0001", "yanked d 0.3.1"]))
    expect("a missing verdict file changes nothing", reconcile("/nonexistent.json", a, "o/r"), 2)
    a.fail = True
    expect("a failing API is not a success", run(a, "findings", two), 2)

    exc = [{"id": "RUSTSEC-2026-0009", "review_by": "2027-03-20", "reason": "Why: unreachable.\nLift when: x."}]
    a = FakeApi()
    expect("each exception gets an issue of its own, beside the findings",
           (run(a, "clean", [], exc), open_keys(a)), (0, ["exception RUSTSEC-2026-0009"]))
    expect("an exception's issue holds its reason", "> Lift when: x." in a.issues[1]["body"], True)
    run(a, "clean", [], [{**exc[0], "review_by": "2027-06-18"}])
    expect("moving the review date retitles the issue", "2027-06-18" in a.issues[1]["title"], True)
    expect("a deleted exception's issue is closed", (run(a, "clean", []), open_keys(a)), (0, []))

    a = FakeApi()
    flutter = [f("flutter", "scripts/ci/flutter_pin.env", "behind-stable", "flutter", "3.50.2", "current is 3.50.3")]
    expect("a Flutter pin behind stable gets one issue", (run(a, "findings", flutter), open_keys(a)),
           (0, ["flutter behind stable"]))
    expect("its issue says how it is resolved",
           "moving `scripts/ci/flutter_pin.env` to the current stable release" in a.issues[1]["body"], True)
    fexc = [{"id": "Flutter 3.50.4", "file": "scripts/ci/flutter_pin.env", "review_by": "2027-03-01",
             "reason": "Why: breaks maps.\nLift when: 3.50.5."}]
    a = FakeApi()
    expect("a declined Flutter release gets an issue of its own",
           (run(a, "clean", [], fexc), open_keys(a)), (0, ["exception Flutter 3.50.4"]))
    expect("that issue names the pin file and quotes its reason",
           all(t in a.issues[1]["body"] for t in ("flutter_pin.env", "> Lift when: 3.50.5.")), True)
    a = FakeApi()
    maven = [f("maven", "haven/android/app/gradle.lockfile", "GHSA-7g45-4rm6-3mm3", "com.google.guava:guava",
               "31.1-android", "reviewed GitHub advisory, first patched in 32.0.0-android")]
    expect("a Maven advisory gets one issue of its own", (run(a, "findings", maven), open_keys(a)),
           (0, ["maven GHSA-7g45-4rm6-3mm3"]))
    expect("its issue names the module, the lockfile and how it is resolved",
           all(t in a.issues[1]["body"] for t in ("com.google.guava:guava", "31.1-android",
                                                   "locking it in `haven/android/app/gradle.lockfile`")), True)
    a = FakeApi()
    pkg = "github.com/timoliver/tocropviewcontroller"
    swift = [f("swift-upstream", SWIFT_RESOLVED, "behind-upstream", pkg, "3.2.0", "3.3.0 is the newest release")]
    expect("a Swift package behind upstream gets one issue", (run(a, "findings", swift), open_keys(a)),
           (0, [f"swift {pkg} behind upstream"]))
    expect("its issue says the pin moves to the newest allowed release",
           "`, version and revision, to the newest release the plugin's requirement allows" in a.issues[1]["body"], True)
    a = FakeApi()
    run(a, "findings", [f("swift", SWIFT_RESOLVED, "GHSA-abcd-efgh-ijkl", pkg, "3.3.0", "reviewed GitHub advisory")])
    expect("a Swift advisory is one issue under its id, resolved by moving the pin and not by an ignore",
           (open_keys(a), "a release the advisory does not reach" in a.issues[1]["body"],
            "audit.toml" in a.issues[1]["body"]), (["GHSA-abcd-efgh-ijkl"], True, False))
    expect("every case ran", checked, SELF_TEST_CASES - 1)
    print("self-test: all cases passed" if fails == 0 else f"self-test: {fails} case(s) failed")
    return 1 if fails else 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--self-test"]:
        sys.exit(self_test())
    if len(sys.argv) == 2:
        sys.exit(reconcile(sys.argv[1], api_call, os.environ["GITHUB_REPOSITORY"]))
    print("usage: file_audit_issues.py <findings.json> | --self-test", file=sys.stderr)
    sys.exit(2)
