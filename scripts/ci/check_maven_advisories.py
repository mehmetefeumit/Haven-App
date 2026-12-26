"""CI guard: no Maven module the release APK packages has a known advisory.

haven/android/app/gradle.lockfile records every Maven module the release
runtime classpath resolves, the plugins' own included (the Flutter engine,
`io.flutter:*`, is left out: the Flutter pin covers it). This asks GitHub's
advisory database, ecosystem maven, about each of them and fails when one is
affected by a reviewed, unwithdrawn advisory.

Each finding comes from a query naming one `group:name@version`, so it is
attributed to the module GitHub matched. Only modules GitHub knows any advisory
for are asked about one by one: a first pass names every module without a
version, in batches, because one query per module would spend most of the
1,000 requests an hour a workflow token has. GitHub's match is not taken on
trust: every advisory a module's first pass returned is judged again here with
Maven's own version order (maven-artifact's ComparableVersion), and a module
the two judge differently cannot be vouched for. So can one whose query fails
or is refused (a 403 or 429 is a rate limit, never "nothing found").

Live canaries run with every audit: log4j-core 2.14.1 must be affected by
GHSA-jfh8-c2jp-5v3q and 2.17.1 must not be, and guava 31.1-android must be
affected by GHSA-7g45-4rm6-3mm3 and 33.4.0-android must not be.

Usage:
  python3 -I scripts/ci/check_maven_advisories.py <gradle.lockfile>   (GITHUB_TOKEN raises the rate limit)
  python3 -I scripts/ci/check_maven_advisories.py --self-test

Exit: 0 none affected, 1 an affected module, 2 cannot vouch.

CI runs it through dependency_audit.py, which imports read_lockfile and judge
so that both trees a change is judged on are read from one set of answers.
"""

import json
import os
import re
import sys
import urllib.error
import urllib.parse
import urllib.request
from itertools import zip_longest

API = "https://api.github.com/advisories?ecosystem=maven&type=reviewed&per_page=100"
# A batch stays far below any URL length limit (about 2.5 kB of names).
BATCH = 40
CANARIES = (
    ("org.apache.logging.log4j:log4j-core", "2.14.1", "GHSA-jfh8-c2jp-5v3q", True),
    ("org.apache.logging.log4j:log4j-core", "2.17.1", "GHSA-jfh8-c2jp-5v3q", False),
    ("com.google.guava:guava", "31.1-android", "GHSA-7g45-4rm6-3mm3", True),
    ("com.google.guava:guava", "33.4.0-android", "GHSA-7g45-4rm6-3mm3", False),
)
LOCK_LINE = re.compile(r"([\w.-]+:[\w.-]+):([^\s:=,]+)=\w+(?:,\w+)*")
SELF_TEST_CASES = 33


class NoVerdict(Exception):
    pass


def read_lockfile(path):
    """{(group:name, version)} of a Gradle lockfile; a line that is not a module,
    a comment or the `empty=` line is refused, never skipped."""
    try:
        with open(path, encoding="utf-8") as f:
            lines = f.read().splitlines()
    except (OSError, UnicodeDecodeError) as e:
        raise NoVerdict(f"cannot read {path} ({type(e).__name__})") from e
    modules = set()
    for i, ln in enumerate(lines, 1):
        if ln.startswith("#") or re.fullmatch(r"empty=(\w+(,\w+)*)?", ln):
            continue
        m = LOCK_LINE.fullmatch(ln)
        if not m or not ln.isascii():
            raise NoVerdict(f"{path}: line {i} is not a Gradle lockfile entry")
        modules.add((m.group(1), m.group(2)))
    if not modules:
        raise NoVerdict(f"{path} locks no module")
    return modules


# Maven's version order, as maven-artifact 3.9's ComparableVersion defines it.
# An item is an int, a qualifier (str) or a sub-list (list), which '-' and a
# digit/letter change open.
QUALIFIERS = ("alpha", "beta", "milestone", "rc", "snapshot", "", "sp")
ALIASES = {"ga": "", "final": "", "release": "", "cr": "rc"}
RELEASE = str(QUALIFIERS.index(""))


