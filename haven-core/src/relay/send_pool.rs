//! The pool a session sends on, closed only between attempts (tracker
//! `T-SEND-POOL-CLOSE`).
//!
//! A commit cut between its write and its relay's `OK` stays pending though a
//! relay may hold it (Security Rule 13), and a socket left up after the user
//! leaves is presence nobody asked for. So whoever wants the pool closed asks
//! and goes on, and the last attempt out closes it: no relay's silence is
//! waited for, and none keeps the pool open past the bound below.
//!
//! A stop of the live session is the exception: it first ends the attempts
//! under way (`PublishGate::stop_sends`), each not sent or possibly exposed,
//! because whoever takes the session over next waits for the stop.
//!
//! **The bound:** every socket is closed 15 s after the last overlapping
//! attempt began: one attempt's dial and answer (`CHANGE_BUDGET`). A commit
//! or a location is one wave of attempts; Welcomes refill theirs as each
//! ends, at most eight at once.
//!
//! Only sends are waited for. A fetch or a NIP-77 pass on the pool is cut by
//! a close, and asked again like any failed read.

use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use nostr_sdk::prelude::Client;
use tokio::runtime::Handle;
use tokio::sync::watch;

use super::error::RelayResult;
use super::live_sync::config::RELAY_LIFECYCLE_OP_TIMEOUT_SECS;
use super::manager::{close_pool, drop_publish_target, statuses, RelayManager};
use super::runtime_transport::FIRST_SEND_ROOM;
use super::types::RelayConnectionStatus;
#[cfg(any(test, feature = "test-utils"))]
use crate::test_seams::RelayMap;

// The bound above.
const _: () = assert!(FIRST_SEND_ROOM.as_secs() == 15);

/// The longest one close may keep attempts waiting.
const CLOSE_BOUND: Duration = Duration::from_secs(RELAY_LIFECYCLE_OP_TIMEOUT_SECS);

/// How long a request to close the pool lasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseUntil {
    /// Until the pool is next opened ([`SendPool::reopen`]): each later
    /// attempt closes it behind itself.
    Reopened,
    /// Until the pool has been closed once.
    Closed,
}

/// What uses the pool, and which closes of it are owed.
// Independent facts, any of which may hold together; not a state.
#[allow(clippy::struct_excessive_bools)]
#[derive(Default)]
pub struct Use {
    /// Attempts under way.
    attempts: usize,
    /// A close is under way: no attempt begins until it has ended.
    closing: bool,
    /// Asked [`CloseUntil::Reopened`].
    stands: bool,
    /// Asked [`CloseUntil::Closed`], and not closed since.
    once: bool,
}

/// One session's publish client, and what is under way on it.
///
/// It holds no session, so whoever keeps one keeps no session alive
/// (Security Rule 14), and it builds no client (Security Rule 16).
///
/// **No `Debug`**: the client's own names every relay.
pub struct SendPool {
    client: Client,
    usage: watch::Sender<Use>,
    /// What each waiter reads through.
    seen: watch::Receiver<Use>,
    /// A test's: where each relay's address is dialled instead.
    #[cfg(any(test, feature = "test-utils"))]
    map: std::sync::OnceLock<RelayMap>,
    /// A test's: no close ends by itself.
    #[cfg(test)]
    hangs: std::sync::atomic::AtomicBool,
}

impl SendPool {
    pub fn over(client: Client) -> Arc<Self> {
        let (usage, seen) = watch::channel(Use::default());
        Arc::new(Self {
            client,
            usage,
            seen,
            #[cfg(any(test, feature = "test-utils"))]
            map: std::sync::OnceLock::new(),
            #[cfg(test)]
            hangs: false.into(),
        })
    }

    /// Begins an attempt, once no close is under way: the pool is not closed
    /// until the guard is dropped.
    pub async fn attempt(self: &Arc<Self>) -> Attempt {
        loop {
            let begun = self.usage.send_if_modified(|usage| {
                usage.attempts += usize::from(!usage.closing);
                !usage.closing
            });
            if begun {
                return Attempt {
                    pool: Arc::clone(self),
                    runtime: Handle::current(),
                };
            }
            self.close_ended().await;
        }
    }

    /// Closes the pool: now when no attempt is under way, else as the last
    /// one ends, which is not waited for.
    pub async fn close_when_idle(self: &Arc<Self>, until: CloseUntil) {
        self.usage.send_modify(|usage| match until {
            CloseUntil::Reopened => usage.stands = true,
            CloseUntil::Closed => usage.once = true,
        });
        // In a task of its own: whoever asks may be dropped while it waits.
        let pool = Arc::clone(self);
        let made = tokio::spawn(async move {
            // One already under way may be `drop_relay`'s, of its relay alone.
            pool.close_ended().await;
            pool.close_if_owed(&Handle::current());
            pool.close_ended().await;
        });
        let _ = made.await;
    }

