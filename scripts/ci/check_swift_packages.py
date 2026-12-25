"""The Swift packages a Package.resolved pins: their advisories, and whether a
newer release is allowed.

The iOS app's one remote Swift package is TOCropViewController, which
image_cropper needs. Swift advisory data is thin, so two things are judged for
each pin:
  swift           a reviewed GitHub advisory, ecosystem `swift`, against the
                  pinned version (read through check_pub_advisories.py)
  swift-upstream  a release newer than the pin that the requirement of the
                  plugin depending on it allows: pinning would otherwise keep
                  Haven from a fix that has no advisory yet

A pin dependency_audit.py cannot judge is "cannot vouch", never a pass: one
that is not a remote package at a released version, one whose version's
upstream tag is not its revision, one no plugin in REQUIRED_BY depends on (only
a plain https location names a row), and a requirement that cannot be read.
The requirement is read from the plugin's Package.swift inside the pub.dev
archive pubspec.lock resolves, checked against the lockfile's sha256, so it is
the requirement of exactly the version Haven builds.

The workspace and the project each keep a Package.resolved (flutter_tools'
prefetch resolves in the project's), so judge takes both: they must hold the
same pins, or neither can be vouched for, and their pins are judged once.

dependency_audit.py imports fetch_checked, judge and Unjudgeable; run alone,
this only self-tests:
  python3 -I scripts/ci/check_swift_packages.py --self-test
"""

import hashlib
import importlib.util
import io
import json
import os
import re
import subprocess
import sys
import tarfile
import tempfile
import urllib.request

PLUGIN_LOCK = "haven/pubspec.lock"
# The pub package whose iOS Package.swift declares each pinned package. A new
# pin needs its row, which is what makes someone look at where it comes from.
REQUIRED_BY = {"github.com/timoliver/tocropviewcontroller": "image_cropper"}
PUB_HOST = "https://pub.dev"
RELEASE = r"\d+\.\d+\.\d+"

sys.dont_write_bytecode = True  # no __pycache__ in the checkout
_spec = importlib.util.spec_from_file_location(
    "check_pub_advisories", os.path.join(os.path.dirname(os.path.abspath(__file__)), "check_pub_advisories.py"))
pub = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(pub)


class Unjudgeable(Exception):
    pass


def package_name(name):
    """host/owner/repo, lowercase and without `.git`, as an advisory and a pin
    both name a package (a Swift package identity ignores case). Only an https
    location loses its scheme, so no other can match a REQUIRED_BY row."""
    name = name.lower().removeprefix("https://").rstrip("/")
    return name.removesuffix(".git")


def read_pins(text):
    """[(name, location, version, revision, identity)] of a version 2 or 3 Package.resolved."""
    try:
        resolved = json.loads(text)
        if resolved["version"] not in (2, 3):
            raise Unjudgeable(f"Package.resolved version {resolved['version']} is not one this reads")
        pins = []
        for pin in resolved["pins"]:
            location, state = pin["location"], pin["state"]
            if pin["kind"] != "remoteSourceControl":
                raise Unjudgeable(f"{pin['identity']} is a {pin['kind']} pin, which no advisory names")
            if not isinstance(state.get("version"), str) or not re.fullmatch(RELEASE, state["version"]):
                raise Unjudgeable(f"{pin['identity']} is pinned to no released version")
            pins.append((package_name(location), location, state["version"], state["revision"], pin["identity"]))
    except (ValueError, KeyError, TypeError, AttributeError) as e:
        raise Unjudgeable(f"Package.resolved does not parse ({type(e).__name__})") from e
    if len({p[0] for p in pins}) != len(pins):
        raise Unjudgeable("Package.resolved pins one package twice")
    return pins


def lock_entry(lock_text, plugin):
    """(version, archive sha256) pubspec.lock resolves the plugin to on pub.dev."""
    block = re.search(rf"^  {re.escape(plugin)}:\n((?:    .*\n)*)", lock_text, re.M)
    fields = dict(re.findall(r'^ {4,6}(source|version|sha256|url): "?([^"\n]+)"?$', block.group(1), re.M)) if block else {}
    if fields.get("source") != "hosted" or fields.get("url") != PUB_HOST or not re.fullmatch(
            r"[0-9a-f]{64}", fields.get("sha256", "")) or "version" not in fields:
        raise Unjudgeable(f"{PLUGIN_LOCK} resolves no {plugin} from pub.dev")
    return fields["version"], fields["sha256"]


