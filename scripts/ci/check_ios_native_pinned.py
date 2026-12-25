"""CI guard: an iOS build compiled exactly the native packages committed.

Flutter's Swift Package Manager integration resolves the remote Swift packages
a plugin's Package.swift names (today image_cropper's TOCropViewController) at
every build, to the newest release that manifest allows, and nothing recorded
which. Two committed Package.resolved files now pin them, because a build
resolves twice into one checkout directory: flutter_tools' prefetch runs
`xcodebuild -resolvePackageDependencies` naming no workspace, so against the
project's pins (Runner.xcodeproj/project.xcworkspace), and the build then
resolves against the workspace's (Runner.xcworkspace). With the same pins in
both, each resolution prefers the same release, and neither rests on how
Xcode reconciles a checkout the other left. A pin the manifests no longer
allow is re-resolved without a word, so this runs after the build and fails
unless:

  - both files pin the same at HEAD, and the copy of each the build left holds
    those pins, by identity, location and revision, none added, removed or
    changed; originHash is not compared, because it hashes the root
    manifests, whose plugin paths Flutter names with each plugin's version;
  - the checkouts Xcode recorded in <SourcePackages>/workspace-state.json are
    exactly those pins, revision for revision, every other dependency is a
    local path (the plugins pub resolved), and nothing is a remote binary
    artifact or a prebuilt;
  - every pod CocoaPods installed, when the build used it, came from a path:
    no spec repo, no :git, :podspec or :http source.

`flutter build ios|ipa` clones into build/ios/SourcePackages under the app
(flutter_tools xcodeproj.dart, swiftPackageCachePath); the launch gate's own
xcodebuild is given the same -clonedSourcePackagesDirPath.

Usage:
  python3 -I scripts/ci/check_ios_native_pinned.py <SourcePackages dir>
  python3 -I scripts/ci/check_ios_native_pinned.py --self-test

Exit: 0 pinned; 1 a drift or a refused source; 2 a file the check needs is
absent or unreadable.
"""

import contextlib
import io
import json
import os
import re
import subprocess
import sys
import tempfile

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
WORKSPACE_RESOLVED = "haven/ios/Runner.xcworkspace/xcshareddata/swiftpm/Package.resolved"
PROJECT_RESOLVED = "haven/ios/Runner.xcodeproj/project.xcworkspace/xcshareddata/swiftpm/Package.resolved"
RESOLVED_FILES = (WORKSPACE_RESOLVED, PROJECT_RESOLVED)
PODFILE = "haven/ios/Podfile"
PODFILE_LOCK = "haven/ios/Podfile.lock"
REVISION = re.compile(r"[0-9a-f]{40}")
HOW_TO_BUMP = f"bump the pins in {WORKSPACE_RESOLVED} and {PROJECT_RESOLVED} as haven/DEVELOPMENT.md describes"


class CannotVouch(Exception):
    pass


def load_json(text, what):
    try:
        return json.loads(text)
    except ValueError as e:
        raise CannotVouch(f"{what} is not JSON") from e


def pins(text, what):
    """{identity: (location, revision, version)} of a Package.resolved, and the
    pins refused for not being remote git ones."""
    doc = load_json(text, what)
    if not isinstance(doc, dict) or doc.get("version") not in (2, 3) or not isinstance(doc.get("pins"), list):
        raise CannotVouch(f"{what} is not a version 2 or 3 Package.resolved")
    out, refused = {}, []
    for pin in doc["pins"]:
        state = pin.get("state") if isinstance(pin, dict) else None
        if not isinstance(state, dict) or not all(isinstance(pin.get(k), str) for k in ("identity", "kind", "location")):
            raise CannotVouch(f"{what} holds a pin without an identity, kind, location and state")
        identity = pin["identity"]
        if identity in out:
            raise CannotVouch(f"{what} pins {identity} twice")
        if pin["kind"] != "remoteSourceControl":
            refused.append(f"{what} pins {identity} as {pin['kind']}; only a remote git pin is accepted")
            continue
        if not REVISION.fullmatch(str(state.get("revision"))):
            raise CannotVouch(f"{what} pins {identity} to no full revision")
        out[identity] = (pin["location"], state["revision"], state.get("version"))
    return out, refused