    /// Withdraws the close that stands ([`CloseUntil::Reopened`]), for a
    /// caller about to use the pool, and waits for one under way. One asked
    /// for once stays owed: what it is to close is still there.
    pub async fn reopen(&self) {
        self.usage.send_modify(|usage| usage.stands = false);
        self.close_ended().await;
    }

    /// Drops one relay from the pool. While an attempt is under way the whole
    /// pool is closed behind it instead: the attempt may be that relay's.
    async fn drop_relay(self: &Arc<Self>, url: &nostr::prelude::RelayUrl) {
        let Some(_closing) = self.begin_close(|_| true) else {
            return self.close_when_idle(CloseUntil::Closed).await;
        };
        let dropped = async {
            // The manager reads over this same client at the address itself,
            // so under a map a relay can have a socket at each.
            #[cfg(any(test, feature = "test-utils"))]
            if let Ok(Some(relay)) = self.client.relay(&self.dialled(url)).await {
                drop_publish_target(&self.client, &relay).await;
            }
            if let Ok(Some(relay)) = self.client.relay(url).await {
                drop_publish_target(&self.client, &relay).await;
            }
        };
        if !self.ended(dropped).await {
            // Cut by its bound: the next attempt out closes the pool instead.
            self.usage.send_modify(|usage| usage.once = true);
        }
    }

    /// Has every later send dial through `map`. Set once, before the
    /// session's first send; a later map is ignored.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn dial_through(&self, map: RelayMap) {
        let _ = self.map.set(map);
    }

    /// Where a send to the relay `url` is dialled: at `url`, but under a
    /// test's map. It names a socket and nothing else: what is kept per relay,
    /// here and in the durable record, stays under `url`.
    ///
    /// # Panics
    ///
    /// When the map answers an address Haven does not dial.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn dialled(&self, url: &nostr::prelude::RelayUrl) -> nostr::prelude::RelayUrl {
        self.map.get().map_or_else(
            || url.clone(),
            |map| {
                nostr::prelude::RelayUrl::parse(&map(url.as_str()))
                    .ok()
                    .filter(super::url_norm::may_dial)
                    .expect("a test's relay map answers an address Haven dials")
            },
        )
    }

    /// Resolves while no close is under way.
    pub async fn close_ended(&self) {
        // The sender is this pool's own, so the channel cannot close.
        let mut seen = self.seen.clone();
        let _ = seen.wait_for(|usage| !usage.closing).await;
    }

    /// Takes the pool for a close, when nothing uses it and `wanted`.
    pub fn begin_close(self: &Arc<Self>, wanted: impl FnOnce(&Use) -> bool) -> Option<Closing> {
        self.usage
            .send_if_modified(|usage| {
                let begins = usage.attempts == 0 && !usage.closing && wanted(usage);
                usage.closing |= begins;
                begins
            })
            .then(|| Closing(Arc::clone(self)))
    }

    /// Whether `close` ended within its bound.
    async fn ended(&self, close: impl Future<Output = ()> + Send) -> bool {
        let close = async {
            #[cfg(test)]
            if self.hangs.load(std::sync::atomic::Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
            close.await;
        };
        tokio::time::timeout(CLOSE_BOUND, close).await.is_ok()
    }

    /// Closes the pool in a task of its own when a close is owed and nothing
    /// uses it: whoever asks may be a future dropped at its next step.
    fn close_if_owed(self: &Arc<Self>, runtime: &Handle) {
        let Some(closing) = self.begin_close(|usage| usage.stands || usage.once) else {
            return;
        };
        runtime.spawn(async move {
            let pool = &closing.0;
            // One cut by its bound is still owed: the next attempt out makes it.
            if pool.ended(close_pool(&pool.client)).await {
                pool.usage.send_modify(|usage| usage.once = false);
            }
        });
    }
}

/// A close under way; dropping it lets attempts begin again.
pub struct Closing(Arc<SendPool>);

impl Drop for Closing {
    fn drop(&mut self) {
        self.0.usage.send_modify(|usage| usage.closing = false);
    }
}

/// An attempt under way. Its end, a dropped future's included — MDK drops the
/// sends still out once a commit has its one acknowledgement — makes the
/// close it held back.
pub struct Attempt {
    pool: Arc<SendPool>,
    /// The guard may be dropped outside any runtime.
    runtime: Handle,
}

