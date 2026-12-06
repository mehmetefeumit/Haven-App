# Upgrade fixture: v0.1.19

The stores a v0.1.19 install keeps, written by v0.1.19's own code, for
`haven-core/tests/upgrade_from_release_e2e.rs` (`docs/LAUNCH_GATE.md`,
"Upgrade from the previous release's state"). Throwaway test keys only: the
identities, the SQLCipher keys and every pubkey here were made for this
fixture and name nobody.

- Tag: `v0.1.19` (also `v0.1.18`, the same commit)
- Commit: `7975dc383be5bf853c55fd764bbae711ede01e72`
- Generator: `generator.patch`, applied to that commit (`patch -p1` from the
  repository root). It adds `haven-core/tests/upgrade_world/mod.rs` and
  `haven-core/examples/upgrade_fixture.rs`, byte-identical to the files this
  fixture was committed with; nothing else at the tag was changed.
- Command, from `haven-core/` of a worktree at that commit with the patch
  applied (rustc 1.97.1):

  ```bash
  CARGO_TARGET_DIR=<a build directory of the tag's own> cargo run --example upgrade_fixture -- <new directory>
  ```

  The build directory was used by that worktree alone, so the `haven-core`
  linked is the tag's.

| File | SHA-256 |
|---|---|
| `member/circles-v2.db` | `2b9dd4e35df78ee088a68d4abae31e5af562ba7515de609f902f0ce775175dbc` |
| `member/session-v2.sqlite` | `0ae2ec139f3db9462044c21d7e16ac6f10a62e43a4bf614352321ea31acb00c8` |
| `peer/circles-v2.db` | `41a4f8350c53078341314240dcd7addd7261dae1b7702bbc888452fb04c3127a` |
| `peer/session-v2.sqlite` | `33b99e88900d0ccc29d5a9a40b3cc87e220feda799cd7e1513822b025a087400` |
| `world.json` | `eb55f9af9fe195e17085444e0239c4c093957335041e59b1b70ec7f9e1d9300c` |
| `transcript.json` | `855a226f774190cbd6f038bab94a9871fe75b14d86530b60291a29ed48957b38` |
| `generator.patch` | `3d8cebb164a19b88d22c28ea218ffd2cedb97034414a1374eb691610c1dfc009` |

`member/` is the member's data directory as it stood after its last sync;
`peer/` is the founder's at the end; `transcript.json` holds the three events
the member had not seen, in the order they were made; `world.json` holds the
keys and what the test expects. Never regenerate these files with newer code.

The transcript's two locations passed their NIP-40 `expiration` (228 s after
each was made) minutes after this fixture was written. The test takes each
event in with the drive's clock reading the instant it was made, so the
calendar cannot age it; a receive change that judged them by the wall clock,
or by MDK's own clock, would fail the test at the first location. Fix that
change: regenerating would test the new code against itself. That clock
(`upgrade_world::receive`) was added to the tree's generator after this
fixture was made; these files are `generator.patch`'s.

## Release peer

The mixed-version exchange (`scripts/ci/mixed_version_exchange.sh`) runs
v0.1.19's own code on the founder's stores against the current code while
v0.1.19 is the newest fixture, the previous release: it proves the previous
release's code reads a location and applies a commit the current code writes,
and the reverse, one release back. Once a newer fixture is added this peer is
no longer built: a peer two or more releases behind is not exercised.
`release_peer.env` is its recipe: the commit above, the toolchain v0.1.19
pinned in `scripts/ci/coverage_toolchain.env` (1.97.1), and two patches applied
in order, each adding files only — `generator.patch`, then
`release_peer.patch`, which adds `haven-core/examples/release_peer.rs` and
`haven-core/tests/upgrade_world/peer_protocol.rs`, byte-identical to the files
this recipe was committed with. Its commit must be the one tag `v0.1.19`
peels to on `origin`, checked at every build and run. Built with:

```bash
bash scripts/ci/mixed_version_exchange.sh peers <directory>
```

| File | SHA-256 |
|---|---|
| `release_peer.env` | `d1e49d2a758c79a8f2538268f4ee6078d7f9283b952878a84a989e76a4818cfd` |
| `release_peer.patch` | `f180b14430fe14d42e76f521364e4278e27911173063ac1ab9eb80103badd2e8` |

Never edit either to make the exchange pass: they are v0.1.19's side of it.