def checkouts(text, what):
    """{identity: (location, revision)} of the remote checkouts a SwiftPM
    workspace-state.json records, and what it holds that is refused."""
    doc = load_json(text, what)
    obj = doc.get("object") if isinstance(doc, dict) else None
    if not isinstance(obj, dict) or doc.get("version") not in (5, 6, 7) or not isinstance(obj.get("dependencies"), list):
        raise CannotVouch(f"{what} is not a version 5, 6 or 7 workspace state")
    out, refused = {}, []
    try:
        for dep in obj["dependencies"]:
            ref, state = dep["packageRef"], dep["state"]
            identity, kind, name = ref["identity"], ref["kind"], state["name"]
            if kind == "fileSystem" and name in ("fileSystem", "local"):
                continue
            if kind == "remoteSourceControl" and name in ("sourceControlCheckout", "checkout"):
                out[identity] = (ref["location"], state["checkoutState"]["revision"])
                continue
            refused.append(f"{what} holds {identity} as a {kind} dependency in state {name}; only a remote git checkout or a local path is accepted")
        for artifact in obj.get("artifacts", []):
            if artifact["source"]["type"] != "local":
                refused.append(f"{what} holds a {artifact['source']['type']} binary artifact of {artifact['packageRef']['identity']}")
        for prebuilt in obj.get("prebuilts", []):
            refused.append(f"{what} holds a prebuilt of {prebuilt['identity']}")
    except (KeyError, TypeError) as e:
        raise CannotVouch(f"{what} holds an entry of an unknown shape") from e
    return out, refused


def pod_sources(text):
    """What a Podfile.lock says CocoaPods took from anywhere but a path."""
    sections, current = {}, None
    for line in text.splitlines():
        if not line.strip():
            continue
        if not line.startswith(" "):
            current = line.split(":", 1)[0]
            sections[current] = []
        elif current is None:
            raise CannotVouch(f"{PODFILE_LOCK} starts inside a section")
        else:
            sections[current].append(line)
    if "PODS" not in sections or "EXTERNAL SOURCES" not in sections:
        raise CannotVouch(f"{PODFILE_LOCK} has no PODS or no EXTERNAL SOURCES")
    refused = [f"{PODFILE_LOCK} has a {s} section; every pod must come from a path"
               for s in ("SPEC REPOS", "CHECKOUT OPTIONS") if s in sections]
    external, name = {}, None
    for line in sections["EXTERNAL SOURCES"]:
        m = re.fullmatch(r'  ("?)([^\s"][^"]*)\1:', line)
        if m:
            name = m.group(2)
            external[name] = []
        elif name is not None and (m := re.fullmatch(r"    (:[a-z_]+): .*", line)):
            external[name].append(m.group(1))
        else:
            raise CannotVouch(f"{PODFILE_LOCK} has an EXTERNAL SOURCES line of an unknown shape")
    for pod, keys in sorted(external.items()):
        if keys != [":path"]:
            refused.append(f"{PODFILE_LOCK} takes {pod} from {' '.join(keys) or 'nothing'}, not a path")
    for line in sections["PODS"]:
        m = re.match(r'  - "?([^\s"/(]+)', line)
        if m and m.group(1) not in external:
            refused.append(f"{PODFILE_LOCK} installs {m.group(1)}, which no path names")
    return sorted(set(refused))


def show(pin):
    location, revision, version = pin
    return f"{version or 'no version'} at {revision} from {location}"


def compare(committed, built, what, against="HEAD"):
    """Every way the pins in `built` differ from the committed pins."""
    out = []
    for identity in sorted(set(committed) | set(built)):
        want, got = committed.get(identity), built.get(identity)
        if want is None:
            out.append(f"{what} pins {identity} ({show(got)}), which {against} does not")
        elif got is None:
            out.append(f"{what} does not pin {identity}, which {against} pins ({show(want)})")
        elif want[:2] != got[:2]:
            out.append(f"{what} pins {identity} to {show(got)}; {against} pins {show(want)}")
    return out


def compare_checkouts(committed, checked_out):
    """Every way the checkouts Xcode recorded differ from the committed pins."""
    out = []
    for identity in sorted(set(committed) | set(checked_out)):
        want, got = committed.get(identity), checked_out.get(identity)
        if want is None:
            out.append(f"Xcode checked out {identity} at {got[1]} from {got[0]}, which HEAD does not pin")
        elif got is None:
            out.append(f"Xcode checked out no {identity}, which HEAD pins ({show(want)})")
        elif want[:2] != got:
            out.append(f"Xcode checked out {identity} at {got[1]} from {got[0]}; HEAD pins {show(want)}")
    return out


