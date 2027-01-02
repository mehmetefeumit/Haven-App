//! A member still on the previous release follows what this build sends, and
//! this build follows what it sends back: the mixed-version half of the
//! upgrade proof (`docs/LAUNCH_GATE.md`, "Upgrade from the previous release's
//! state"). `upgrade_from_release_e2e` proves this build reads what a release
//! left; only this runs a release's own code on what this build makes.
//!
//! ```text
//! mixed_version_exchange <fixture dir> <release peer>
//! mixed_version_exchange --this-build <release peer>
//! ```
//!
//! Opens the fixture's member with this build, takes in its transcript, and
//! exchanges with the founder's stores, which only the release's peer
//! (`examples/release_peer.rs` built from the tag,
//! `scripts/ci/mixed_version_exchange.sh`) opens:
//!
//! - (a) this build seals a location, and the release reads that fix;
//! - (b) this build commits, and the release applies it to the same epoch;
//! - (c) this build seals in that epoch, and the release reads it;
//! - (d) the release seals, and this build reads it;
//! - (e) the release commits a relay change, and this build applies it;
//! - (f) this build seals after it, and the release reads it.
//!
//! `--this-build` runs the same exchange on a world this build makes, with
//! this build's peer, so neither side rots between releases. Every event is
//! taken in on a clock reading the instant it was made, as
//! `upgrade_from_release_e2e` does, and only once it passes `Event::verify()`
//! on the side that takes it in, as the app's relay boundary admits it. Run by
//! `scripts/ci/mixed_version_exchange.sh`; the exit code is the verdict. It
//! prints step names, and its own failures print fixed text; the world helpers
//! it calls panic with the error's `Debug`: Haven's redacted rendering, or a
//! keyring, encoding or I/O error that names no key, id or fix. Keys, ids and
//! fixes stay in the scratch files and pipes (Security Rule 15).

#[path = "../tests/upgrade_world/peer_protocol.rs"]
mod peer_protocol;
#[path = "../tests/upgrade_world/mod.rs"]
mod upgrade_world;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use haven_core::circle::rotation::ROTATION_MIN_EPOCH_AGE_SECS;
use haven_core::circle::RepairOutcome;
use haven_core::nostr::mls::types::GroupId;
use haven_core::relay::dial_witness::DialWatch;
use nostr::prelude::{Event, Keys};
use peer_protocol::{or_fail, Changed, Received, Taken};
use upgrade_world::{
    carries, copy_tree, dialled_only_loopback, hold_time, install_keyring, Fix, Member, Relays,
    World, INBOX, MEMBER_DIR, PEER_DIR, RELAY, TRANSCRIPT_FILE, WORLD_FILE,
};

const SEALED_FIRST: Fix = Fix {
    latitude: 4.321_987,
    longitude: -7.654_321,
};
const AFTER_COMMIT: Fix = Fix {
    latitude: -5.432_198,
    longitude: 6.543_219,
};
const RELEASE_SEALED: Fix = Fix {
    latitude: 7.890_123,
    longitude: -8.901_234,
};
const AFTER_RELAYS: Fix = Fix {
    latitude: -9.012_345,
    longitude: 10.123_456,
};

/// The founder's stores, opened only by the release's own peer.
struct Release {
    bin: PathBuf,
    world: PathBuf,
    dir: PathBuf,
    scratch: PathBuf,
}

impl Release {
    fn run(&self, step: &str, args: &[&str]) -> Vec<u8> {
        let out = or_fail(
            Command::new(&self.bin)
                .arg(&self.world)
                .arg(&self.dir)
                .args(args)
                .stdin(Stdio::null())
                .output(),
            "the release's peer starts",
        );
        // Its stderr is the peer's own fixed text or a world helper's panic,
        // neither of which prints a payload.
        assert!(
            out.status.success(),
            "({step}) the release's code failed on it: its peer exited {}; its stderr follows\n{}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
    }

    /// What the release made of `events`, each of which its own nostr code
    /// admitted.
    fn receive(&self, step: &str, events: &[&Event]) -> Received {
        let file = self.scratch.join("events.json");
        or_fail(
            std::fs::write(&file, or_fail(serde_json::to_vec(events), "json")),
            "the events file",
        );
        let path = file.to_str().expect("a UTF-8 scratch path");
        let got: Received = or_fail(
            serde_json::from_slice(&self.run(step, &["receive", path])),
            &format!("({step}) the release's peer printed no report this build reads"),
        );
        assert!(
            !got.taken
                .iter()
                .flatten()
                .any(|result| matches!(result, Taken::Unverified)),
            "({step}) the release's nostr code refused this build's event as the app's relay \
             boundary does: its id or its signature does not verify"
        );
        got
    }

    fn seal(&self, step: &str, fix: Fix) -> Event {
        let (latitude, longitude) = (fix.latitude.to_string(), fix.longitude.to_string());
        admitted(
            step,
            or_fail(
                Event::from_json(self.run(step, &["seal", &latitude, &longitude])),
                &format!("({step}) the release's peer printed no event this build reads"),
            ),
        )
    }

    fn relays(&self, step: &str, relays: &[&str]) -> Changed {
        let mut args = vec!["relays"];
        args.extend_from_slice(relays);
        or_fail(
            serde_json::from_slice(&self.run(step, &args)),
            &format!("({step}) the release's peer printed no report this build reads"),
        )
    }
}

/// `event`, once this build's relay boundary would admit it (Security Rule
/// 16: `verify`, the id and the signature, never one alone).
fn admitted(step: &str, event: Event) -> Event {
    assert!(
        event.verify().is_ok(),
        "({step}) this build refused the release's event as the app's relay boundary does: \
         its id or its signature does not verify"
    );
    event
}

/// Why `taken` holds no location `sender` sealed at `fix` in `epoch`, read
/// by the release's own parser.
fn read_fix(taken: &[Taken], sender: &str, fix: Fix, epoch: u64) -> Result<(), &'static str> {
    let mut why = "it decrypted no location from this build: a kind-445 it could not open, \
                   or an inner event it does not take as a location";
    for result in taken {
        match result {
            Taken::Location {
                sender: from,
                epoch: at,
                point,
            } if from == sender => {
                let Some(point) = point else {
                    return Err("it decrypted the message and read no location from it: \
                                the inner event's kind or its content changed");
                };
                if (point.latitude - fix.latitude).abs() >= 1e-9
                    || (point.longitude - fix.longitude).abs() >= 1e-9
                {
                    return Err("it parsed another fix from the inner payload");
                }
                if *at != epoch {
                    return Err("it read the location at another epoch");
                }
                return Ok(());
            }
            Taken::Unrecoverable => why = "its engine marked the circle unrecoverable",
            Taken::Invalidated => why = "its engine withdrew what it had taken in",
            _ => {}
        }
    }
    Err(why)
}

