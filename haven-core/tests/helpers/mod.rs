//! Shared support for the integration tests.
//!
//! Everything here drives real MLS over a store of its own per member: no
//! mock, and no helper sleeps. A wait of MDK's or of a relay's is passed by
//! stepping the member's own clocks ([`drive::MemberClocks`]); a relay is a
//! `ScriptedRelay` on loopback.
//!
//! Each integration test binary compiles this module independently and only uses
//! a subset of the helpers, so `dead_code` is silenced at the module level.

#![allow(dead_code)]

pub mod drive;
pub mod neg_wire;
pub mod removals;
pub mod signals;
pub mod stranded;
pub mod twin_key_packages;

use std::env;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Once, PoisonError};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use haven_core::circle::{
    CircleConfig, CircleManager, CircleStorage, MemberKeyPackage, CIRCLES_DB_FILENAME,
};
use haven_core::nostr::mls::types::{GroupEvent, GroupId, MemberId, MessageId};
use haven_core::nostr::mls::{
    build_kp_maintenance_events, AskedChange, BroughtBack, ChangeNote, ChangeNotice, CommitNotes,
    KeptTarget, OpenError, SessionHost, TestOpening,
};
use haven_core::relay::RelayManager;
use nostr::prelude::{Event, Keys, PublicKey, ToBech32 as _};

use drive::MemberClocks;

/// Atomic counter for unique test directory names.
static HELPER_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Creates a unique temporary directory for test isolation.
pub fn unique_temp_dir(prefix: &str) -> PathBuf {
    let id = HELPER_COUNTER.fetch_add(1, Ordering::SeqCst);
    env::temp_dir().join(format!(
        "haven_g_test_{}_{}_{}",
        prefix,
        std::process::id(),
        id
    ))
}

/// Removes a temporary test directory. Ignores errors silently.
pub fn cleanup_dir(dir: &PathBuf) {
    let _ = std::fs::remove_dir_all(dir);
}

/// The NIP-42 signer a circle manager built from `keys` hands out, the only
/// way product code gets one; the directory holds that manager's store.
pub fn nip42_signer_of(
    keys: &Keys,
) -> (
    Arc<haven_core::relay::nip42::Nip42Signer>,
    tempfile::TempDir,
) {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let circle = CircleManager::new_unencrypted(dir.path(), keys).expect("a circle manager");
    (circle.nip42_signer(), dir)
}

/// Mints a signed kind-30443 `KeyPackage` event of `host`'s account, naming
/// `relays` as its `KeyPackage` relays. No relay is sent it.
pub async fn create_key_package_event(host: &SessionHost, keys: &Keys, relays: &[String]) -> Event {
    build_kp_maintenance_events(host, keys, relays, None, None)
        .await
        .expect("build key package event")
        .event
}

/// Asserts a published kind:445 `event` leaks NO raw MLS group ID — not in any
/// tag, not anywhere in the serialized JSON — while the privacy-preserving
/// `expected_nostr_group_id` IS present (Rule 4 / Security Rule #4).
pub fn assert_no_raw_mls_group_id_leak(
    event: &Event,
    raw_mls_group_id: &[u8],
    expected_nostr_group_id: &[u8],
) {
    let raw_mls_hex = hex::encode(raw_mls_group_id);
    let nostr_hex = hex::encode(expected_nostr_group_id);
    assert!(
        nostr_hex != raw_mls_hex,
        "nostr_group_id must differ from the raw MLS group ID for the scan to be meaningful"
    );

    let json = event.as_json();
    assert!(
        !json.contains(&raw_mls_hex),
        "raw MLS group ID must NOT appear anywhere in the kind:445 event JSON"
    );
    for tag in event.tags.iter() {
        for part in tag.as_slice() {
            assert!(
                !part.contains(&raw_mls_hex),
                "raw MLS group ID must NOT appear in any tag of a kind:445 event"
            );
        }
    }
    assert!(
        json.contains(&nostr_hex),
        "the privacy-preserving nostr_group_id should appear in the kind:445 event"
    );
}

/// Convenience: fold a batch of engine [`GroupEvent`]s into the sender pubkeys of
/// any received location messages (hex), for delivery assertions.
pub fn location_senders(events: &[GroupEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            GroupEvent::MessageReceived { sender, .. } => Some(hex::encode(sender.as_slice())),
            _ => None,
        })
        .collect()
}