def package_swift(archive, sha256, plugin):
    """The plugin's iOS Package.swift, from an archive that is the lockfile's."""
    if hashlib.sha256(archive).hexdigest() != sha256:
        raise Unjudgeable(f"the {plugin} archive is not the one {PLUGIN_LOCK} resolves")
    try:
        with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as tar:
            names = [n for n in (f"ios/{plugin}/Package.swift", f"darwin/{plugin}/Package.swift")
                     if n in tar.getnames()]
            if len(names) != 1:
                raise Unjudgeable(f"{plugin} has no one iOS Package.swift")
            return tar.extractfile(names[0]).read().decode("utf-8")
    except (tarfile.TarError, EOFError, OSError, UnicodeDecodeError) as e:
        raise Unjudgeable(f"the {plugin} archive does not read ({type(e).__name__})") from e


def _next(version, part):
    numbers = [int(n) for n in version.split(".")]
    return ".".join(str(n) for n in numbers[:part] + [numbers[part] + 1] + [0] * (2 - part))


# SwiftPM's requirement forms after `url: "...",`, each as a GitHub-style range.
REQUIREMENTS = (
    (rf'from:\s*"({RELEASE})"\s*\)', lambda v: f">= {v}, < {_next(v, 0)}"),
    (rf'\.upToNextMajor\(\s*from:\s*"({RELEASE})"\s*\)\s*\)', lambda v: f">= {v}, < {_next(v, 0)}"),
    (rf'\.upToNextMinor\(\s*from:\s*"({RELEASE})"\s*\)\s*\)', lambda v: f">= {v}, < {_next(v, 1)}"),
    (rf'exact:\s*"({RELEASE})"\s*\)', lambda v: f"= {v}"),
    (rf'\.exact\(\s*"({RELEASE})"\s*\)\s*\)', lambda v: f"= {v}"),
    (rf'"({RELEASE})"\s*\.\.<\s*"({RELEASE})"\s*\)', lambda v, w: f">= {v}, < {w}"),
    (rf'"({RELEASE})"\s*\.\.\.\s*"({RELEASE})"\s*\)', lambda v, w: f">= {v}, <= {w}"),
)


def requirement(swift, name):
    """The range the Package.swift's one dependency on `name` allows."""
    swift = re.sub(r"^\s*//.*$", "", swift, flags=re.M)
    deps = [m for m in re.finditer(r'\.package\(\s*(?:name:\s*"[^"]*"\s*,\s*)?url:\s*"([^"]+)"\s*,\s*', swift)
            if package_name(m.group(1)) == name]
    if len(deps) != 1:
        raise Unjudgeable(f"the plugin's Package.swift does not depend on {name} once")
    for pattern, spec in REQUIREMENTS:
        if m := re.match(pattern, swift[deps[0].end():]):
            return spec(*m.groups())
    raise Unjudgeable(f"the plugin's requirement on {name} is not a released-version range")


def release_tags(ls_remote):
    """{version: commit} of every release tag (`1.2.3` or `v1.2.3`); a peeled
    annotated tag names its commit."""
    tags = {}
    for line in ls_remote.splitlines():
        if m := re.fullmatch(rf"([0-9a-f]{{40}})\trefs/tags/v?({RELEASE})(\^\{{\}})?", line):
            if m.group(3) or m.group(2) not in tags:
                tags[m.group(2)] = m.group(1)
    return tags


class Sources:
    """The network, each answer fetched once, so both trees of a change read one."""
    def __init__(self):
        self.tag_lists, self.archives = {}, {}

    def tags(self, location):
        if location not in self.tag_lists:
            # Outside the checkout, whose git config holds the job's token for its own repository.
            self.tag_lists[location] = subprocess.run(
                ["git", "ls-remote", "--tags", location], cwd=tempfile.gettempdir(), capture_output=True,
                text=True, stdin=subprocess.DEVNULL, timeout=120, check=True,
                env={**os.environ, "GIT_TERMINAL_PROMPT": "0"}).stdout
        return self.tag_lists[location]

    def archive(self, plugin, version):
        if (plugin, version) not in self.archives:
            url = f"{PUB_HOST}/api/archives/{plugin}-{version}.tar.gz"
            with urllib.request.urlopen(url, timeout=60) as resp:
                self.archives[plugin, version] = resp.read()
        return self.archives[plugin, version]


SOURCES = Sources()


def fetch_checked(fetch=None):
    """Every swift advisory, or None (said on stderr) when the database gave no verdict."""
    return pub.fetch_checked(fetch or (lambda: pub.fetch_all("swift")), "swift")


