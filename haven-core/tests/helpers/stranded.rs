//! What waits in a member's MLS store unread: the events a test makes that
//! nothing opens, and the rows a store holds of what it was handed.

use base64::Engine as _;
use cgka_engine::message_processor::MAX_PEEL_DEFERRED_BYTES_PER_GROUP;
use haven_core::nostr::mls::types::{GroupId, MessageState};
use haven_core::nostr::mls::StorageConfig;
use haven_core::relay::scripted_relay::ScriptedRelay;
use nostr::prelude::{Event, EventBuilder, FinalizeEvent as _, Keys, Timestamp};

use super::drive::settle;
use super::{CircleFixture, CircleMember};

/// Names a circle can carry. Nothing answers there: a member that sends is
/// given a `ScriptedRelay`'s url instead.
pub const ONE: &str = "wss://one.stranded-canary7d2a.example.com";
pub const TWO: &str = "wss://two.stranded-canary7d2a.example.com";
pub const THREE: &str = "wss://three.stranded-canary7d2a.example.com";
/// What every one of those names holds and no log line may.
pub const CANARY: &str = "stranded-canary7d2a";

/// The admin, the other members in order, and the circle.
pub fn split(fx: CircleFixture) -> (CircleMember, Vec<CircleMember>, GroupId) {
    let mut members = fx.members;
    let admin = members.remove(0);
    (admin, members, fx.group)
}

/// The MLS store of a member whose stores are in `dir`, and its key.
pub fn mls_db(dir: &std::path::Path) -> (std::path::PathBuf, storage_sqlite::SqlCipherKey) {
    (
        StorageConfig::new(dir).database_path(),
        StorageConfig::test_sqlcipher_key().expect("test key"),
    )
}

/// Promotes the second member of the circle, whose one relay is `relay`, to
/// admin; every member applies it.
pub async fn co_admin(fx: &CircleFixture, relay: &ScriptedRelay) {
    let others: Vec<&CircleMember> = fx.members[1..].iter().collect();
    super::removals::make_admins(fx.admin(), &others, &fx.group, relay, &[others[0]]).await;
}

/// How `member`'s engine keeps the envelope `event`, `None` when it holds no
/// row under that event's id. That is not "never taken in": an envelope
/// opened at the first try is recorded under an id of its content, so only
/// one the engine first kept unopened has a row here, `Processed` once it was
/// opened after all. Whether a fix was read is [`super::drive::reads`]'s to
/// say.
pub fn state_of(member: &CircleMember, event: &Event) -> Option<MessageState> {
    use rusqlite::OptionalExtension as _;
    let state: Option<i64> = mls_store(member)
        .query_row(
            "SELECT state FROM cgka_messages WHERE id = ?1",
            [event.id.as_bytes().as_slice()],
            |row| row.get(0),
        )
        .optional()
        .expect("the row is read");
    // As `storage-sqlite` codes it (`base/codec.rs`, `message_state_to_i64`).
    state.map(|state| match state {
        0 => MessageState::Sent,
        1 => MessageState::Created,
        2 => MessageState::Processed,
        3 => MessageState::Failed,
        4 => MessageState::Retryable,
        5 => MessageState::EpochInvalidated,
        6 => MessageState::PeelDeferred,
        7 => MessageState::ConvergenceDeferred,
        _ => panic!("a state storage-sqlite does not code"),
    })
}

/// Where in `member`'s store the newest commit it holds for `group` stands,
/// its own and the peers' alike; `None` when it holds none. Staging a commit
/// writes a row and undoing it leaves that row behind, so an unchanged
/// answer says that nothing was staged in between, which
/// [`super::drive::staged`] cannot.
pub fn newest_commit_row(member: &CircleMember, group: &GroupId) -> Option<i64> {
    // `OPENMLS_CONTENT_COMMIT` in `storage-sqlite`
    // (`protocol/storage/messages.rs`).
    const COMMIT: i64 = 1;
    mls_store(member)
        .query_row(
            "SELECT MAX(insert_order) FROM cgka_messages
             WHERE group_id = ?1 AND openmls_content = ?2",
            rusqlite::params![group.as_slice(), COMMIT],
            |row| row.get(0),
        )
        .expect("the rows are read")
}