impl Drop for Attempt {
    fn drop(&mut self) {
        self.pool.usage.send_modify(|usage| usage.attempts -= 1);
        self.pool.close_if_owed(&self.runtime);
    }
}

/// The pools of the sessions open in this process.
#[derive(Default)]
struct OpenPools(Mutex<Vec<Weak<SendPool>>>);

/// Written by [`list_open`] alone.
static OPEN_POOLS: OpenPools = OpenPools(Mutex::new(Vec::new()));

impl OpenPools {
    fn list(&self, pool: &Arc<SendPool>) {
        let mut listed = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        listed.retain(|held| held.strong_count() > 0);
        listed.push(Arc::downgrade(pool));
    }

    fn open(&self) -> Vec<Arc<SendPool>> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter_map(Weak::upgrade)
            .collect()
    }

    async fn close_when_idle(&self) {
        for pool in self.open() {
            pool.close_when_idle(CloseUntil::Closed).await;
        }
    }

    async fn drop_relay(&self, url: &str) -> RelayResult<()> {
        let url = RelayManager::validate_single_relay_url(url)?;
        for pool in self.open() {
            pool.drop_relay(&url).await;
        }
        Ok(())
    }

    async fn statuses(&self) -> Vec<RelayConnectionStatus> {
        let mut all = Vec::new();
        for pool in self.open() {
            all.extend(statuses(&pool.client).await);
        }
        all
    }
}

/// Lists the pool of a session just opened, for the calls below, which the
/// bridge makes from a handle that holds no session. The one writer of the
/// list is [`CircleManager::new`](crate::circle::CircleManager::new).
pub fn list_open(pool: &Arc<SendPool>) {
    OPEN_POOLS.list(pool);
}

/// Closes the send pool of every session open in this process, each once no
/// send is under way on it. No send is cut, and none is waited for.
pub async fn close_session_pools() {
    OPEN_POOLS.close_when_idle().await;
}

/// Drops the relay `url` from the send pool of every session open in this
/// process; a pool with a send under way is closed whole behind it. No send
/// is cut, and none is waited for.
///
/// # Errors
///
/// Returns [`RelayError::InvalidUrl`](super::RelayError::InvalidUrl) for a
/// URL Haven does not dial.
pub async fn drop_relay_from_session_pools(url: &str) -> RelayResult<()> {
    OPEN_POOLS.drop_relay(url).await
}

/// The connection status of every relay on the send pool of every session
/// open in this process.
pub async fn session_pool_statuses() -> Vec<RelayConnectionStatus> {
    OPEN_POOLS.statuses().await
}

#[cfg(test)]
mod tests {
    use nostr::prelude::Keys;

    use super::*;
    use crate::circle::CircleManager;
    use crate::relay::scripted_relay::ScriptedRelay;
    use crate::relay::RelayStatus;

    /// A pool with a socket up to each of `relays`.
    async fn connected_to(relays: &[&ScriptedRelay]) -> Arc<SendPool> {
        let pool = SendPool::over(RelayManager::new().publish_client().clone());
        dial(&pool, relays).await;
        assert_eq!(connected(&pool).await, relays.len(), "premise");
        pool
    }

    async fn dial(pool: &SendPool, relays: &[&ScriptedRelay]) {
        for relay in relays {
            pool.client.add_relay(relay.url()).await.expect("added");
        }
        pool.client.connect().and_wait(Duration::from_mins(1)).await;
    }

    async fn connected(pool: &SendPool) -> usize {
        statuses(&pool.client)
            .await
            .iter()
            .filter(|relay| relay.status == RelayStatus::Connected)
            .count()
    }

    #[tokio::test]
    async fn the_last_attempt_out_makes_a_close_asked_for_once() {
        let relay = ScriptedRelay::start();
        let pool = connected_to(&[&relay]).await;
        let (first, last) = (pool.attempt().await, pool.attempt().await);

        // Returns with both still under way.
        pool.close_when_idle(CloseUntil::Closed).await;
        drop(first);
        pool.close_ended().await;
        assert_eq!(connected(&pool).await, 1, "the last attempt was cut");
        drop(last);
        pool.close_ended().await;
        assert_eq!(connected(&pool).await, 0);

        // Made once: a later attempt closes nothing.
        let later = pool.attempt().await;
        dial(&pool, &[&relay]).await;
        drop(later);
        pool.close_ended().await;
        assert_eq!(connected(&pool).await, 1);
    }