def _qualifier(s, followed_by_digit=False):
    if followed_by_digit and s in ("a", "b", "m"):
        s = {"a": "alpha", "b": "beta", "m": "milestone"}[s]
    return ALIASES.get(s, s)


def _order(q):
    return str(QUALIFIERS.index(q)) if q in QUALIFIERS else f"{len(QUALIFIERS)}-{q}"


def _sign(a, b):
    return (a > b) - (a < b)


def _cmp(a, b):
    """ComparableVersion's Item.compareTo; `b` None is the padding of a shorter list."""
    if isinstance(a, int):
        if b is None:
            return _sign(a, 0)
        return _sign(a, b) if isinstance(b, int) else 1
    if isinstance(a, str):
        if b is None:
            return _sign(_order(a), RELEASE)
        if isinstance(b, int):
            return -1
        return _sign(_order(a), _order(b)) if isinstance(b, str) else -1
    if b is None:
        return next((r for r in (_cmp(i, None) for i in a) if r), 0)
    if not isinstance(b, list):
        return -1 if isinstance(b, int) else 1
    for left, right in zip_longest(a, b):
        r = -_cmp(right, None) if left is None else _cmp(left, right)
        if r:
            return r
    return 0


def _null(item):
    return item == 0 if isinstance(item, int) else (item == "" if isinstance(item, str) else not item)


def parse(version):
    """ComparableVersion.parseVersion, for printable ASCII (anything else is refused)."""
    if not re.fullmatch(r"[\x21-\x7e]+", version):
        raise ValueError("not a printable ASCII version")
    v = version.lower()
    items = []
    lst, stack, digit, start = items, [items], False, 0

    def open_list():
        nonlocal lst
        lst.append(new := [])
        stack.append(new)
        lst = new

    def item(is_digit, text):
        return int(text) if is_digit else _qualifier(text)

    for i, c in enumerate(v):
        if c in ".-":
            lst.append(0 if i == start else item(digit, v[start:i]))
            start = i + 1
            if c == "-":
                open_list()
        elif c.isdigit():
            if not digit and i > start:
                if lst:
                    open_list()
                lst.append(_qualifier(v[start:i], True))
                start = i
                open_list()
            digit = True
        else:
            if digit and i > start:
                lst.append(int(v[start:i]))
                start = i
                open_list()
            digit = False
    if len(v) > start:
        if not digit and lst:
            open_list()
        lst.append(item(digit, v[start:]))
    for each in reversed(stack):
        for j in range(len(each) - 1, -1, -1):
            if _null(each[j]):
                del each[j]
            elif not isinstance(each[j], list):
                break
    return items


def compare(a, b):
    return _cmp(parse(a), parse(b))


def in_range(version, spec):
    """True when version satisfies a GitHub range such as '>= 2.13.0, < 2.15.0'."""
    ops = {"<": lambda c: c < 0, "<=": lambda c: c <= 0, ">": lambda c: c > 0, ">=": lambda c: c >= 0,
           "=": lambda c: c == 0}
    for part in (spec or "").split(","):
        m = re.fullmatch(r"\s*(<=|>=|<|>|=)\s*(\S+)\s*", part)
        if not m:
            raise ValueError("unparsable range")
        if not ops[m.group(1)](compare(version, m.group(2))):
            return False
    return True


def http_get(url):
    """One page of advisories and its Link header."""
    headers = {"Accept": "application/vnd.github+json", "X-GitHub-Api-Version": "2022-11-28"}
    if os.environ.get("GITHUB_TOKEN"):
        headers["Authorization"] = "Bearer " + os.environ["GITHUB_TOKEN"]
    with urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=30) as resp:
        return json.load(resp), resp.headers.get("Link") or ""


def query(affects, get):
    """Every unwithdrawn advisory GitHub says affects any of `affects`, every page."""
    advisories, url = [], API + "&affects=" + urllib.parse.quote(",".join(affects), safe="")
    while url:
        page, link = get(url)
        advisories += page
        m = re.search(r'<([^>]+)>;\s*rel="next"', link)
        url = m.group(1) if m else None
    return [a for a in advisories if not a["withdrawn_at"]]