/// How many bytes `member`'s engine keeps of what it could not open in
/// `group`.
pub fn deferred_bytes(member: &CircleMember, group: &GroupId) -> usize {
    // `PeelDeferred`, as [`state_of`] reads it.
    const DEFERRED: i64 = 6;
    let bytes: i64 = mls_store(member)
        .query_row(
            "SELECT COALESCE(SUM(LENGTH(COALESCE(payload, record))), 0)
             FROM cgka_messages WHERE group_id = ?1 AND state = ?2",
            rusqlite::params![group.as_slice(), DEFERRED],
            |row| row.get(0),
        )
        .expect("the rows are read");
    usize::try_from(bytes).expect("a size")
}

/// `member`'s MLS store read beside the live session, on a connection of its
/// own.
fn mls_store(member: &CircleMember) -> rusqlite::Connection {
    haven_core::sqlcipher_init::ensure().expect("SQLite initialises");
    let (db, key) = mls_db(member.dir.path());
    let store = rusqlite::Connection::open(db).expect("the MLS store opens");
    store
        .pragma_update(None, "cipher_compatibility", 4_i64)
        .and_then(|()| store.pragma_update(None, "key", key.as_secret_str()))
        .expect("the store's key is given");
    store
}

/// Hands `member` `event` and says whether it was kept unread for a later
/// try: what a commit of its own that is pending makes of all inbound.
pub async fn parks(member: &CircleMember, event: &Event) -> bool {
    let _ = member
        .circle
        .ingest_for_test(event)
        .await
        .expect("the ingest runs");
    state_of(member, event) == Some(MessageState::Retryable)
}

/// An envelope addressed and tagged as `like` is, signed by a key of its own,
/// which nothing opens: what anyone who knows a circle's routing tag can
/// send it. `index` makes it one of its own.
pub fn unopenable(like: &Event, index: u32) -> Event {
    unopenable_at(like, index, Timestamp::now())
}

/// [`unopenable`], dated `at`.
pub fn unopenable_at(like: &Event, index: u32, at: Timestamp) -> Event {
    unopenable_of(like, index, 96, at)
}

/// [`unopenable_at`] of `bytes` bytes, base64 aside.
fn unopenable_of(like: &Event, index: u32, bytes: usize, at: Timestamp) -> Event {
    let mut content = index.to_be_bytes().repeat(bytes.div_ceil(4));
    content.truncate(bytes);
    EventBuilder::new(
        like.kind,
        base64::engine::general_purpose::STANDARD.encode(content),
    )
    .tags(like.tags.iter().cloned())
    .custom_created_at(at)
    .finalize(&Keys::generate())
    .expect("sign")
}

/// Hands `member` large envelopes addressed as `like` is, which nothing
/// opens, until its engine refuses one: its store of what it could not open
/// is full for that circle. Each is then given its try. The refused one is
/// handed back.
pub async fn fill_the_deferral_store(
    member: &CircleMember,
    group: &GroupId,
    like: &Event,
) -> Event {
    const EACH: usize = 1024 * 1024;
    let room = u32::try_from(MAX_PEEL_DEFERRED_BYTES_PER_GROUP / EACH).expect("small");
    for index in 0..=room {
        let envelope = unopenable_of(like, index, EACH, Timestamp::now());
        let _ = member
            .circle
            .ingest_for_test(&envelope)
            .await
            .expect("the ingest runs");
        match state_of(member, &envelope) {
            Some(MessageState::PeelDeferred) => {}
            None => {
                assert!(
                    deferred_bytes(member, group) + 2 * EACH > MAX_PEEL_DEFERRED_BYTES_PER_GROUP,
                    "premise: the store had room for the envelope it did not take"
                );
                let _ = settle(member, group).await;
                return envelope;
            }
            Some(_) => panic!("an envelope nothing opens is deferred or refused"),
        }
    }
    panic!("the deferral store never filled: the engine's per-group cap is gone")
}