    #[tokio::test]
    async fn a_close_asked_for_until_the_next_open_is_made_behind_every_attempt() {
        let relay = ScriptedRelay::start();
        let pool = connected_to(&[&relay]).await;
        pool.close_when_idle(CloseUntil::Reopened).await;
        assert_eq!(connected(&pool).await, 0);

        for _ in 0..2 {
            let attempt = pool.attempt().await;
            dial(&pool, &[&relay]).await;
            assert_eq!(connected(&pool).await, 1);
            drop(attempt);
            pool.close_ended().await;
            assert_eq!(connected(&pool).await, 0);
        }

        pool.reopen().await;
        let attempt = pool.attempt().await;
        dial(&pool, &[&relay]).await;
        drop(attempt);
        pool.close_ended().await;
        assert_eq!(connected(&pool).await, 1, "the open withdraws it");
    }

    /// A close that does not end is given up at its bound and stays owed,
    /// whichever it was: the next attempt out makes it.
    #[tokio::test]
    async fn a_close_given_up_at_its_bound_is_made_by_the_next_attempt_out() {
        use std::sync::atomic::Ordering::SeqCst;
        for until in [CloseUntil::Reopened, CloseUntil::Closed] {
            let relay = ScriptedRelay::start();
            let pool = connected_to(&[&relay]).await;
            pool.hangs.store(true, SeqCst);
            tokio::time::pause();
            pool.close_when_idle(until).await;
            tokio::time::resume();
            assert_eq!(connected(&pool).await, 1, "premise: it closed nothing");
            pool.hangs.store(false, SeqCst);

            drop(pool.attempt().await);
            pool.close_ended().await;
            assert_eq!(connected(&pool).await, 0, "{until:?}: no longer owed");
        }
    }

    /// Dropping a relay is given up at the same bound, and the next attempt
    /// out then closes the pool in its place.
    #[tokio::test]
    async fn a_relay_not_dropped_within_the_bound_is_gone_after_the_next_attempt() {
        use std::sync::atomic::Ordering::SeqCst;
        let relay = ScriptedRelay::start();
        let pool = connected_to(&[&relay]).await;
        let url = RelayManager::validate_single_relay_url(relay.url()).expect("a relay");
        pool.hangs.store(true, SeqCst);
        tokio::time::pause();
        pool.drop_relay(&url).await;
        tokio::time::resume();
        assert_eq!(connected(&pool).await, 1, "premise: it was not dropped");
        pool.hangs.store(false, SeqCst);

        drop(pool.attempt().await);
        pool.close_ended().await;
        assert!(pool.client.relays().await.is_empty());
    }

    /// A close asked for while another is under way is made when that one
    /// ends, though whoever asked is gone and no attempt follows.
    #[tokio::test]
    async fn a_close_asked_for_during_another_is_made_when_that_one_ends() {
        let relay = ScriptedRelay::start();
        let pool = connected_to(&[&relay]).await;
        let closing = pool.begin_close(|_| true).expect("nothing uses it");
        {
            let ask = pool.close_when_idle(CloseUntil::Closed);
            futures::pin_mut!(ask);
            assert!(futures::poll!(&mut ask).is_pending());
        }

        drop(closing);

        let mut seen = pool.seen.clone();
        let made = seen.wait_for(|usage| !usage.once);
        tokio::time::timeout(Duration::from_mins(1), made)
            .await
            .expect("the close was not made")
            .expect("the pool is open");
        assert_eq!(connected(&pool).await, 0);
    }

    /// A relay dropped while an attempt is out is gone once that attempt has
    /// ended, though the pool was opened in between.
    #[tokio::test]
    async fn a_relay_dropped_during_an_attempt_is_gone_after_it_whatever_opens_between() {
        let relay = ScriptedRelay::start();
        let pool = connected_to(&[&relay]).await;
        let attempt = pool.attempt().await;

        let url = RelayManager::validate_single_relay_url(relay.url()).expect("a relay");
        pool.drop_relay(&url).await;
        pool.reopen().await;
        assert_eq!(connected(&pool).await, 1, "the attempt was cut");
        drop(attempt);

        pool.close_ended().await;
        assert!(pool.client.relays().await.is_empty());
    }