// ── In-process log capture (log anonymity, Security Rule 15) ────────────────
//
// Promoted out of `od4c_removal_deferral_e2e.rs`, where it began life as a
// warn-only, `haven_core`-only capture. It captures EVERY target and EVERY
// level now: the anonymity promise is about what lands in a log, and a line
// only a dependency emits still lands there. Callers narrow with
// [`haven_core_lines`] when the assertion is about what THIS crate wrote.

/// One captured log record.
#[derive(Clone, Debug)]
pub struct LogLine {
    /// The record's level, retained so a test can assert WHICH level said it.
    pub level: log::Level,
    /// The emitting target (`haven_core::relay::live_sync`, `nostr_sdk::relay`, …).
    pub target: String,
    /// The rendered message.
    pub message: String,
    /// The thread that emitted it, so [`capture_haven_log_here`] can keep a
    /// window to its own test's lines.
    pub thread: std::thread::ThreadId,
}

/// Records every log line this process emits, for tests that assert what a
/// diagnostic does and does not say.
///
/// Process-wide rather than thread-local: these tests run on multi-thread
/// runtimes, where the future under test may resume on a different worker than
/// the one that started it.
pub struct LogSink;

/// Every line this binary has emitted since the logger went in. Append-only: a
/// capturing test remembers where its own window began, so two running side by
/// side each see a superset of their own lines and neither can empty the
/// other's buffer.
static CAPTURED: Mutex<Vec<LogLine>> = Mutex::new(Vec::new());