def read_inputs(root, source_packages):
    """({file: (HEAD's text, the build's text)}, workspace-state.json, Podfile.lock or None)."""
    def read(path, what):
        try:
            with open(path, encoding="utf-8") as fh:
                return fh.read()
        except OSError as e:
            raise CannotVouch(f"{what} cannot be read; this check runs after an iOS build") from e

    resolved = {}
    for rel in RESOLVED_FILES:
        shown = subprocess.run(["git", "-C", root, "show", f"HEAD:{rel}"], capture_output=True, text=True, check=False)
        if shown.returncode != 0:
            raise CannotVouch(f"HEAD has no {rel}")
        resolved[rel] = (shown.stdout, read(os.path.join(root, rel), f"the build's {rel}"))
    state = os.path.join(source_packages, "workspace-state.json")
    lock = None
    if os.path.exists(os.path.join(root, PODFILE)) or os.path.exists(os.path.join(root, PODFILE_LOCK)):
        lock = read(os.path.join(root, PODFILE_LOCK), f"{PODFILE_LOCK}, which the build's {PODFILE} needs,")
    return resolved, read(state, state), lock


def check(root, source_packages):
    resolved, state_text, lock_text = read_inputs(root, source_packages)
    problems, committed = [], None
    for rel in RESOLVED_FILES:
        head, refused = pins(resolved[rel][0], f"HEAD's {rel}")
        problems += refused
        if committed is None:
            committed = head
        else:
            problems += compare(committed, head, f"HEAD's {rel}", f"HEAD's {WORKSPACE_RESOLVED}")
    for rel in RESOLVED_FILES:
        built, refused = pins(resolved[rel][1], f"the build's {rel}")
        problems += refused + compare(committed, built, f"the build's {rel}")
    checked_out, refused = checkouts(state_text, "workspace-state.json")
    problems += refused + compare_checkouts(committed, checked_out)
    if lock_text is not None:
        problems += pod_sources(lock_text)
    for p in problems:
        print(f"FAIL {p}", file=sys.stderr)
    if problems:
        print(f"the iOS build did not compile the committed native pins; {HOW_TO_BUMP}", file=sys.stderr)
        return 1
    for identity, pin in sorted(committed.items()):
        print(f"pinned and checked out: {identity} {show(pin)}")
    print("CocoaPods: every pod from a path" if lock_text is not None else "CocoaPods: not used")
    return 0