/// (a), (c), (f): the release reads `fix` from this build at `epoch`, and
/// keeps it as the pin its map shows.
fn release_reads(step: &str, got: &Received, sender: &str, fix: Fix, epoch: u64) {
    let [taken] = got.taken.as_slice() else {
        panic!("({step}) the release's peer reported another number of events");
    };
    if let Err(why) = read_fix(taken, sender, fix, epoch) {
        panic!("({step}) the release did not read the fix this build sealed: {why}");
    }
    assert!(
        got.last_known.iter().any(|pin| pin.sender == sender
            && (pin.point.latitude - fix.latitude).abs() < 1e-9
            && (pin.point.longitude - fix.longitude).abs() < 1e-9),
        "({step}) the release read the fix this build sealed and kept no pin of it"
    );
}

/// The commit a user of this build makes here: the member is no admin, so
/// the epoch-rotation repair (a self-update, the shape of the post-join one
/// every joiner makes). Its gates want a day of quiet since the last epoch
/// change, so it is asked for as of a day ahead.
async fn commit(member: &Member, group: &GroupId, nostr_group_id: &[u8; 32]) -> Event {
    let now = or_fail(
        u64::try_from(haven_core::util::unix_now_secs()),
        "after 1970",
    );
    let asked = or_fail(
        member
            .circle()
            .repair_epoch_rotation(group, now + ROTATION_MIN_EPOCH_AGE_SECS + 60)
            .await,
        "(b) this build's repair failed",
    );
    assert!(
        matches!(asked, RepairOutcome::Scheduled),
        "(b) this build declined or deferred the repair"
    );
    let charged = || {
        or_fail(
            member.circle().circle_rotation_state(nostr_group_id),
            "(b) the repair's record is read",
        )
        .last_rotation_at_ms
        .is_some()
    };
    assert!(!charged(), "(b) a repair was confirmed before this one");
    let made = member.acknowledged(group, &[RELAY]).await;
    // Kept only when the self-update MDK reports made is the one asked for.
    assert!(charged(), "(b) the commit made was not the repair");
    made
}