def judge(tree, rels, advisories, sources=SOURCES):
    """[(check, id, package, version, detail)] for the pins every Package.resolved
    of `rels` holds alike."""
    try:
        pin_sets = []
        for rel in rels:
            with open(os.path.join(tree, rel), encoding="utf-8") as fh:
                pin_sets.append(sorted(read_pins(fh.read())))
        with open(os.path.join(tree, PLUGIN_LOCK), encoding="utf-8") as fh:
            lock = fh.read()
    except OSError as e:
        raise Unjudgeable(f"cannot read {' or '.join(rels)} or {PLUGIN_LOCK}") from e
    if any(p != pin_sets[0] for p in pin_sets):
        raise Unjudgeable(f"{' and '.join(rels)} do not hold the same pins")
    pins = pin_sets[0]
    try:
        found = [("swift", ghsa, name, version, "reviewed GitHub advisory")
                 for name, version, ghsa in pub.findings({p[0]: p[2] for p in pins}, advisories, "swift", package_name)]
        for name, location, version, revision, _ in pins:
            if name not in REQUIRED_BY:
                raise Unjudgeable(f"no plugin is known to require {name} (check_swift_packages.py REQUIRED_BY)")
            plugin = REQUIRED_BY[name]
            plugin_version, sha256 = lock_entry(lock, plugin)
            try:
                swift = package_swift(sources.archive(plugin, plugin_version), sha256, plugin)
                tags = release_tags(sources.tags(location))
            except (OSError, subprocess.SubprocessError) as e:
                raise Unjudgeable(f"{plugin}'s archive or {name}'s tags could not be fetched ({type(e).__name__})") from e
            if tags.get(version) != revision:
                raise Unjudgeable(f"{name}'s tag {version} is not the pinned revision")
            spec = requirement(swift, name)
            if not pub.in_range(version, spec):
                raise Unjudgeable(f"{name} {version} is outside what {plugin} {plugin_version} allows ({spec})")
            newest = max((v for v in tags if pub.in_range(v, spec)), key=pub.version_key, default=version)
            if pub.version_key(newest) > pub.version_key(version):
                found.append(("swift-upstream", "behind-upstream", name, version,
                              f"{newest} is the newest release {plugin} {plugin_version} allows ({spec}): move the "
                              "pin to it, version and revision"))
    except ValueError as e:
        raise Unjudgeable(f"a range did not parse ({e})") from e
    return found


# ---------------------------------------------------------------------------
# Self-test: hermetic fixtures. The advisories are shaped as GitHub's global
# advisory REST API returns them, the tags as `git ls-remote --tags` prints
# them for TOCropViewController (R340 aside, which is made up), and the
# Package.swift is image_cropper 14.0.0's own.
# ---------------------------------------------------------------------------
SELF_TEST_CASES = 45
MISSING = "\0missing"
NAME = "github.com/timoliver/tocropviewcontroller"
LOCATION = "https://github.com/TimOliver/TOCropViewController.git"
R330, R320, R274, R340 = "ed49bd95ed34debf02968fe1ec0d9bdb3577ba93", "9782ecf30b5d16dfc95c89c939180adf457a2e82", \
    "a634cb7cdfd580006e79a6e74e64417fe9e9783b", "4" * 40