def self_test():
    toc = "https://github.com/TimOliver/TOCropViewController.git"
    v330, v320, v274 = ("3.3.0", "ed49bd95ed34debf02968fe1ec0d9bdb3577ba93"), \
        ("3.2.0", "9782ecf30b5d16dfc95c89c939180adf457a2e82"), ("2.7.4", "a634cb7cdfd580006e79a6e74e64417fe9e9783b")

    # The shape Xcode writes (SwiftPM ResolvedPackagesStore.swift, V3, sorted
    # keys); originHash is Xcode's own and is not compared.
    def resolved(*entries, origin=None):
        doc = {"pins": [{"identity": i, "kind": k, "location": loc, "state": {"revision": r, "version": v}}
                        for i, k, loc, (v, r) in entries], "version": 3}
        if origin:
            doc["originHash"] = origin
        return json.dumps(doc, indent=2, sort_keys=True, separators=(",", " : ")) + "\n"

    toc_pin = ("tocropviewcontroller", "remoteSourceControl", toc)
    plugins = ("flutterframework", "fluttergeneratedpluginswiftpackage", "image_cropper", "image_picker_ios")

    # The shape SwiftPM writes (Workspace+State.swift, V7): the plugins as
    # local paths, the one remote package as a checkout, as the launch gate's
    # "Resolved source packages" lists them (run 50590032925).
    def state(remotes=((toc, v330[1]),), artifacts=(), prebuilts=(), extra=(), version=7):
        deps = [{"basedOn": None, "packageRef": {"identity": p, "kind": "fileSystem", "name": p,
                                                 "location": f"/Users/runner/work/Haven-App/Haven-App/haven/ios/Flutter/ephemeral/Packages/.packages/{p}"},
                 "state": {"name": "fileSystem", "path": f"/Users/runner/work/Haven-App/Haven-App/haven/ios/Flutter/ephemeral/Packages/.packages/{p}"},
                 "subpath": p} for p in plugins]
        for location, revision in remotes:
            deps.append({"basedOn": None, "packageRef": {"identity": "tocropviewcontroller", "kind": "remoteSourceControl",
                                                         "location": location, "name": "TOCropViewController"},
                         "state": {"checkoutState": {"revision": revision, "version": "3.3.0"}, "name": "sourceControlCheckout"},
                         "subpath": "TOCropViewController"})
        doc = {"object": {"artifacts": list(artifacts), "dependencies": deps + list(extra)}, "version": version}
        if version == 7:
            doc["object"]["prebuilts"] = list(prebuilts)
        return json.dumps(doc, indent=2, sort_keys=True)

    # Haven's Podfile.lock shape (flutter/gallery's ios/Podfile.lock for the
    # path pods; AppFlowy's for SPEC REPOS).
    lock = ("PODS:\n  - Flutter (1.0.0)\n  - rust_lib_haven (0.0.1):\n    - Flutter\n\nDEPENDENCIES:\n"
            "  - Flutter (from `Flutter`)\n  - rust_lib_haven (from `.symlinks/plugins/rust_lib_haven/ios`)\n\n"
            "EXTERNAL SOURCES:\n  Flutter:\n    :path: Flutter\n  rust_lib_haven:\n"
            '    :path: ".symlinks/plugins/rust_lib_haven/ios"\n\nSPEC CHECKSUMS:\n'
            "  Flutter: f04841e97a9d0b0a8025694d0796dd46242b2854\n  rust_lib_haven: 0f6d3b0e3c5e1e6bd5f4a8c2b1d6f6c1c0a1b2c3\n\n"
            "PODFILE CHECKSUM: 70d9d25280d0dd177a5f637cdb0f0b0b12c6a189\n\nCOCOAPODS: 1.16.2\n")
    trunk = lock.replace("  - rust_lib_haven (0.0.1):\n", "  - rust_lib_haven (0.0.1):\n    - TOCropViewController\n"
                         "  - TOCropViewController (2.7.4)\n").replace(
        "EXTERNAL SOURCES:", "SPEC REPOS:\n  trunk:\n    - TOCropViewController\n\nEXTERNAL SOURCES:")
    git_pod = lock.replace('    :path: ".symlinks/plugins/rust_lib_haven/ios"\n',
                           "    :commit: a634cb7cdfd580006e79a6e74e64417fe9e9783b\n    :git: https://github.com/x/rust_lib_haven.git\n"
                           ) + "\nCHECKOUT OPTIONS:\n  rust_lib_haven:\n    :commit: a634cb7cdfd580006e79a6e74e64417fe9e9783b\n" \
                               "    :git: https://github.com/x/rust_lib_haven.git\n"

    fails = 0

    def expect(label, got, want):
        nonlocal fails
        if got == want:
            print("  ok   " + label)
        else:
            print(f"  FAIL {label}: got {got!r}, want {want!r}")
            fails += 1

    same = object()

    def run(committed=resolved(toc_pin + (v330,)), built=resolved(toc_pin + (v330,), origin="1" * 64),
            ws=state(), podfile_lock=lock, podfile=True, sp_name="SourcePackages",
            committed_project=same, built_project=same):
        """(exit code, stderr) of check() on a scratch repository whose HEAD
        commits `committed` as both pin files (`committed_project` for the
        project's, when given) and whose build left `built` (`built_project`);
        None for a file leaves it absent."""
        with tempfile.TemporaryDirectory() as d:
            def put(rel, text):
                os.makedirs(os.path.dirname(os.path.join(d, rel)), exist_ok=True)
                with open(os.path.join(d, rel), "w", encoding="utf-8") as fh:
                    fh.write(text)
            git = ["git", "-C", d, "-c", "user.name=t", "-c", "user.email=t@invalid", "-c", "commit.gpgsign=false"]
            subprocess.run(git + ["init", "-q"], check=True)
            put("README", "x\n")
            head = {WORKSPACE_RESOLVED: committed, PROJECT_RESOLVED: committed if committed_project is same else committed_project}
            after = {WORKSPACE_RESOLVED: built, PROJECT_RESOLVED: built if built_project is same else built_project}
            for rel, text in head.items():
                if text is not None:
                    put(rel, text)
            subprocess.run(git + ["add", "-A"], check=True)
            subprocess.run(git + ["commit", "-q", "-m", "fixture"], check=True)
            for rel, text in after.items():
                if text is not None:
                    put(rel, text)
                elif os.path.exists(os.path.join(d, rel)):
                    os.remove(os.path.join(d, rel))
            os.makedirs(os.path.join(d, "haven/build/ios", sp_name))
            if ws is not None:
                put(os.path.join("haven/build/ios", sp_name, "workspace-state.json"), ws)
            if podfile:
                put(PODFILE, "platform :ios, '15.0'\n")
            if podfile_lock is not None:
                put(PODFILE_LOCK, podfile_lock)
            err = io.StringIO()
            with contextlib.redirect_stderr(err), contextlib.redirect_stdout(io.StringIO()):
                try:
                    rc = check(d, os.path.join(d, "haven/build/ios/SourcePackages"))
                except CannotVouch as e:
                    print(f"ERROR {e}", file=sys.stderr)
                    rc = 2
            return rc, err.getvalue()

    def expect_rc(label, want_rc, needle, **files):
        """`want_rc`, and for a failure, stderr naming `needle`: a case that
        fails for another reason than its label proves nothing."""
        rc, err = run(**files)
        expect(label, (rc, needle in err if want_rc else True), (want_rc, True))

    remote_artifact = {"kind": "xcframework", "packageRef": {"identity": "tocropviewcontroller", "kind": "remoteSourceControl",
                                                             "location": toc, "name": "TOCropViewController"},
                       "path": "/x/B.xcframework", "source": {"checksum": "ab", "type": "remote", "url": "https://example.invalid/B.zip"},
                       "targetName": "B"}
    local_artifact = dict(remote_artifact, source={"type": "local"})
    swift_log = ("swift-log", "remoteSourceControl", "https://github.com/apple/swift-log.git",
                 ("1.6.4", "ce592ae52f982c847a4efc0dd881cc9eb32d29f2"))
    registry = ("mona.linkedlist", "registry", "", ("1.0.0", "0" * 40))
    local_git = ("tocropviewcontroller", "localSourceControl", "/tmp/TOC", v330)
    edited = {"basedOn": None, "packageRef": {"identity": "x", "kind": "remoteSourceControl", "location": toc, "name": "x"},
              "state": {"name": "edited", "path": "/tmp/x"}, "subpath": "x"}
    download = {"basedOn": None, "packageRef": {"identity": "mona.x", "kind": "registry", "location": "mona.x", "name": "x"},
                "state": {"name": "registryDownload", "version": "1.0.0"}, "subpath": "mona/x"}
    rust_path = '    :path: ".symlinks/plugins/rust_lib_haven/ios"'

    expect_rc("the committed pin, built and checked out, passes whatever originHash the build wrote", 0, "")
    expect_rc("a v2 Package.resolved with the same pins passes", 0, "",
              built=resolved(toc_pin + (v330,)).replace('"version" : 3', '"version" : 2'))
    expect_rc("a v6 workspace state passes", 0, "", ws=state(version=6))
    expect_rc("a local binary artifact (a path inside a pinned checkout) passes", 0, "", ws=state(artifacts=[local_artifact]))
    expect_rc("a build without CocoaPods passes", 0, "", podfile=False, podfile_lock=None)
    expect_rc("an older pin the build honoured passes (canary 1)", 0, "", committed=resolved(toc_pin + (v320,)),
              built=resolved(toc_pin + (v320,), origin="2" * 64), ws=state(remotes=((toc, v320[1]),)))

    rc, err = run(committed=resolved(toc_pin + (v274,)))
    expect("a pin the build re-resolved fails (canary 2)", rc, 1)
    expect("its message names what the build resolved and what is pinned",
           all(f"the build's {rel} pins tocropviewcontroller to 3.3.0 at {v330[1]} from {toc}; HEAD pins 2.7.4 at {v274[1]} from {toc}" in err
               for rel in RESOLVED_FILES), True)
    expect("and what Xcode checked out", f"Xcode checked out tocropviewcontroller at {v330[1]} from {toc}; HEAD pins 2.7.4" in err, True)
    expect("and how to bump the pin", HOW_TO_BUMP in err, True)
    expect_rc("the committed pin is read from HEAD, not the file the build rewrote", 1, f"Xcode checked out tocropviewcontroller at {v330[1]}",
              committed=resolved(toc_pin + (v274,)), built=resolved(toc_pin + (v274,)))
    expect_rc("a checkout at another revision than both files fails", 1, f"Xcode checked out tocropviewcontroller at {v320[1]}",
              ws=state(remotes=((toc, v320[1]),)))
    expect_rc("a checkout from another location fails", 1, "from https://github.com/attacker/TOCropViewController.git;",
              ws=state(remotes=(("https://github.com/attacker/TOCropViewController.git", v330[1]),)))
    expect_rc("a pin moved to another location fails", 1, f"the build's {WORKSPACE_RESOLVED} pins tocropviewcontroller to 3.3.0 at",
              built=resolved(("tocropviewcontroller", "remoteSourceControl", "https://example.invalid/TOC.git", v330)))
    expect_rc("a package the build added fails", 1, f"the build's {WORKSPACE_RESOLVED} pins swift-log",
              built=resolved(toc_pin + (v330,), swift_log))
    expect_rc("a pinned package the build dropped fails", 1, f"the build's {WORKSPACE_RESOLVED} does not pin tocropviewcontroller",
              built=resolved())
    expect_rc("a project pin unlike the workspace's at HEAD fails", 1,
              f"HEAD's {PROJECT_RESOLVED} pins tocropviewcontroller to 3.2.0 at {v320[1]} from {toc}; HEAD's {WORKSPACE_RESOLVED} pins 3.3.0",
              committed_project=resolved(toc_pin + (v320,)))
    expect_rc("a project file at HEAD pinning one more package fails", 1, f"HEAD's {PROJECT_RESOLVED} pins swift-log",
              committed_project=resolved(toc_pin + (v330,), swift_log), built_project=resolved(toc_pin + (v330,)))
    expect_rc("the project's pin the build rewrote fails though the workspace's held", 1,
              f"the build's {PROJECT_RESOLVED} pins tocropviewcontroller to 3.2.0", built_project=resolved(toc_pin + (v320,)))
    expect_rc("the workspace's pin the build rewrote fails though the project's held", 1,
              f"the build's {WORKSPACE_RESOLVED} pins tocropviewcontroller to 3.2.0",
              built=resolved(toc_pin + (v320,)), built_project=resolved(toc_pin + (v330,)))
    expect_rc("a project file the build emptied fails", 1, f"the build's {PROJECT_RESOLVED} does not pin tocropviewcontroller",
              built_project=resolved())
    expect_rc("a pin no checkout matches fails", 1, "Xcode checked out no tocropviewcontroller", ws=state(remotes=()))
    expect_rc("a registry pin is refused", 1, "pins mona.linkedlist as registry",
              committed=resolved(toc_pin + (v330,), registry), built=resolved(toc_pin + (v330,), registry))
    expect_rc("a registry pin in HEAD's project file alone is refused", 1, f"HEAD's {PROJECT_RESOLVED} pins mona.linkedlist as registry",
              committed_project=resolved(toc_pin + (v330,), registry), built_project=resolved(toc_pin + (v330,)))
    expect_rc("a local git pin is refused", 1, "pins tocropviewcontroller as localSourceControl",
              committed=resolved(local_git), built=resolved(local_git), ws=state(remotes=()))
    expect_rc("an edited dependency is refused", 1, "holds x as a remoteSourceControl dependency in state edited", ws=state(extra=[edited]))
    expect_rc("a registry download is refused", 1, "holds mona.x as a registry dependency", ws=state(extra=[download]))
    expect_rc("a remote binary artifact is refused", 1, "a remote binary artifact of tocropviewcontroller",
              ws=state(artifacts=[remote_artifact]))
    expect_rc("a prebuilt is refused", 1, "a prebuilt of swift-syntax", ws=state(prebuilts=[{"identity": "swift-syntax"}]))
    expect_rc("a pod from a spec repo is refused", 1, "has a SPEC REPOS section", podfile_lock=trunk)
    expect_rc("a trunk pod is named as coming from no path", 1, "installs TOCropViewController, which no path names", podfile_lock=trunk)
    expect_rc("a pod from git is refused", 1, "takes rust_lib_haven from :commit :git", podfile_lock=git_pod)
    expect_rc("a git pod's CHECKOUT OPTIONS are refused", 1, "has a CHECKOUT OPTIONS section", podfile_lock=git_pod)
    expect_rc("a pod from a podspec is refused", 1, "takes rust_lib_haven from :podspec",
              podfile_lock=lock.replace(rust_path, "    :podspec: https://example.invalid/x.podspec"))
    expect_rc("a pod from an http archive is refused", 1, "takes rust_lib_haven from :http",
              podfile_lock=lock.replace(rust_path, "    :http: https://example.invalid/x.zip"))
    expect_rc("a pod no external source names is refused", 1, "installs Other, which no path names",
              podfile_lock=lock.replace("  - Flutter (1.0.0)\n", "  - Flutter (1.0.0)\n  - Other (1.0.0)\n"))
    expect_rc("a Podfile.lock is read even without the Podfile", 1, "has a SPEC REPOS section", podfile=False, podfile_lock=trunk)
    expect("a quoted pod name is read", pod_sources(lock.replace("  rust_lib_haven:\n", '  "rust_lib_haven":\n')), [])

    expect_rc("no committed workspace Package.resolved cannot vouch", 2, f"HEAD has no {WORKSPACE_RESOLVED}",
              committed=None, committed_project=resolved(toc_pin + (v330,)))
    expect_rc("no committed project Package.resolved cannot vouch", 2, f"HEAD has no {PROJECT_RESOLVED}", committed_project=None)
    expect_rc("no workspace Package.resolved after the build cannot vouch", 2, f"the build's {WORKSPACE_RESOLVED} cannot be read",
              built=None, built_project=resolved(toc_pin + (v330,)))
    expect_rc("no project Package.resolved after the build cannot vouch", 2, f"the build's {PROJECT_RESOLVED} cannot be read",
              built_project=None)
    expect_rc("no workspace state cannot vouch", 2, "workspace-state.json cannot be read", ws=None)
    expect_rc("a workspace state somewhere else cannot vouch", 2, "workspace-state.json cannot be read", sp_name="Elsewhere")
    expect_rc("a Podfile without its lock cannot vouch", 2, f"{PODFILE_LOCK}, which the build's {PODFILE} needs, cannot be read",
              podfile_lock=None)
    expect_rc("an unknown Package.resolved version cannot vouch", 2, "is not a version 2 or 3 Package.resolved",
              built=resolved(toc_pin + (v330,)).replace('"version" : 3', '"version" : 4'))
    expect_rc("an unknown workspace state version cannot vouch", 2, "is not a version 5, 6 or 7 workspace state", ws=state(version=8))
    expect_rc("a workspace state that is not an object cannot vouch", 2, "is not a version 5, 6 or 7 workspace state", ws="[]")
    expect_rc("a workspace state entry of another shape cannot vouch", 2, "holds an entry of an unknown shape",
              ws='{"object": {"dependencies": [{}]}, "version": 7}')
    expect_rc("a pin with a short revision cannot vouch", 2, "pins tocropviewcontroller to no full revision",
              built=resolved(toc_pin + (("3.3.0", "ed49bd95"),)))
    expect_rc("a Package.resolved that is not JSON cannot vouch", 2, "is not JSON", built="{")
    expect_rc("a Podfile.lock without PODS cannot vouch", 2, "has no PODS", podfile_lock="COCOAPODS: 1.16.2\n")
    expect_rc("a Podfile.lock line of another shape cannot vouch", 2, "EXTERNAL SOURCES line of an unknown shape",
              podfile_lock=lock.replace("  Flutter:\n    :path: Flutter\n", "  Flutter:\n      :path: Flutter\n"))

    print(f"self-test: {'FAILED' if fails else 'passed'}")
    return 1 if fails else 0


def main(argv):
    if argv == ["--self-test"]:
        return self_test()
    if len(argv) != 1 or argv[0].startswith("-"):
        print("usage: check_ios_native_pinned.py <SourcePackages dir> | --self-test", file=sys.stderr)
        return 2
    try:
        return check(REPO_ROOT, argv[0])
    except CannotVouch as e:
        print(f"ERROR {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