    /// Under a test's relay map a relay has a socket where it is sent to and
    /// one where the manager read from it: dropping it leaves neither, and
    /// leaves every other relay.
    #[tokio::test]
    async fn a_relay_dropped_under_a_relay_map_leaves_neither_of_its_sockets() {
        let relays = [
            ScriptedRelay::start(),
            ScriptedRelay::start(),
            ScriptedRelay::start(),
        ];
        let [named, mapped, other] = &relays;
        let pool = connected_to(&[named, mapped, other]).await;
        let (from, to) = (
            RelayManager::validate_single_relay_url(named.url()).expect("a relay"),
            mapped.url().to_owned(),
        );
        let asked = from.clone();
        pool.dial_through(Arc::new(move |url| {
            assert!(url == asked.as_str(), "asked for another relay");
            to.clone()
        }));

        pool.drop_relay(&from).await;

        let left = pool.client.relays().await;
        assert_eq!(left.len(), 1);
        let kept = RelayManager::validate_single_relay_url(other.url()).expect("a relay");
        assert!(left.contains_key(&kept));
        assert_eq!(connected(&pool).await, 1);
    }

    /// Neither an attempt nor an open uses the pool while a close is under
    /// way: the close would cut what they dial.
    #[tokio::test]
    async fn an_attempt_and_an_open_wait_for_a_close_under_way() {
        let pool = connected_to(&[]).await;
        let closing = pool.begin_close(|_| true).expect("nothing uses it");
        let attempt = pool.attempt();
        let open = pool.reopen();
        futures::pin_mut!(attempt, open);
        assert!(futures::poll!(&mut attempt).is_pending());
        assert!(futures::poll!(&mut open).is_pending());

        drop(closing);

        let _attempt = attempt.await;
        open.await;
        assert!(pool.begin_close(|_| true).is_none(), "an attempt is out");
    }

    #[test]
    fn an_attempt_dropped_outside_the_runtime_still_makes_the_close() {
        let relay = ScriptedRelay::start();
        let runtime = tokio::runtime::Runtime::new().expect("a runtime");
        let (pool, attempt) = runtime.block_on(async {
            let pool = connected_to(&[&relay]).await;
            let attempt = pool.attempt().await;
            pool.close_when_idle(CloseUntil::Closed).await;
            (pool, attempt)
        });

        drop(attempt);

        runtime.block_on(async {
            pool.close_ended().await;
            assert_eq!(connected(&pool).await, 0);
        });
    }

    #[tokio::test]
    async fn a_dropped_relay_is_gone_and_one_with_an_attempt_out_goes_behind_it() {
        let (dropped, kept) = (ScriptedRelay::start(), ScriptedRelay::start());
        let pool = connected_to(&[&dropped, &kept]).await;
        let pools = OpenPools::default();
        pools.list(&pool);

        pools.drop_relay(dropped.url()).await.expect("a relay");
        let left = pools.statuses().await;
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].status, RelayStatus::Connected);

        let attempt = pool.attempt().await;
        pools.drop_relay(kept.url()).await.expect("a relay");
        assert_eq!(connected(&pool).await, 1, "the attempt was cut");
        drop(attempt);
        pool.close_ended().await;
        assert_eq!(connected(&pool).await, 0);

        assert!(pools.drop_relay("ws://relay.example.com").await.is_err());
    }

    #[tokio::test]
    async fn the_list_keeps_no_pool_open() {
        let pools = OpenPools::default();
        let pool = connected_to(&[]).await;
        pools.list(&pool);
        assert_eq!(pools.open().len(), 1);

        drop(pool);

        assert!(pools.open().is_empty());
    }

    /// A session the app opens is reached through no handle on it: its relays
    /// are told, dropped one at a time, and closed whole.
    #[tokio::test]
    async fn an_opened_sessions_pool_is_reached_without_the_session() {
        // Here, beside no test of a circle: opening a real session locks
        // SQLCipher's memory for the rest of the process, and each lock is a
        // system call.
        if keyring_core::get_default_store().is_none() {
            keyring_core::set_default_store(keyring_core::mock::Store::new().expect("a store"));
        }
        let (one, two) = (ScriptedRelay::start(), ScriptedRelay::start());
        let dir = tempfile::tempdir().expect("a directory");
        let manager = CircleManager::new(
            dir.path(),
            &Keys::generate(),
            Some(&"ab".repeat(32)),
            Arc::default(),
        )
        .expect("a manager");
        let pool = manager.host().send_pool();
        dial(pool, &[&one, &two]).await;
        assert_eq!(connected(pool).await, 2, "premise");
        assert_eq!(session_pool_statuses().await.len(), 2);

        drop_relay_from_session_pools(one.url())
            .await
            .expect("a relay");
        assert_eq!(connected(pool).await, 1);
        assert_eq!(session_pool_statuses().await.len(), 1);

        close_session_pools().await;
        assert_eq!(connected(pool).await, 0);
        assert!(session_pool_statuses().await.is_empty());
    }
}