def ranges(advisory, name):
    """The (vulnerable range, first patched version) the advisory gives `name`."""
    return [(v["vulnerable_version_range"], v["first_patched_version"]) for v in advisory["vulnerabilities"] or []
            if (v["package"] or {}).get("ecosystem") == "maven" and (v["package"] or {}).get("name") == name]


def judge(modules, get=http_get):
    """{(module, version): [(ghsa, first patched version or None)]} for every
    affected module, after the canaries held. NoVerdict whenever the database
    or the two version orders gave none."""
    asked = set(modules) | {(n, v) for n, v, _, _ in CANARIES}
    try:
        known, names = {}, sorted({n for n, _ in asked})
        for i in range(0, len(names), BATCH):
            batch = set(names[i:i + BATCH])
            for a in query(sorted(batch), get):
                named = {n for n in batch if ranges(a, n)}
                if not named:
                    raise NoVerdict(f"GitHub answered {a['ghsa_id']} for modules it names none of")
                for n in named:
                    known.setdefault(n, {})[a["ghsa_id"]] = a
        hits = {}
        for name, version in sorted(asked):
            if name not in known:
                continue
            github = {a["ghsa_id"] for a in query([f"{name}@{version}"], get)}
            ours = {g: [p for r, p in ranges(a, name) if in_range(version, r)] for g, a in known[name].items()}
            ours = {g: p for g, p in ours.items() if p}
            if github != set(ours):
                raise NoVerdict(f"GitHub and Maven's version order disagree on {name} {version}: "
                                f"{sorted(github ^ set(ours))}")
            hits[(name, version)] = sorted((g, p[0]) for g, p in ours.items())
    except urllib.error.HTTPError as e:
        raise NoVerdict(f"the advisory database refused a query (HTTP {e.code})") from e
    except (OSError, ValueError, KeyError, TypeError, AttributeError) as e:
        raise NoVerdict(f"the advisory database gave no verdict ({type(e).__name__})") from e
    for name, version, ghsa, affected in CANARIES:
        if any(g == ghsa for g, _ in hits.get((name, version), [])) != affected:
            raise NoVerdict(f"canary: {name} {version} {'is not' if affected else 'is'} reported affected by {ghsa}")
    return {m: hits[m] for m in sorted(modules) if hits.get(m)}


def check(lock_path, get):
    try:
        modules = read_lockfile(lock_path)
        hits = judge(modules, get)
    except NoVerdict as e:
        print(f"check_maven_advisories: {e}", file=sys.stderr)
        return 2
    for (name, version), found in hits.items():
        for ghsa, patched in found:
            print(f"FAIL {name} {version} is affected by {ghsa} (https://github.com/advisories/{ghsa}), "
                  + (f"first patched in {patched}" if patched else "no patched release"))
    if hits:
        return 1
    print(f"ok: {len(modules)} locked modules, none affected by a reviewed maven advisory")
    return 0