#[allow(clippy::too_many_lines)]
async fn exchange(fixture: &Path, bin: &Path) {
    let world: World = or_fail(
        serde_json::from_slice(&or_fail(
            std::fs::read(fixture.join(WORLD_FILE)),
            "the world file",
        )),
        "the world",
    );
    let transcript: Vec<Event> = or_fail(
        serde_json::from_slice(&or_fail(
            std::fs::read(fixture.join(TRANSCRIPT_FILE)),
            "the transcript file",
        )),
        "the transcript",
    );
    let scratch = or_fail(tempfile::TempDir::new(), "scratch");
    copy_tree(fixture, &scratch.path().join("fixture"));
    let release = Release {
        bin: bin.to_path_buf(),
        world: fixture.join(WORLD_FILE),
        dir: scratch.path().join("fixture").join(PEER_DIR),
        scratch: scratch.path().to_path_buf(),
    };
    let member_keys = or_fail(Keys::parse(&world.member_secret_hex), "the member's key");
    let member_hex = member_keys.public_key().to_hex();
    let founder_hex = or_fail(Keys::parse(&world.peer_secret_hex), "the founder's key")
        .public_key()
        .to_hex();
    let group = GroupId::new(or_fail(hex::decode(&world.mls_group_id_hex), "hex"));
    let nostr_group_id: [u8; 32] = or_fail(
        or_fail(hex::decode(&world.nostr_group_id_hex), "hex").try_into(),
        "32 bytes",
    );
    install_keyring(&world.mls_key_hex);
    let member_dir = scratch.path().join("fixture").join(MEMBER_DIR);
    let member = Member::open(
        &member_dir,
        &member_keys,
        &world.circles_key_hex,
        &Relays::default(),
    )
    .await;
    for event in transcript {
        let _ = member.receive(&admitted("transcript", event)).await;
    }
    let at_start = member.epoch(&group);
    assert!(
        at_start == world.epoch_final,
        "this build did not follow the fixture's transcript (upgrade_from_release_e2e says why)"
    );

    let sealed = member.send_fix(&group, SEALED_FIRST, &[RELAY]).await;
    let got = release.receive("a", &[&sealed]);
    release_reads("a", &got, &member_hex, SEALED_FIRST, at_start);
    println!("ok (a) the release reads a location this build seals");

    let made = commit(&member, &group, &nostr_group_id).await;
    let after_commit = member.epoch(&group);
    assert!(
        after_commit == at_start + 1,
        "(b) this build's repair did not advance its epoch"
    );
    let got = release.receive("b", &[&made]);
    assert!(
        !got.taken
            .iter()
            .flatten()
            .any(|result| matches!(result, Taken::Unrecoverable | Taken::Invalidated)),
        "(b) the release's engine refused this build's commit"
    );
    assert!(
        got.epoch == after_commit,
        "(b) the release did not apply this build's commit: its epoch is not this build's"
    );
    assert!(
        got.roster == member.roster(&group),
        "(b) the release applied this build's commit to another roster"
    );
    println!("ok (b) the release applies a commit this build makes");

    let sealed = member.send_fix(&group, AFTER_COMMIT, &[RELAY]).await;
    let got = release.receive("c", &[&sealed]);
    release_reads("c", &got, &member_hex, AFTER_COMMIT, after_commit);
    println!("ok (c) the release reads a location this build seals in that epoch");

    let sealed = release.seal("d", RELEASE_SEALED);
    assert!(
        carries(
            &member.receive(&sealed).await,
            &founder_hex,
            RELEASE_SEALED,
            after_commit
        ),
        "(d) this build did not read the fix the release sealed"
    );
    println!("ok (d) this build reads a location the release seals");

    let mut relays = [RELAY, INBOX];
    relays.sort_unstable();
    let changed = release.relays("e", &relays);
    assert!(
        changed.confirmed && changed.epoch == after_commit + 1,
        "(e) the release did not make its relay change"
    );
    let made = admitted(
        "e",
        changed.commit.expect("(e) the release reported no commit"),
    );
    let _ = member.receive(&made).await;
    assert!(
        member.epoch(&group) == changed.epoch,
        "(e) this build did not apply the release's commit: its epoch is not the release's"
    );
    assert!(
        member.relays(&group) == relays,
        "(e) this build applied the release's commit and kept another relay list"
    );
    println!("ok (e) this build applies a commit the release makes");

    let sealed = member.send_fix(&group, AFTER_RELAYS, &relays).await;
    let got = release.receive("f", &[&sealed]);
    release_reads("f", &got, &member_hex, AFTER_RELAYS, changed.epoch);
    assert!(
        got.relays == relays,
        "(f) the release holds another relay list than the one it committed"
    );
    println!("ok (f) the release reads a location this build seals after it");
}

#[tokio::main(flavor = "current_thread", start_paused = true)]
async fn main() {
    let _time = hold_time();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (against, fixture, bin) = match args.as_slice() {
        [flag, bin] if flag == "--this-build" => ("this build".to_string(), None, bin),
        [fixture, bin] => (
            Path::new(fixture)
                .file_name()
                .expect("a fixture directory")
                .to_string_lossy()
                .into_owned(),
            Some(PathBuf::from(fixture)),
            bin,
        ),
        _ => panic!("usage: mixed_version_exchange (<fixture dir> | --this-build) <release peer>"),
    };
    let previous = std::panic::take_hook();
    let named = against.clone();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        eprintln!(
            "MIXED-VERSION EXCHANGE FAILED against {named}. A member who has not updated \
             cannot follow this build, or this build cannot follow them, so the next \
             release breaks every circle that mixes the two. Fix the change in THIS build \
             (an inner location payload, a kind-445 tag, what a commit carries, an MDK \
             bump) or make it read both ways; never edit or regenerate a fixture or its \
             release peer (docs/LAUNCH_GATE.md)."
        );
    }));
    let watch = DialWatch::arm().unwrap_or_else(|_| panic!("one watch at a time"));
    let bin = Path::new(bin);
    if let Some(fixture) = fixture {
        exchange(&fixture, bin).await;
    } else {
        let made = or_fail(tempfile::TempDir::new(), "scratch");
        let fixture = made.path().join("head");
        upgrade_world::build(&fixture).await;
        exchange(&fixture, bin).await;
    }
    dialled_only_loopback(&watch);
    println!("mixed-version exchange against {against}: passed");
}