/// Poison-tolerant lock: a test that panics while the capture is armed must not
/// turn every later capture into a second panic that hides the first.
fn lock<T>(mutex: &'static Mutex<T>) -> MutexGuard<'static, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl log::Log for LogSink {
    fn enabled(&self, _metadata: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        lock(&CAPTURED).push(LogLine {
            level: record.level(),
            target: record.target().to_owned(),
            message: record.args().to_string(),
            thread: std::thread::current().id(),
        });
    }

    fn flush(&self) {}
}

/// Runs `body` and returns the log lines emitted during it — a superset of
/// `body`'s own if another test logs alongside it, which is why assertions on
/// the result look for a line rather than count them, and an assertion that a
/// line is absent uses [`capture_haven_log_here`].
pub async fn capture_haven_log(body: impl std::future::Future<Output = ()>) -> Vec<LogLine> {
    install_log_sink();
    // The window starts at the current end of the buffer, so the lines returned
    // are the ones `body` emitted.
    let from = lock(&CAPTURED).len();
    body.await;
    lock(&CAPTURED)[from..].to_vec()
}

/// Runs `body` and returns exactly the log lines it emitted, with no other
/// test's among them — for an assertion that a line is ABSENT, which a
/// superset can fail for a sibling test's line. On a current-thread runtime
/// every task the test spawns runs on this thread, and haven-core hands no
/// work to another, while every other test runs on threads of its own.
///
/// # Panics
///
/// On a multi-thread runtime, where `body` may resume on another worker and
/// the lines it emitted there would be missed.
pub fn capture_haven_log_here(
    body: impl std::future::Future<Output = ()>,
) -> impl std::future::Future<Output = Vec<LogLine>> {
    // Boxed here, so the future each caller awaits is not as large as its body.
    let body = Box::pin(body);
    async move {
        assert!(
            tokio::runtime::Handle::current().runtime_flavor()
                == tokio::runtime::RuntimeFlavor::CurrentThread,
            "a multi-thread runtime runs the body on other threads too; use capture_haven_log"
        );
        let here = std::thread::current().id();
        let mut lines = capture_haven_log(body).await;
        lines.retain(|line| line.thread == here);
        lines
    }
}

/// Installs [`LogSink`] once per process, and fails if another logger holds
/// the slot.
fn install_log_sink() {
    static INSTALL: Once = Once::new();
    /// Whether OUR logger won the process-wide slot. `log` permits exactly one
    /// per process and reports the loser only through an `Err` that a `let _ =`
    /// throws away, so a second installer would leave this capture seeing
    /// NOTHING and every assertion below vacuously green. Record the verdict and
    /// fail on it instead.
    static OWNS_LOGGER: AtomicBool = AtomicBool::new(false);

    INSTALL.call_once(|| {
        OWNS_LOGGER.store(
            log::set_boxed_logger(Box::new(LogSink)).is_ok(),
            Ordering::SeqCst,
        );
        log::set_max_level(log::LevelFilter::Trace);
    });
    assert!(
        OWNS_LOGGER.load(Ordering::SeqCst),
        "another logger already owns this process, so this capture sees nothing \
         at all. `log` permits exactly one; whoever installed the other one has \
         to route through LogSink instead."
    );
}

/// The subset of `lines` this crate itself emitted.
///
/// A dependency's lines are captured (they reach the same logcat / oslog) but
/// are not something a change in `haven-core` can fix, so an anonymity
/// assertion about Haven's own diagnostics narrows to these first.
#[must_use]
pub fn haven_core_lines(lines: &[LogLine]) -> Vec<LogLine> {
    lines
        .iter()
        .filter(|l| l.target.starts_with("haven_core"))
        .cloned()
        .collect()
}

/// Every encoding of `needle` a log line could plausibly carry: the value
/// itself, its case variants, its 8- and 16-character prefixes, and — when it
/// decodes as hex — its base64, `npub1…` and raw-byte-slice renderings.
///
/// Truncation is not redaction, so the prefixes are needles in their own right:
/// this is what makes `.get(..8)` a failure rather than a pass. Neither is
/// `{:?}`: an id is a `[u8; 32]` or a `GroupId` in this crate long before it is
/// a hex string, so the likeliest accidental leak prints `[225, 217, 232, …]`
/// and matches no hex needle at all.
fn needle_forms(needle: &str) -> Vec<String> {
    let mut forms = vec![
        needle.to_owned(),
        needle.to_lowercase(),
        needle.to_uppercase(),
    ];
    // Per-width, not gated on the whole needle being >= 16: a 10-15 char
    // subscription id or `d` slot still has an 8-char prefix worth truncating
    // to, and never got one under a single all-or-nothing length gate.
    for base in [needle.to_lowercase(), needle.to_uppercase()] {
        for width in [8, 16] {
            if base.chars().count() > width {
                forms.push(base.chars().take(width).collect());
            }
        }
    }
    if let Ok(bytes) = hex::decode(needle) {
        forms.push(BASE64.encode(&bytes));
        forms.push(format!("{bytes:?}"));
        if let Ok(pk) = PublicKey::from_slice(&bytes) {
            forms.extend(pk.to_bech32().ok());
        }
    }
    forms.sort_unstable();
    forms.dedup();
    forms
}

/// Asserts no line in `lines` carries any `needle`, in any of the encodings
/// [`needle_forms`] enumerates.
///
/// # Panics
///
/// Panics if `needles` is empty or holds a needle shorter than four characters
/// — either would make the assertion vacuous or match arbitrary prose.
pub fn assert_no_needles(lines: &[LogLine], needles: &[&str]) {
    assert!(
        !needles.is_empty(),
        "assert_no_needles with no needle asserts nothing"
    );
    for needle in needles {
        assert!(
            needle.chars().count() >= 4,
            "needle {needle:?} is too short to distinguish an identifier from prose"
        );
        for form in needle_forms(needle) {
            for line in lines {
                assert!(
                    !line.message.contains(&form),
                    "log line from {} carries {form:?} (an encoding of {needle:?}): {}",
                    line.target,
                    line.message
                );
            }
        }
    }
}

/// Asserts at least one captured line came from a target starting with
/// `target_prefix` — the anti-vacuity half of [`assert_no_needles`], which a
/// capture that recorded nothing at all would otherwise pass.
pub fn assert_some_line_from(lines: &[LogLine], target_prefix: &str) {
    assert!(
        lines.iter().any(|l| l.target.starts_with(target_prefix)),
        "no captured line came from {target_prefix:?}, so an absence assertion \
         over these {} line(s) proves nothing",
        lines.len()
    );
}

// ── A circle built through the public circle API ─────────────────────────────

/// One member of a [`CircleFixture`]: a circle manager over its own stores,
/// on its own clocks.
pub struct CircleMember {
    pub circle: Arc<CircleManager>,
    pub keys: Keys,
    pub dir: tempfile::TempDir,
    pub clocks: Arc<MemberClocks>,
}

impl CircleMember {
    /// A member on real time plus what the test steps [`Self::clocks`] by,
    /// MDK's convergence window held until stepped.
    pub fn new() -> Self {
        Self::on(MemberClocks::held())
    }

    /// A member whose convergence window also ends by itself: for a live
    /// plane that waits in place.
    pub fn running() -> Self {
        Self::on(MemberClocks::running())
    }

    fn on(clocks: Arc<MemberClocks>) -> Self {
        ClosedMember {
            keys: Keys::generate(),
            dir: tempfile::TempDir::new().expect("temp dir"),
            clocks,
        }
        .opened()
    }

    pub fn host(&self) -> &SessionHost {
        self.circle.host()
    }

    pub fn pubkey_hex(&self) -> String {
        self.keys.public_key().to_hex()
    }

    /// Ends this member's process. Its stores and clocks stay.
    ///
    /// # Panics
    ///
    /// While something else still holds the member's manager.
    pub fn closed(self) -> ClosedMember {
        let Self {
            circle,
            keys,
            dir,
            clocks,
        } = self;
        drop(
            Arc::try_unwrap(circle)
                .unwrap_or_else(|_| panic!("the member's manager is still shared")),
        );
        ClosedMember { keys, dir, clocks }
    }

    /// Ends this member's process and starts another over the same stores.
    pub fn reopen(self) -> Self {
        self.closed().opened()
    }

    /// Ends this member's process, marks `group` unrecoverable in its MLS
    /// store as MDK's convergence persists a halt, and starts another over
    /// the same stores, which re-seeds the halt at the open.
    pub fn halted(self, group: &GroupId) -> Self {
        let member = self.closed();
        let (db, key) = stranded::mls_db(member.dir.path());
        haven_core::nostr::mls::storage::set_group_unrecoverable_for_test(&db, &key, group, true)
            .expect("the halt is persisted");
        member.opened()
    }
}

/// A member whose process ended: its stores, and no session over them.
pub struct ClosedMember {
    pub keys: Keys,
    pub dir: tempfile::TempDir,
    pub clocks: Arc<MemberClocks>,
}

impl ClosedMember {
    /// Starts a process over the member's stores.
    pub fn opened(self) -> CircleMember {
        let Self { keys, dir, clocks } = self;
        let circle = CircleManager::new_on_clocks_for_test(
            dir.path(),
            &keys,
            Arc::new(RelayManager::new()),
            Arc::default(),
            clocks.options(),
        )
        .expect("the member's stores open");
        CircleMember {
            circle: Arc::new(circle),
            keys,
            dir,
            clocks,
        }
    }

    /// Opens the member's session alone, as [`Self::opened`] does but over
    /// `notes`. The caller drops the host before it opens the member again:
    /// one store has one session (Security Rule 14).
    pub fn session_over(&self, notes: &Arc<BalkyNotes>) -> Result<SessionHost, OpenError> {
        let (db_path, key) = stranded::mls_db(self.dir.path());
        SessionHost::open_for_test(TestOpening {
            db_path,
            key,
            keys: &self.keys,
            // Never dialled: the session is given no relay.
            client: nostr_sdk::prelude::Client::default(),
            latch: Arc::default(),
            notes: Arc::clone(notes) as Arc<dyn CommitNotes>,
            marker: Arc::clone(&notes.kept) as Arc<dyn haven_core::nostr::mls::UpgradeMarker>,
            entropy: Arc::new(marmot_session::OsEntropy),
            options: self.clocks.options(),
        })
    }

    /// The notes the member's own circle store keeps.
    pub fn balky_notes(&self) -> Arc<BalkyNotes> {
        Arc::new(BalkyNotes {
            unreadable: AtomicBool::new(false),
            refusing: AtomicBool::new(false),
            kept: Arc::new(
                CircleStorage::new(&self.dir.path().join(CIRCLES_DB_FILENAME), None)
                    .expect("the circle store opens"),
            ),
        })
    }
}

/// A circle of real co-members, the first of whom created it and is its admin.
pub struct CircleFixture {
    pub members: Vec<CircleMember>,
    pub group: GroupId,
}

impl CircleFixture {
    pub fn admin(&self) -> &CircleMember {
        &self.members[0]
    }
}

/// Builds a circle of `size` members whose routing component names `relays`.
///
/// Nothing is dialled while it is built, but every send a member makes later
/// dials what the circle names: pass the url of a `ScriptedRelay` for a
/// circle whose members send.
pub async fn setup_circle(size: usize, relays: &[&str]) -> CircleFixture {
    setup_circle_of((0..size).map(|_| CircleMember::new()).collect(), relays).await
}

/// As [`setup_circle`], of `members` as given: the first creates the circle.
pub async fn setup_circle_of(members: Vec<CircleMember>, relays: &[&str]) -> CircleFixture {
    let invitees: Vec<&CircleMember> = members[1..].iter().collect();
    let group = found_circle(&members[0], &invitees, relays).await;
    CircleFixture { members, group }
}

/// A circle `founder` creates with `invitees`, each joining from its Welcome
/// in process. A member may found, or be invited to, more than one.
pub async fn found_circle(
    founder: &CircleMember,
    invitees: &[&CircleMember],
    relays: &[&str],
) -> GroupId {
    founded(founder, invitees, relays).await.0
}

/// [`found_circle`], and each invitee's Welcome as an inbox relay was sent
/// it, in the invitees' order.
async fn founded(
    founder: &CircleMember,
    invitees: &[&CircleMember],
    relays: &[&str],
) -> (GroupId, Vec<Event>) {
    let mut invited = Vec::new();
    for member in invitees {
        invited.push(invitable(member).await);
    }
    let created = founder
        .circle
        .create_circle(
            &founder.keys,
            invited,
            &CircleConfig::new("Fixture").with_relays(relays.iter().map(ToString::to_string)),
        )
        .await
        .expect("the circle is created");
    let mut welcomes = Vec::new();
    for member in invitees {
        let welcome = created
            .welcome_events
            .iter()
            .find(|welcome| welcome.recipient_pubkey == member.pubkey_hex())
            .expect("a welcome for each member")
            .event
            .clone();
        joins(member, &welcome).await;
        welcomes.push(welcome);
    }
    (created.circle.mls_group_id, welcomes)
}

/// What an inviter fetches of `member`: a `KeyPackage` it minted, and its
/// inbox relay. That relay is on this machine and refuses at once, because
/// the package leaves it on the member's own list, which its drives dial.
pub async fn invitable(member: &CircleMember) -> MemberKeyPackage {
    let _ = haven_core::relay::allow_ws_loopback_for_test();
    let inbox = vec!["ws://127.0.0.1:1".to_string()];
    MemberKeyPackage {
        key_package_event: create_key_package_event(member.host(), &member.keys, &inbox).await,
        inbox_relays: inbox,
        nip65_relays: Vec::new(),
        nip65_write_relays: Vec::new(),
    }
}

/// `member` holds the invitation `welcome` carries, and accepts it.
pub async fn joins(member: &CircleMember, welcome: &Event) {
    member
        .circle
        .process_gift_wrapped_invitation(&member.keys, welcome)
        .await
        .expect("the invitation is held");
    member
        .circle
        .accept_invitation(&welcome.id)
        .await
        .expect("the member joins");
}

/// A circle of two, by name.
pub struct TwoPartyGroup {
    /// The founder, and the circle's admin.
    pub alice: CircleMember,
    pub bob: CircleMember,
    pub group_id: GroupId,
    pub nostr_group_id: [u8; 32],
    /// The kind-1059 gift wrap Bob joined from, as a relay was sent it.
    pub bob_welcome_gift_wrap: Event,
}

/// Alice founds a circle on `relays` with Bob, who joins from his Welcome.
/// As for [`setup_circle`], what either sends later dials `relays`.
pub async fn setup_two_party_group(relays: &[&str]) -> TwoPartyGroup {
    let (alice, bob) = (CircleMember::new(), CircleMember::new());
    let (group_id, mut welcomes) = founded(&alice, &[&bob], relays).await;
    TwoPartyGroup {
        nostr_group_id: drive::ngid(&alice, &group_id),
        bob_welcome_gift_wrap: welcomes.remove(0),
        alice,
        bob,
        group_id,
    }
}

/// Drives `admin`'s view of `group` forward to at least `target_epoch`, and
/// returns the epoch reached. Each step is a confirmed change of the circle's
/// relays, which touches no membership; the two sets alternate, so none is a
/// no-op. The circle is left on one of them.
pub async fn advance_epoch_to_at_least(
    admin: &CircleMember,
    group: &GroupId,
    target_epoch: u64,
    max_iters: usize,
) -> u64 {
    for i in 0..max_iters {
        if drive::epoch(admin, group) >= target_epoch {
            break;
        }
        let relay = ["wss://relay-a.test.com", "wss://relay-b.test.com"][i % 2];
        admin
            .circle
            .update_relays_for_test(group, &[relay.to_string()])
            .await
            .expect("the circle's relays change");
    }
    let reached = drive::epoch(admin, group);
    assert!(
        reached >= target_epoch,
        "the epoch did not reach the target within the cap"
    );
    reached
}

/// The notes of a member's circle store, which refuse to be written or
/// cannot be read on demand, as a store that failed answers.
pub struct BalkyNotes {
    /// While set, every read answers that it cannot say.
    pub unreadable: AtomicBool,
    /// While set, nothing is written and every write says so.
    pub refusing: AtomicBool,
    /// The store behind them, which a test reads whatever is set.
    pub kept: Arc<CircleStorage>,
}

impl BalkyNotes {
    fn read<T>(&self, read: impl FnOnce(&CircleStorage) -> T) -> Option<T> {
        (!self.unreadable.load(Ordering::SeqCst)).then(|| read(&self.kept))
    }

    fn write<T>(&self, write: impl FnOnce(&CircleStorage) -> T) -> Option<T> {
        (!self.refusing.load(Ordering::SeqCst)).then(|| write(&self.kept))
    }
}

impl CommitNotes for BalkyNotes {
    fn keeps_input(&self, group: &GroupId) -> bool {
        self.read(|kept| kept.keeps_input(group)).unwrap_or(true)
    }

    fn set_removes_nobody(&self, group: &GroupId, known: bool) -> bool {
        self.write(|kept| kept.set_removes_nobody(group, known))
            .unwrap_or(false)
    }

    fn removes_nobody(&self, group: &GroupId) -> bool {
        self.read(|kept| kept.removes_nobody(group))
            .unwrap_or(false)
    }

    fn note(&self, group: &GroupId, note: ChangeNote) -> bool {
        self.write(|kept| kept.note(group, note)).unwrap_or(false)
    }

    fn note_all(&self, groups: &[&GroupId], note: ChangeNote) -> bool {
        self.write(|kept| kept.note_all(groups, note))
            .unwrap_or(false)
    }

    fn peek(&self, group: &GroupId) -> Vec<ChangeNote> {
        self.read(|kept| kept.peek(group)).unwrap_or_default()
    }

    fn notice(&self, group: &GroupId) -> ChangeNotice {
        self.read(|kept| kept.notice(group))
            .unwrap_or_else(|| ChangeNotice::read(0, None))
    }

    fn acknowledge(&self, group: &GroupId, notice: &ChangeNotice) -> bool {
        self.write(|kept| kept.acknowledge(group, notice))
            .unwrap_or(false)
    }

    fn stands(&self, group: &GroupId, note: ChangeNote) -> Option<bool> {
        self.read(|kept| kept.stands(group, note)).flatten()
    }

    fn clear(&self, group: &GroupId, note: ChangeNote) {
        self.write(|kept| kept.clear(group, note));
    }

    fn keep_removal_targets(
        &self,
        group: &GroupId,
        targets: &[MemberId],
        set_aside_epoch: u64,
        asks: u32,
    ) -> bool {
        self.write(|kept| kept.keep_removal_targets(group, targets, set_aside_epoch, asks))
            .unwrap_or(false)
    }

    fn removal_targets(&self, group: &GroupId) -> Option<Vec<MemberId>> {
        self.read(|kept| kept.removal_targets(group)).flatten()
    }

    fn kept_removals(&self, group: &GroupId) -> Option<Vec<KeptTarget>> {
        self.read(|kept| kept.kept_removals(group)).flatten()
    }

    fn take_out_removal_targets(
        &self,
        group: &GroupId,
        members: &[MemberId],
        epoch: u64,
        by: Option<&MessageId>,
    ) -> bool {
        self.write(|kept| kept.take_out_removal_targets(group, members, epoch, by))
            .unwrap_or(false)
    }

    fn bring_back_removal_targets(
        &self,
        group: &GroupId,
        by: &MessageId,
        unkeyed_asks: u32,
    ) -> BroughtBack {
        self.write(|kept| kept.bring_back_removal_targets(group, by, unkeyed_asks))
            .unwrap_or(BroughtBack::Unwritten)
    }

    fn spend_removal_asks(&self, group: &GroupId, asks: u32) -> bool {
        self.write(|kept| kept.spend_removal_asks(group, asks))
            .unwrap_or(false)
    }

    fn spend_target_asks(&self, group: &GroupId, members: &[MemberId], asks: u32) -> bool {
        self.write(|kept| kept.spend_target_asks(group, members, asks))
            .unwrap_or(false)
    }

    fn taken_out_by(&self, group: &GroupId, member: &MemberId) -> Option<MessageId> {
        self.read(|kept| kept.taken_out_by(group, member)).flatten()
    }

    fn forget_gone_removal_targets(&self, group: &GroupId, before_epoch: u64) {
        self.write(|kept| kept.forget_gone_removal_targets(group, before_epoch));
    }

    fn count_removal_asks(
        &self,
        group: &GroupId,
        members: &[MemberId],
    ) -> Option<Vec<(MemberId, u32)>> {
        self.write(|kept| kept.count_removal_asks(group, members))
            .flatten()
    }

    fn refund_removal_asks(&self, group: &GroupId, counted: &[(MemberId, u32)]) {
        self.write(|kept| kept.refund_removal_asks(group, counted));
    }

    fn settle_removal(&self, group: &GroupId) {
        self.write(|kept| kept.settle_removal(group));
    }

    fn leaving(&self, group: &GroupId) -> Option<bool> {
        self.read(|kept| kept.leaving(group)).flatten()
    }

    fn circle_stands(&self, group: &GroupId) -> Option<bool> {
        self.read(|kept| kept.circle_stands(group)).flatten()
    }

    fn mark_repair(&self, group: &GroupId, staging: bool) -> bool {
        self.write(|kept| kept.mark_repair(group, staging))
            .unwrap_or(false)
    }

    fn repair_marked(&self, group: &GroupId) -> Option<bool> {
        self.read(|kept| kept.repair_marked(group)).flatten()
    }

    fn keep_dropped_removal(&self, group: &GroupId, commit: &MessageId) -> bool {
        self.write(|kept| kept.keep_dropped_removal(group, commit))
            .unwrap_or(false)
    }

    fn take_dropped_removal(&self, group: &GroupId, commit: &MessageId) -> Option<bool> {
        self.read(|_| ())?;
        self.write(|kept| kept.take_dropped_removal(group, commit))
            .flatten()
    }

    fn removal_dropped(&self, group: &GroupId, commit: &MessageId) -> Option<bool> {
        self.read(|kept| kept.removal_dropped(group, commit))
            .flatten()
    }

    fn keep_asked_change(&self, group: &GroupId, asked: &MessageId, removes: &[MemberId]) -> bool {
        self.write(|kept| kept.keep_asked_change(group, asked, removes))
            .unwrap_or(false)
    }

    fn asked_changes(&self, group: &GroupId) -> Option<Vec<AskedChange>> {
        self.read(|kept| kept.asked_changes(group)).flatten()
    }

    fn forget_asked_change(&self, group: &GroupId, asked: &MessageId) {
        self.write(|kept| kept.forget_asked_change(group, asked));
    }

    fn mark_welcome_told(&self, group: &GroupId, welcome: &MessageId) -> Option<bool> {
        self.read(|_| ())?;
        self.write(|kept| kept.mark_welcome_told(group, welcome))
            .flatten()
    }

    fn welcome_told(&self, group: &GroupId, welcome: &MessageId) -> Option<bool> {
        self.read(|kept| kept.welcome_told(group, welcome))
            .flatten()
    }
}