# ---------------------------------------------------------------------------
# Self-test: a fake of GitHub's /advisories endpoint over fixtures shaped as
# its REST answer (global-advisory objects, cursor pagination in a Link
# header), so every verdict path runs without the network.
# ---------------------------------------------------------------------------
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

    def adv(ghsa, *vulns, withdrawn=None):
        return {"ghsa_id": ghsa, "cve_id": None, "url": "https://api.github.com/advisories/" + ghsa,
                "html_url": "https://github.com/advisories/" + ghsa, "summary": "s", "type": "reviewed",
                "severity": "high", "published_at": "2021-12-10T00:40:56Z", "withdrawn_at": withdrawn,
                "vulnerabilities": [{"package": {"ecosystem": eco, "name": name}, "vulnerable_version_range": spec,
                                     "first_patched_version": patched, "vulnerable_functions": []}
                                    for eco, name, spec, patched in vulns]}

    log4j, guava, protobuf = "org.apache.logging.log4j:log4j-core", "com.google.guava:guava", \
        "com.google.protobuf:protobuf-javalite"
    database = [
        adv("GHSA-jfh8-c2jp-5v3q", ("maven", log4j, ">= 2.13.0, < 2.15.0", "2.15.0"),
            ("maven", log4j, ">= 2.4, < 2.12.2", "2.12.2"), ("maven", log4j, ">= 2.0-beta9, < 2.3.1", "2.3.1"),
            ("maven", "org.ops4j.pax.logging:pax-logging-log4j2", ">= 1.11.0, < 1.11.10", "1.11.10")),
        adv("GHSA-8489-44mv-ggj8", ("maven", log4j, ">= 2.13.0, < 2.17.1", "2.17.1")),
        adv("GHSA-7g45-4rm6-3mm3", ("maven", guava, ">= 1.0, < 32.0.0-android", "32.0.0-android")),
        adv("GHSA-5mg8-w23w-74h3", ("maven", guava, "< 32.0.0-android", "32.0.0-android")),
        adv("GHSA-735f-pc8j-v9w8", ("maven", protobuf, "< 3.25.5", "3.25.5"),
            ("maven", protobuf, ">= 4.0.0.RC1, < 4.27.5", "4.27.5"),
            ("maven", protobuf, ">= 4.28.0.RC1, < 4.28.2", "4.28.2")),
        adv("GHSA-wwww-wwww-wwww", ("maven", "androidx.core:core", "< 99.0", None), withdrawn="2024-01-02T00:00:00Z"),
        adv("GHSA-pppp-pppp-pppp", ("maven", "androidx.core:core", ">= 2.0, < 2.1", "2.1"),
            ("pub", "androidx.core:core", "< 99.0", "99.0")),
        adv("GHSA-rrrr-rrrr-rrrr", ("maven", "com.example:lib", "< 2.0", "2.0")),
    ]

    class FakeGitHub:
        """GET /advisories?ecosystem=maven&affects=...: GitHub's own match, by
        `order` (Maven's by default), one page of `size` at a time."""
        def __init__(self, db=database, order=None, size=100, refuse=None, at=0, names=True, shape=None, extra=()):
            self.db, self.order, self.size, self.refuse, self.at = db, order or in_range, size, refuse, at
            self.names, self.shape, self.extra, self.urls = names, shape, list(extra), []

        def __call__(self, url):
            self.urls.append(url)
            if self.refuse and len(self.urls) > self.at:
                if self.refuse == "down":
                    raise urllib.error.URLError("down")
                raise urllib.error.HTTPError(url, self.refuse, "rate limited", {}, None)
            q = urllib.parse.parse_qs(urllib.parse.urlsplit(url).query)
            assert q["ecosystem"] == ["maven"] and q["type"] == ["reviewed"]
            matched = []
            for a in self.db:
                for item in q["affects"][0].split(","):
                    name, _, version = item.partition("@")
                    vulns = [v for v in a["vulnerabilities"]
                             if v["package"]["ecosystem"] == "maven" and v["package"]["name"] == name]
                    if vulns and (self.names if not version else
                                  any(self.order(version, v["vulnerable_version_range"]) for v in vulns)):
                        matched.append(a)
                        break
            if "@" not in q["affects"][0]:
                matched += self.extra
            start = int(q.get("after", ["0"])[0])
            page = matched[start:start + self.size]
            base = url.split("&after=")[0]
            link = f'<{base}&before={start}>; rel="prev"' + (
                f', <{base}&after={start + self.size}>; rel="next"' if start + self.size < len(matched) else "")
            return (self.shape if self.shape is not None else page), link

    def verdict(modules, gh=None):
        try:
            return judge(modules, gh or FakeGitHub())
        except NoVerdict:
            return "no verdict"

    def lockfile(body):
        fh = tempfile.NamedTemporaryFile("w", suffix=".lockfile", delete=False, encoding="utf-8")
        fh.write(body)
        fh.close()
        return fh.name

    header = ("# This is a Gradle generated file for dependency locking.\n"
              "# Manual edits can break the build and are not advised.\n"
              "# This file is expected to be part of source control.\n")
    clean = header + ("androidx.activity:activity:1.10.1=releaseRuntimeClasspath\n"
                      "androidx.core:core:1.16.0=releaseRuntimeClasspath\n"
                      "com.google.guava:listenablefuture:9999.0-empty-to-avoid-conflict-with-guava=releaseRuntimeClasspath\n"
                      "org.jetbrains.kotlin:kotlin-stdlib:2.1.21=releaseRuntimeClasspath\n"
                      "empty=\n")
    affected = clean.replace("empty=", f"{protobuf}:3.25.1=releaseRuntimeClasspath\nempty=")

    def read(body):
        path = lockfile(body)
        try:
            return read_lockfile(path)
        except NoVerdict:
            return "refused"
        finally:
            os.unlink(path)

    print("check_maven_advisories.py --self-test")
    expect("a Gradle lockfile's modules are read, its comments and empty= line skipped", read(clean),
           {("androidx.activity:activity", "1.10.1"), ("androidx.core:core", "1.16.0"),
            ("com.google.guava:listenablefuture", "9999.0-empty-to-avoid-conflict-with-guava"),
            ("org.jetbrains.kotlin:kotlin-stdlib", "2.1.21")})
    expect("a malformed line is refused", read(clean + "androidx.core:core=releaseRuntimeClasspath\n"), "refused")
    expect("a blank line is refused", read(clean + "\n"), "refused")
    expect("a lockfile that locks nothing is refused", read(header + "empty=releaseRuntimeClasspath\n"), "refused")
    expect("Maven's version order on qualifiers, aliases, sub-lists and big numbers", [compare(a, b) for a, b in (
        ("31.1-android", "32.0.0-android"), ("33.4.0-android", "32.0.0-android"), ("32.0.0-android", "32.0.0-jre"),
        ("1.0", "1.0.Final"), ("1.0", "1.0-ga"), ("1.0-rc1", "1.0"), ("1.0-cr1", "1.0-rc1"), ("1.0-alpha2", "1.0-a2"),
        ("1.0-beta1", "1.0-b1"), ("1.0-m1", "1.0-milestone-1"), ("1.0-SNAPSHOT", "1.0"), ("1.0-sp1", "1.0"),
        ("1.0-android", "1.0"), ("1.0-alpha02", "1.0-alpha10"), ("2.0-beta9", "2.0-rc1"),
        ("1.0.0.RC1", "1.0.0-RC2"), ("1.0.1", "1.0-1"), ("1-1", "1.1"), ("4.1.100.Final", "4.1.99.Final"),
        ("1.70", "1.8"), ("1.0.0", "1"), ("10000000000", "9999999999"),
        ("100000000000000000000", "99999999999999999999"), ("1.0-xyz", "1.0-xya"), ("1.0-1", "1-1"))],
        # maven-artifact 3.9.11's ComparableVersion on the same pairs.
        [-1, 1, -1, 0, 0, -1, 0, 0, 0, 0, -1, 1, 1, -1, -1, -1, 1, -1, 1, 1, 0, 1, 1, 1, 0])
    expect("a version inside a range is affected", in_range("2.14.1", ">= 2.13.0, < 2.15.0"), True)
    expect("the first patched version is not", in_range("2.15.0", ">= 2.13.0, < 2.15.0"), False)
    expect("a release candidate of a bound sorts before it", in_range("4.28.0", ">= 4.28.0.RC1, < 4.28.2"), True)
    expect("an exact range holds the version in each spelling and nothing else",
           [in_range(v, "= 1.0") for v in ("1.0", "1.0.0", "1.0.1", "0.9")], [True, True, False, False])
    for spec in ("~> 1.0", None, ">= 1.0, "):
        try:
            in_range("1.0", spec)
            expect(f"an unparsable range {spec!r} is refused", "accepted", "ValueError")
        except ValueError:
            expect(f"an unparsable range {spec!r} is refused", "ValueError", "ValueError")

    expect("a clean module set has no finding and the canaries hold", verdict(read(clean)), {})
    expect("an affected module is a finding, with its first patched version", verdict(read(affected)),
           {(protobuf, "3.25.1"): [("GHSA-735f-pc8j-v9w8", "3.25.5")]})
    expect("a release past a release-candidate bound is not affected, the one before it is",
           verdict({(protobuf, "4.28.2"), (protobuf, "4.28.1")}), {(protobuf, "4.28.1"): [("GHSA-735f-pc8j-v9w8", "4.28.2")]})
    expect("a withdrawn advisory and another ecosystem's are no finding", verdict({("androidx.core:core", "1.0")}), {})
    gh = FakeGitHub(size=1)
    expect("every page of a paginated answer is read", verdict(read(affected) | {(log4j, "2.14.1")}, gh),
           {(protobuf, "3.25.1"): [("GHSA-735f-pc8j-v9w8", "3.25.5")],
            (log4j, "2.14.1"): [("GHSA-8489-44mv-ggj8", "2.17.1"), ("GHSA-jfh8-c2jp-5v3q", "2.15.0")]})
    expect("every finding comes from a query naming one module and its version",
           all(len(urllib.parse.parse_qs(urllib.parse.urlsplit(u).query)["affects"][0].split(",")) == 1
               for u in gh.urls if "%40" in u), True)
    many = {(f"androidx.m{i}:m{i}", "1.0.0") for i in range(150)} | {(protobuf, "3.25.1")}
    gh = FakeGitHub()
    verdict(many, gh)
    # 1,000 requests an hour per repository for the workflow token: 4 name
    # batches, then one query for protobuf and one per canary.
    expect("150 modules cost a handful of requests, not one each", len(gh.urls), 9)
    expect("GitHub matching a pre-release as its release is no verdict",
           verdict({("com.example:lib", "2.0-rc1")}, FakeGitHub(order=lambda v, s: in_range(v.split("-")[0], s))),
           "no verdict")
    expect("GitHub ignoring the version is no verdict",
           verdict(set(), FakeGitHub(order=lambda v, s: True)), "no verdict")
    expect("a name pass that finds nothing fails the canaries", verdict(set(), FakeGitHub(names=False)), "no verdict")
    expect("a database without the log4j canary's advisory is no verdict",
           verdict(set(), FakeGitHub(db=database[1:])), "no verdict")
    expect("a canary reported affected where it must not be is no verdict",
           verdict(set(), FakeGitHub(db=[adv("GHSA-jfh8-c2jp-5v3q", ("maven", log4j, "< 2.18.0", "2.18.0"))]
                                     + database[1:])), "no verdict")
    expect("a guava canary that does not hold is no verdict",
           verdict(set(), FakeGitHub(db=[a for a in database if a["ghsa_id"] != "GHSA-7g45-4rm6-3mm3"])), "no verdict")
    expect("an advisory naming none of the modules asked about is no verdict",
           verdict(set(), FakeGitHub(extra=[adv("GHSA-nnnn-nnnn-nnnn", ("maven", "x:y", "< 1", "1"))])), "no verdict")
    for code in (403, 429):
        expect(f"a {code} midway is no verdict, never clean", verdict(read(clean), FakeGitHub(refuse=code, at=3)),
               "no verdict")
    expect("an unreachable database is no verdict", verdict(read(clean), FakeGitHub(refuse="down")), "no verdict")
    expect("an answer that is not a list is no verdict", verdict(read(clean), FakeGitHub(shape={"message": "x"})),
           "no verdict")
    expect("an advisory without its fields is no verdict", verdict(read(clean), FakeGitHub(shape=[{"ghsa_id": "x"}])),
           "no verdict")

    with open(os.devnull, "w", encoding="utf-8") as quiet:
        saved, sys.stdout, sys.stderr = (sys.stdout, sys.stderr), quiet, quiet
        try:
            codes = []
            for body, gh in ((clean, FakeGitHub()), (affected, FakeGitHub()),
                             (clean + "garbage\n", FakeGitHub()), (clean, FakeGitHub(refuse=429))):
                path = lockfile(body)
                codes.append(check(path, gh))
                os.unlink(path)
            codes.append(check("/nonexistent/gradle.lockfile", FakeGitHub()))
        finally:
            sys.stdout, sys.stderr = saved
    expect("exit codes: clean 0, affected 1, malformed 2, refused 2, missing 2", codes, [0, 1, 2, 2, 2])
    expect("every case ran", checked, SELF_TEST_CASES - 1)
    print("self-test: all cases passed" if fails == 0 else f"self-test: {fails} case(s) failed")
    return 1 if fails else 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--self-test"]:
        sys.exit(self_test())
    if len(sys.argv) == 2:
        sys.exit(check(sys.argv[1], http_get))
    print("usage: check_maven_advisories.py <gradle.lockfile> | --self-test", file=sys.stderr)
    sys.exit(2)
