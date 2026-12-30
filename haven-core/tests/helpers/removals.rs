//! A removal's members as the circle store keeps them, and the change of the
//! admins the removal tests make: shared by the re-queue and re-issue tests.

use haven_core::nostr::mls::types::GroupId;
use haven_core::relay::fanout::EvolutionStatus;
use haven_core::relay::scripted_relay::ScriptedRelay;

use super::drive::{group_messages, takes_in};
use super::CircleMember;

/// `member`'s circle store, opened beside its own handle.
pub fn store(member: &CircleMember) -> rusqlite::Connection {
    haven_core::sqlcipher_init::ensure().expect("SQLite initialises");
    rusqlite::Connection::open(
        member
            .dir
            .path()
            .join(haven_core::circle::CIRCLES_DB_FILENAME),
    )
    .expect("the circle store opens")
}

/// The members a removal set aside unmade holds the circle for — kept, and
/// taken out by no commit `member` applied — as hex, sorted.
pub fn held(member: &CircleMember) -> Vec<String> {
    let store = store(member);
    let mut statement = store
        .prepare("SELECT member FROM removal_targets WHERE gone_epoch IS NULL")
        .expect("the table exists");
    let mut held = statement
        .query_map([], |row| row.get::<_, Vec<u8>>(0).map(hex::encode))
        .expect("the targets are read")
        .collect::<Result<Vec<_>, _>>()
        .expect("each target is read");
    held.sort();
    held
}

/// `by` makes each of `heirs` an admin beside the admins there are, one
/// commit each, which each of `others` applies. `relay` is the circle's one.
pub async fn make_admins(
    by: &CircleMember,
    others: &[&CircleMember],
    group: &GroupId,
    relay: &ScriptedRelay,
    heirs: &[&CircleMember],
) {
    for heir in heirs {
        let before = group_messages(relay).len();
        let made = by
            .circle
            .admin_handoff_driven(group, &heir.keys.public_key())
            .await
            .expect("the change is asked for");
        assert!(
            made.status == EvolutionStatus::Confirmed,
            "the change of the admins was not confirmed"
        );
        let commit = group_messages(relay).split_off(before);
        for other in others {
            let _ = takes_in(other, group, &commit).await;
        }
    }
}
