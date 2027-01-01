//! The founder of an upgrade fixture's circle, run by a release's own code:
//! that release's side of `examples/mixed_version_exchange.rs`
//! (`docs/LAUNCH_GATE.md`, "Upgrade from the previous release's state").
//!
//! ```text
//! release_peer <world.json> <data dir> receive <events.json>
//! release_peer <world.json> <data dir> seal <latitude> <longitude>
//! release_peer <world.json> <data dir> relays <url>...
//! ```
//!
//! Opens the founder's stores in `<data dir>` as the app does, does the one
//! thing asked and prints its result on stdout as `peer_protocol` JSON, and
//! nothing else. Each fixture's peer is built from its release's tag
//! (`release_peer.env`), so this compiles against that tag's API: keep it to
//! the entry points the fixture generator already uses. Its own failures
//! print fixed text; the world helpers it calls, the tag's, panic with the
//! error's `Debug`: Haven's redacted rendering, or a keyring, decoding or I/O
//! error that names no key, id or fix (Security Rule 15).

#[path = "../tests/upgrade_world/peer_protocol.rs"]
mod peer_protocol;
#[path = "../tests/upgrade_world/mod.rs"]
mod upgrade_world;

use haven_core::location::LocationMessage;
use haven_core::nostr::mls::types::{GroupId, LocationMessageResult};
use nostr::prelude::{Event, Keys};
use peer_protocol::{or_fail, Changed, Pinned, Point, Received, Taken};
use upgrade_world::{install_keyring, open, Fix, Member, World};

const USAGE: &str = "usage: release_peer <world.json> <data dir> (receive <events.json> | seal <latitude> <longitude> | relays <url>...)";

fn taken(result: &LocationMessageResult) -> Taken {
    match result {
        LocationMessageResult::Location {
            sender_pubkey,
            content,
            epoch,
            ..
        } => Taken::Location {
            sender: sender_pubkey.clone(),
            epoch: *epoch,
            point: LocationMessage::from_string(content)
                .ok()
                .map(|message| Point {
                    latitude: message.latitude,
                    longitude: message.longitude,
                }),
        },
        LocationMessageResult::GroupUpdate { .. } => Taken::GroupUpdate,
        LocationMessageResult::Invalidated { .. } => Taken::Invalidated,
        LocationMessageResult::Unrecoverable { .. } => Taken::Unrecoverable,
        LocationMessageResult::Joined { .. } => Taken::Other,
    }
}

fn print(value: &impl serde::Serialize) {
    println!("{}", or_fail(serde_json::to_string(value), "json"));
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [world, dir, command, rest @ ..] = args.as_slice() else {
        panic!("{USAGE}");
    };
    let world: World = or_fail(
        serde_json::from_slice(&or_fail(std::fs::read(world), "the world file")),
        "the world",
    );
    let keys = or_fail(Keys::parse(&world.peer_secret_hex), "the founder's key");
    let group = GroupId::new(or_fail(hex::decode(&world.mls_group_id_hex), "hex"));
    let nostr_group_id: [u8; 32] = or_fail(
        or_fail(hex::decode(&world.nostr_group_id_hex), "hex").try_into(),
        "32 bytes",
    );
    install_keyring(&world.mls_key_hex);
    let dir = std::path::Path::new(dir);
    drop(open(dir, &keys, &world.circles_key_hex));
    let founder = Member::over(dir, &keys, &world.mls_key_hex, &world.circles_key_hex);

    match (command.as_str(), rest) {
        ("receive", [events]) => {
            let events: Vec<Event> = or_fail(
                serde_json::from_slice(&or_fail(std::fs::read(events), "the events file")),
                "the events",
            );
            let mut each = Vec::new();
            for event in &events {
                // As the app's relay boundary admits it: `verify`, the id and
                // the signature, never one alone (Security Rule 16).
                if event.verify().is_err() {
                    each.push(vec![Taken::Unverified]);
                    continue;
                }
                each.push(
                    founder
                        .receive(&group, event)
                        .await
                        .iter()
                        .map(taken)
                        .collect(),
                );
            }
            let at = events
                .iter()
                .map(|event| event.created_at.as_secs().cast_signed())
                .max()
                .unwrap_or_default();
            let last_known = or_fail(
                founder
                    .circle()
                    .snapshot_last_known_for_circle(&nostr_group_id, at),
                "the last-known store is read",
            )
            .into_iter()
            .map(|row| Pinned {
                sender: row.sender_pubkey,
                point: Point {
                    latitude: row.latitude,
                    longitude: row.longitude,
                },
            })
            .collect();
            print(&Received {
                taken: each,
                epoch: founder.epoch(&group),
                roster: founder.roster(&group),
                relays: founder.relays(&group),
                last_known,
            });
        }
        ("seal", [latitude, longitude]) => {
            let fix = Fix {
                latitude: or_fail(latitude.parse(), "a latitude"),
                longitude: or_fail(longitude.parse(), "a longitude"),
            };
            print(&founder.send_fix(&group, fix).await);
        }
        ("relays", urls) if !urls.is_empty() => {
            let before = founder.epoch(&group);
            let commit = or_fail(
                founder.circle().update_relays_for_test(&group, urls).await,
                "the relay change is made",
            );
            let epoch = founder.epoch(&group);
            print(&Changed {
                confirmed: epoch == before + 1,
                commit: Some(commit),
                epoch,
            });
        }
        _ => panic!("{USAGE}"),
    }
    // The next command is another process over the same stores.
    founder.close_into(dir);
}