LS_REMOTE = (
    "3372990213c5f64e7bfd00ff390bcf16cbb9c606\trefs/tags/1.0.0\n"
    "33e4351d2d06efb3af190d02496b3868fb701dbc\trefs/tags/1.0.0^{}\n"
    f"{R274}\trefs/tags/2.7.4\n"
    f"{R320}\trefs/tags/3.2.0\n"
    f"{R330}\trefs/tags/3.3.0\n"
)
IMAGE_CROPPER_SWIFT = '''// swift-tools-version: 5.9

import PackageDescription

let package = Package(
    name: "image_cropper",
    platforms: [
        .iOS("12.0")
    ],
    products: [
        .library(name: "image-cropper", targets: ["image_cropper"])
    ],
    dependencies: [
        .package(name: "FlutterFramework", path: "../FlutterFramework"),
        .package(url: "https://github.com/TimOliver/TOCropViewController.git", from: "3.2.0"),
    ],
    targets: [
        .target(
            name: "image_cropper",
            dependencies: [
                .product(name: "FlutterFramework", package: "FlutterFramework"),
                .product(name: "TOCropViewController", package: "TOCropViewController")
            ],
            resources: [],
            cSettings: [
                // TODO: Update your plugin name.
                .headerSearchPath("include/image_cropper")
            ]
        )
    ]
)
'''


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

    def resolved(version="3.3.0", revision=R330, kind="remoteSourceControl", location=LOCATION, file_version=3,
                 extra=()):
        state = {"revision": revision} | ({"version": version} if version else {"branch": "main"})
        pins = [{"identity": "tocropviewcontroller", "kind": kind, "location": location, "state": state}, *extra]
        return json.dumps({"originHash": "0" * 64, "pins": pins, "version": file_version}, indent=2)

    def archive(swift=IMAGE_CROPPER_SWIFT, path="ios/image_cropper/Package.swift"):
        buf = io.BytesIO()
        with tarfile.open(fileobj=buf, mode="w:gz") as tar:
            for name, body in ((path, swift.encode()), ("pubspec.yaml", b"name: image_cropper\n")):
                info = tarfile.TarInfo(name)
                info.size = len(body)
                tar.addfile(info, io.BytesIO(body))
        return buf.getvalue()

    def lock(sha, url=PUB_HOST, name="image_cropper"):
        return (f'packages:\n  {name}:\n    dependency: "direct main"\n    description:\n      name: {name}\n'
                f'      sha256: "{sha}"\n      url: "{url}"\n    source: hosted\n    version: "14.0.0"\n'
                '  image_picker:\n    dependency: "direct main"\n    description:\n      name: image_picker\n'
                f'      sha256: "{"e" * 64}"\n      url: "{PUB_HOST}"\n    source: hosted\n    version: "1.2.1"\n')

    def advisory(ghsa, name, spec, ecosystem="swift", withdrawn=None):
        return {"ghsa_id": ghsa, "cve_id": None, "url": f"https://api.github.com/advisories/{ghsa}",
                "html_url": f"https://github.com/advisories/{ghsa}", "summary": "s", "type": "reviewed",
                "severity": "high", "withdrawn_at": withdrawn, "published_at": "2026-01-01T00:00:00Z",
                "vulnerabilities": [{"package": {"ecosystem": ecosystem, "name": name},
                                     "vulnerable_version_range": spec, "first_patched_version": "9.9.9",
                                     "vulnerable_functions": []}]}

    class Fake:
        def __init__(self, tags=LS_REMOTE, blob=None, down=False):
            self.tags_text, self.blob, self.down, self.asked = tags, blob or archive(), down, []

        def tags(self, location):
            self.asked.append(location)
            if self.down:
                raise subprocess.CalledProcessError(128, "git")
            return self.tags_text

        def archive(self, plugin, version):
            self.asked.append((plugin, version))
            return self.blob

    rels = ("haven/ios/Runner.xcworkspace/xcshareddata/swiftpm/Package.resolved",
            "haven/ios/Runner.xcodeproj/project.xcworkspace/xcshareddata/swiftpm/Package.resolved")

    def verdict(pins=None, advisories=(), sources=None, lock_text=None, details=False, project=None):
        sources = sources or Fake()
        with tempfile.TemporaryDirectory() as d:
            for path, body in ((rels[0], pins or resolved()), (rels[1], project or pins or resolved()),
                               (PLUGIN_LOCK, lock_text or lock(hashlib.sha256(sources.blob).hexdigest()))):
                if body is MISSING:
                    continue
                os.makedirs(os.path.dirname(os.path.join(d, path)), exist_ok=True)
                with open(os.path.join(d, path), "w", encoding="utf-8") as fh:
                    fh.write(body)
            try:
                found = judge(d, rels, list(advisories), sources)
                return [f[4] for f in found] if details else [(c, i, v) for c, i, _, v, _ in found]
            except Unjudgeable:
                return "cannot vouch"

    print("check_swift_packages.py --self-test")
    expect("a pin at the newest allowed release with no advisory passes", verdict(), [])
    expect("an advisory named with other case and a .git suffix reaches the pin",
           verdict(advisories=[advisory("GHSA-aaaa", "github.com/TimOliver/TOCropViewController.git", "< 3.3.1")]),
           [("swift", "GHSA-aaaa", "3.3.0")])
    expect("an advisory whose range ends below the pin does not",
           verdict(advisories=[advisory("GHSA-bbbb", "github.com/TimOliver/TOCropViewController", "< 3.3.0")]), [])
    expect("a withdrawn advisory does not",
           verdict(advisories=[advisory("GHSA-cccc", "github.com/TimOliver/TOCropViewController", "< 9.0.0",
                                        withdrawn="2026-02-01T00:00:00Z")]), [])
    expect("a pub advisory under the same name does not",
           verdict(advisories=[advisory("GHSA-dddd", "github.com/TimOliver/TOCropViewController", "< 9.0.0", "pub")]),
           [])
    expect("an advisory for another package does not",
           verdict(advisories=[advisory("GHSA-eeee", "github.com/TimOliver/TOCropViewControllerKit", "< 9.0.0")]), [])
    expect("an advisory range that does not parse is cannot-vouch",
           verdict(advisories=[advisory("GHSA-ffff", "github.com/TimOliver/TOCropViewController", "~> 3.0")]),
           "cannot vouch")

    newer = LS_REMOTE + f"{R340}\trefs/tags/3.4.0\n"
    expect("a newer release the plugin allows is a finding",
           verdict(sources=Fake(newer)), [("swift-upstream", "behind-upstream", "3.3.0")])
    expect("a pin further behind is one finding naming the newest release",
           verdict(resolved("3.2.0", R320), sources=Fake(newer), details=True),
           ["3.4.0 is the newest release image_cropper 14.0.0 allows (>= 3.2.0, < 4.0.0): move the pin to it, "
            "version and revision"])
    expect("a v-prefixed release tag counts", verdict(sources=Fake(LS_REMOTE + f"{R340}\trefs/tags/v3.4.0\n")),
           [("swift-upstream", "behind-upstream", "3.3.0")])
    expect("a release past the requirement's next major is not allowed",
           verdict(sources=Fake(LS_REMOTE + f"{R340}\trefs/tags/4.0.0\n")), [])
    expect("a pre-release tag is not a release",
           verdict(sources=Fake(LS_REMOTE + f"{R340}\trefs/tags/3.4.0-beta.1\n")), [])
    expect("an advisory and a newer release are both reported",
           verdict(advisories=[advisory("GHSA-gggg", "github.com/timoliver/tocropviewcontroller", "<= 3.3.0")],
                   sources=Fake(newer)),
           [("swift", "GHSA-gggg", "3.3.0"), ("swift-upstream", "behind-upstream", "3.3.0")])

    expect("a pin whose version's tag is another revision is cannot-vouch",
           verdict(resolved("3.3.0", R320)), "cannot vouch")
    expect("a pin with no version is cannot-vouch", verdict(resolved(None)), "cannot vouch")
    expect("a registry pin is cannot-vouch", verdict(resolved(kind="registry")), "cannot vouch")
    expect("a local pin is cannot-vouch", verdict(resolved(kind="localSourceControl")), "cannot vouch")
    expect("a location that is not https is cannot-vouch",
           verdict(resolved(location="http://github.com/TimOliver/TOCropViewController.git")), "cannot vouch")
    expect("a version 1 Package.resolved is cannot-vouch", verdict(resolved(file_version=1)), "cannot vouch")
    expect("a Package.resolved that is not JSON is cannot-vouch", verdict("{pins"), "cannot vouch")
    other = {"identity": "other", "kind": "remoteSourceControl", "location": "https://github.com/a/other",
             "state": {"revision": R274, "version": "1.0.0"}}
    expect("a pin no known plugin requires is cannot-vouch", verdict(resolved(extra=[other])), "cannot vouch")
    fake = Fake()
    expect("a lockfile without the plugin is cannot-vouch",
           verdict(sources=fake, lock_text=lock(hashlib.sha256(fake.blob).hexdigest(), name="image_cropper_x")),
           "cannot vouch")
    expect("a plugin not from pub.dev is cannot-vouch",
           verdict(sources=fake, lock_text=lock(hashlib.sha256(fake.blob).hexdigest(), url="https://pub.example")),
           "cannot vouch")
    expect("an archive that is not the lockfile's is cannot-vouch", verdict(lock_text=lock("0" * 64)), "cannot vouch")
    expect("a Package.swift that does not name the pin is cannot-vouch",
           verdict(sources=Fake(blob=archive(IMAGE_CROPPER_SWIFT.replace("TOCropViewController.git", "Other.git")))),
           "cannot vouch")
    expect("a pin outside the plugin's requirement is cannot-vouch",
           verdict(sources=Fake(blob=archive(IMAGE_CROPPER_SWIFT.replace('from: "3.2.0"', 'from: "4.0.0"')))),
           "cannot vouch")
    expect("a branch requirement is cannot-vouch",
           verdict(sources=Fake(blob=archive(IMAGE_CROPPER_SWIFT.replace('from: "3.2.0"', 'branch: "main"')))),
           "cannot vouch")
    expect("a darwin/ Package.swift is read too",
           verdict(sources=Fake(newer, archive(path="darwin/image_cropper/Package.swift"))),
           [("swift-upstream", "behind-upstream", "3.3.0")])
    expect("unreachable tags are cannot-vouch", verdict(sources=Fake(down=True)), "cannot vouch")
    fake = Fake()
    verdict(sources=fake)
    expect("the tags and archive are asked of the pin's location and the locked plugin version",
           fake.asked, [("image_cropper", "14.0.0"), LOCATION])
    expect("a pin that is not a release version is cannot-vouch", verdict(resolved("3.3")), "cannot vouch")

    def spec_of(text):
        try:
            return requirement(f'.package(url: "{LOCATION}", {text}),', NAME)
        except Unjudgeable:
            return "cannot vouch"
    expect("image_cropper 14.0.0's requirement is up to the next major",
           requirement(IMAGE_CROPPER_SWIFT, NAME), ">= 3.2.0, < 4.0.0")
    expect("every SwiftPM version requirement is read",
           [spec_of(t) for t in ('.upToNextMajor(from: "3.2.0"))', '.upToNextMinor(from: "3.2.0"))',
                                 'exact: "3.2.1")', '.exact("3.2.1"))', '"3.2.0"..<"3.5.0")', '"3.2.0"..."3.5.0")')],
           [">= 3.2.0, < 4.0.0", ">= 3.2.0, < 3.3.0", "= 3.2.1", "= 3.2.1", ">= 3.2.0, < 3.5.0", ">= 3.2.0, <= 3.5.0"])
    expect("a revision or pre-release requirement is not",
           [spec_of(t) for t in ('revision: "abc")', 'from: "3.2.0-beta")')], ["cannot vouch", "cannot vouch"])
    expect("a commented-out dependency is not read",
           spec_of(f'from: "3.2.0"),\n// .package(url: "{LOCATION}", from: "1.0.0"),'), ">= 3.2.0, < 4.0.0")
    expect("an annotated tag names the commit it peels to", release_tags(LS_REMOTE)["1.0.0"],
           "33e4351d2d06efb3af190d02496b3868fb701dbc")
    expect("advisory and pin names meet on lowercase host/owner/repo",
           {package_name("https://github.com/TimOliver/TOCropViewController.git/"),
            package_name("github.com/TimOliver/TOCropViewController")}, {NAME})
    expect("an empty swift answer is no verdict", fetch_checked(lambda: []), None)
    fake = Fake(newer)
    expect("two files holding the same pins, written differently, are judged once",
           (verdict(resolved(), advisories=[advisory("GHSA-hhhh", NAME, "<= 3.3.0")], sources=fake,
                    project=json.dumps(json.loads(resolved()), indent=4)), fake.asked.count(LOCATION)),
           ([("swift", "GHSA-hhhh", "3.3.0"), ("swift-upstream", "behind-upstream", "3.3.0")], 1))
    expect("files whose pins disagree on the revision are cannot-vouch",
           verdict(project=resolved("3.2.0", R320)), "cannot vouch")
    expect("files whose pins disagree on the identity are cannot-vouch",
           verdict(project=resolved().replace('"identity": "tocropviewcontroller"', '"identity": "tocrop"')),
           "cannot vouch")
    expect("files whose pins disagree on the location's spelling are cannot-vouch",
           verdict(project=resolved(location=LOCATION.removesuffix(".git"))), "cannot vouch")
    expect("a file with a pin the other lacks is cannot-vouch",
           verdict(project=resolved(extra=[{"identity": "x", "kind": "remoteSourceControl",
                                            "location": "https://github.com/a/x", "state": {"revision": R274,
                                                                                         "version": "1.0.0"}}])),
           "cannot vouch")
    expect("one file missing is cannot-vouch", verdict(project=MISSING), "cannot vouch")
    expect("every case ran", checked, SELF_TEST_CASES - 1)
    print("self-test: all cases passed" if fails == 0 else f"self-test: {fails} case(s) failed")
    return 1 if fails else 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--self-test"]:
        sys.exit(self_test())
    print("usage: check_swift_packages.py --self-test (dependency_audit.py runs the audit)", file=sys.stderr)
    sys.exit(2)
