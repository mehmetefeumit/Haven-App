//! Which lifecycle the live plane serves, and what a pass of its drive is
//! held to.
//!
//! [`Lifecycle`] is the one place that decides, in two questions kept
//! apart: in which mode a hold takes in what it receives at an ingest or an
//! advance ([`Lifecycle::receives`]) and whether a pass drives the session's
//! circles, and in which mode ([`Lifecycle::drives`]). Only the foreground
//! makes a commit. A background burst makes none and finishes what a relay
//! has already been sent ([`DriveMode::FinishOnly`]); a pause drives nothing;
//! a session that has only been started takes in and finishes as a burst
//! does (privacy invariant `INV-R-THE-FOREGROUND-IS-CLAIMED-NEVER-INFERRED`).
//!
//! The foreground is never inferred from which call arrived. Each entry that
//! can begin it takes its caller's [`Claim`], and begins it on
//! [`Claim::Foreground`] alone.

use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;

use tokio::sync::watch;

use crate::circle::CircleManager;
use crate::relay::fanout::{DriveMode, FanoutClock, ModeSource, WallClock};

/// What the caller of a session entry says of the app at the moment it
/// calls: carried by the call, because this crate cannot see the screen.
///
/// The app makes [`Self::Foreground`] only while its lifecycle state reads
/// `resumed`, and [`Self::Nothing`] for every other reading — an unset
/// state, a transient one, no binding at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Claim {
    /// The app's lifecycle state reads `resumed`. On Android that is the
    /// activity resumed AND its window focused.
    Foreground,
    /// Nothing is claimed: the app is in the background, or cannot say.
    Nothing,
}

/// Which lifecycle a session is serving.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lifecycle {
    /// Started — a start claims nothing — and claimed for by no caller
    /// since: a background wake that cold-launched the process, a launch
    /// whose first frame has not arrived, a visit that ended while the start
    /// was in flight; or the foreground's until its caller said the app has
    /// left its user, and not yet paused.
    Launched,
    /// A caller has claimed the foreground ([`Claim::Foreground`]): the
    /// claim made once a start has returned or by the heal that follows a
    /// resume, the app's resume, the user's own repair, or the
    /// subscription-health tick.
    Foreground,
    /// A background burst that is open: its REQs are issued and its sockets
    /// are up, until the pause that ends it.
    Burst,
    /// A pause, or a session being stopped: no REQ and no socket.
    Background,
}

impl Lifecycle {
    /// How a session in this lifecycle takes in what the engine hands it at
    /// an ingest or an advance.
    ///
    /// In the foreground as a plane that drives: every commit and proposal
    /// is recorded as a durable fanout in the hold that staged it
    /// ([`DriveMode::Full`]). In a background burst, and while a pause
    /// drains what was already downloaded, as a plane that makes no commit:
    /// what was received is settled inputs-only, nothing is staged, and
    /// nothing leaves the device from the ingest ([`DriveMode::FinishOnly`]);
    /// and so does a session that has only been started, which a background
    /// wake that cold-launched the process also is.
    #[must_use]
    pub const fn receives(self) -> DriveMode {
        match self {
            Self::Foreground => DriveMode::Full,
            Self::Launched | Self::Burst | Self::Background => DriveMode::FinishOnly,
        }
    }

    /// Whether a session in this lifecycle begins a drive of the stored
    /// records, and in which mode: the full one in the foreground; the one
    /// that only finishes in a background burst and in a session nobody has
    /// claimed the foreground for; none while paused, when every socket is
    /// down and none may come up.
    ///
    /// A pass that began in the foreground and outlives it goes on in
    /// [`DriveMode::FinishOnly`] ([`Leash`]).
    #[must_use]
    pub const fn drives(self) -> Option<DriveMode> {
        match self {
            Self::Foreground => Some(DriveMode::Full),
            Self::Launched | Self::Burst => Some(DriveMode::FinishOnly),
            Self::Background => None,
        }
    }
}

/// The session's current [`Lifecycle`], shared with the processor's passes.
///
/// `SeqCst` on both sides, with the processor's count of runtime calls under
/// way: a pause writes this and then reads the count, a call counts itself
/// and then reads this, and one of the two must see the other.
#[derive(Debug)]
pub(super) struct LifecycleCell {
    state: AtomicU8,
    /// How many times the lifecycle has changed: a pass that began before
    /// one of them is not in the lifecycle that follows it.
    changes: AtomicU64,
}

impl LifecycleCell {
    pub(super) const fn new() -> Self {
        Self {
            state: AtomicU8::new(Lifecycle::Launched as u8),
            changes: AtomicU64::new(0),
        }
    }

    pub(super) fn get(&self) -> Lifecycle {
        match self.state.load(Ordering::SeqCst) {
            x if x == Lifecycle::Foreground as u8 => Lifecycle::Foreground,
            x if x == Lifecycle::Burst as u8 => Lifecycle::Burst,
            x if x == Lifecycle::Background as u8 => Lifecycle::Background,
            _ => Lifecycle::Launched,
        }
    }

    pub(super) fn set(&self, lifecycle: Lifecycle) {
        let was = self.state.swap(lifecycle as u8, Ordering::SeqCst);
        if was != lifecycle as u8 {
            self.changes.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// How many times the lifecycle has changed.
    pub(super) fn changes(&self) -> u64 {
        self.changes.load(Ordering::SeqCst)
    }

    /// `Launched` becomes `Foreground`, and the answer is whether it did; a
    /// background lifecycle is left as it is, since only its own next open
    /// ends it.
    pub(super) fn prove_foreground(&self) -> bool {
        self.change(Lifecycle::Launched, Lifecycle::Foreground)
    }

    /// `Foreground` becomes `Launched`: the app has left its user, and the
    /// pause that says so has still to end the session's work. Any other
    /// lifecycle is left as it is.
    pub(super) fn end_foreground(&self) {
        self.change(Lifecycle::Foreground, Lifecycle::Launched);
    }

    /// `from` becomes `to`, and the answer is whether it did.
    fn change(&self, from: Lifecycle, to: Lifecycle) -> bool {
        let changed = self
            .state
            .compare_exchange(from as u8, to as u8, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok();
        if changed {
            self.changes.fetch_add(1, Ordering::SeqCst);
        }
        changed
    }
}

/// What the live plane's drive passes read time from.
///
/// Every relay call of a pass is the session's own, made through the
/// session transport inside the host hold the pass takes; the driver only
/// says when a pass's wake ends and when a stored send is due again.
pub struct LiveDriver {
    /// The clock a pass's deadline and its next due instant are read on.
    pub clock: Arc<dyn FanoutClock>,
}

impl Default for LiveDriver {
    /// The device's clock.
    fn default() -> Self {
        Self {
            clock: Arc::new(WallClock),
        }
    }
}

/// A session's wall clock, as a pass reads it.
struct SessionWall(Arc<dyn cgka_traits::WallClock>);

impl FanoutClock for SessionWall {
    fn now_ms(&self) -> u64 {
        self.0.now_ms()
    }
}

impl LiveDriver {
    /// On the clock `circle`'s session was opened on: the device's, in a
    /// shipped build.
    pub(super) fn of(circle: &CircleManager) -> Self {
        Self {
            clock: Arc::new(SessionWall(circle.host().clocks().0)),
        }
    }
}

/// What one pass of the live plane's drive is held to: the mode it is in, and
/// whether it may begin another circle.
///
/// A leash is taken in the lifecycle its pass begins in and belongs to that
/// stretch of it alone. It reads [`DriveMode::Full`] only when it was taken
/// in the foreground and that foreground has not ended since; taken anywhere
/// else — a background burst, a session only started — it reads
/// [`DriveMode::FinishOnly`] from its first read to its last, whatever the
/// lifecycle becomes. So a leash only ever narrows, and one taken outside the
/// foreground never reads `Full` at all.
///
/// Once the lifecycle it was taken in has changed — the foreground ended, a
/// burst was paused, a started session was claimed — or the session is being
/// stopped, the pass begins no further circle ([`ModeSource::stands`]): the
/// lifecycle that follows has a pass of its own. A runtime call already
/// begun runs to its end with its fold.
pub(super) struct Leash<'a> {
    pub(super) lifecycle: &'a LifecycleCell,
    /// The session's cancellation, when a session owns the processor.
    pub(super) halt: Option<watch::Receiver<bool>>,
    /// The mode the pass began in and [`LifecycleCell::changes`] when the
    /// leash was taken; `None` when it was taken in a lifecycle that drives
    /// nothing.
    began: Option<(DriveMode, u64)>,
}

impl<'a> Leash<'a> {
    /// The leash of a pass that begins now.
    pub(super) fn over(lifecycle: &'a LifecycleCell, halt: Option<watch::Receiver<bool>>) -> Self {
        // The count before the lifecycle: a change between the two reads
        // shows in one of them.
        let changes = lifecycle.changes();
        let began = lifecycle.get().drives().map(|mode| (mode, changes));
        Self {
            lifecycle,
            halt,
            began,
        }
    }

    /// The leash of a pass a burst's open begins before it writes the
    /// burst's lifecycle: whatever the lifecycle is, it stands until that
    /// lifecycle next changes or the session is stopped, and reads
    /// [`DriveMode::FinishOnly`] throughout — what the pass may send is the
    /// gate's to decide.
    pub(super) fn opening(
        lifecycle: &'a LifecycleCell,
        halt: Option<watch::Receiver<bool>>,
    ) -> Self {
        let began = Some((DriveMode::FinishOnly, lifecycle.changes()));
        Self {
            lifecycle,
            halt,
            began,
        }
    }

    /// Whether the lifecycle this leash was taken in drives at all.
    pub(super) const fn runs(&self) -> bool {
        self.began.is_some()
    }
}

impl ModeSource for Leash<'_> {
    fn mode(&self) -> DriveMode {
        match self.began {
            Some((DriveMode::Full, at)) if at == self.lifecycle.changes() => DriveMode::Full,
            _ => DriveMode::FinishOnly,
        }
    }

    /// Whether the lifecycle this leash was taken in still stands and the
    /// session is not being stopped: only then may its pass begin a circle.
    fn stands(&self) -> bool {
        self.began
            .is_some_and(|(_, at)| at == self.lifecycle.changes())
            && !self.halt.as_ref().is_some_and(|halt| *halt.borrow())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The one decision, for both questions. Only the foreground makes a
    /// commit and drives in full. A burst, a pause and a session only
    /// started take in what they receive without making one; a burst and a
    /// session only started finish what is stored, and a pause drives
    /// nothing.
    #[test]
    fn only_the_foreground_makes_commits_and_a_pause_drives_nothing() {
        let (full, finishing) = (DriveMode::Full, DriveMode::FinishOnly);
        assert_eq!(
            [
                Lifecycle::Foreground,
                Lifecycle::Burst,
                Lifecycle::Background,
                Lifecycle::Launched,
            ]
            .map(|lifecycle| (lifecycle.receives(), lifecycle.drives())),
            [
                (full, Some(full)),
                (finishing, Some(finishing)),
                (finishing, None),
                (finishing, Some(finishing)),
            ],
        );
    }

    /// A session that has only been started is not in the foreground until a
    /// foreground caller says so, and a background one is never made
    /// foreground by that caller alone. The answer says which happened, once.
    #[test]
    fn a_started_session_becomes_foreground_only_when_proven_and_a_background_one_never() {
        let cell = LifecycleCell::new();
        assert_eq!(cell.get(), Lifecycle::Launched);
        assert!(cell.prove_foreground());
        assert_eq!(cell.get(), Lifecycle::Foreground);
        assert!(
            !cell.prove_foreground(),
            "a session already in the foreground was said to have just entered it",
        );
        cell.set(Lifecycle::Background);
        assert!(!cell.prove_foreground());
        assert_eq!(cell.get(), Lifecycle::Background);
    }

    /// A leash only narrows. Taken in the foreground it reads full until
    /// that foreground ends, and never again; taken outside the foreground —
    /// a session only started, a background burst, a pause — it never reads
    /// full, whatever the lifecycle becomes afterwards.
    #[test]
    fn a_leash_reads_full_only_in_the_foreground_it_was_taken_in() {
        let cell = LifecycleCell::new();
        cell.set(Lifecycle::Foreground);
        let leash = Leash::over(&cell, None);
        assert_eq!(leash.mode(), DriveMode::Full);
        cell.set(Lifecycle::Background);
        assert_eq!(leash.mode(), DriveMode::FinishOnly);
        cell.set(Lifecycle::Foreground);
        assert_eq!(leash.mode(), DriveMode::FinishOnly);

        for outside in [Lifecycle::Launched, Lifecycle::Burst, Lifecycle::Background] {
            let cell = LifecycleCell::new();
            cell.set(outside);
            let leash = Leash::over(&cell, None);
            assert_eq!(leash.mode(), DriveMode::FinishOnly);
            cell.set(Lifecycle::Foreground);
            assert_eq!(
                leash.mode(),
                DriveMode::FinishOnly,
                "a leash taken outside the foreground widened when the foreground came",
            );
        }
    }

    /// A pass runs where its lifecycle drives and nowhere else, and holds its
    /// relays only while that very stretch stands: a burst's pass takes none
    /// once the burst is paused, nor in the burst after it; a started
    /// session's takes none once the session is claimed.
    #[test]
    fn a_leash_runs_where_its_lifecycle_drives_and_stands_until_that_lifecycle_changes() {
        let cell = LifecycleCell::new();
        cell.set(Lifecycle::Background);
        assert!(
            !Leash::over(&cell, None).runs(),
            "a pass began while the session was paused",
        );

        cell.set(Lifecycle::Burst);
        let burst = Leash::over(&cell, None);
        assert!(burst.runs() && burst.stands());
        cell.set(Lifecycle::Burst);
        assert!(burst.stands(), "a burst opened again ended its own pass");
        cell.set(Lifecycle::Background);
        assert!(!burst.stands());
        cell.set(Lifecycle::Burst);
        assert!(
            !burst.stands(),
            "a pass of one burst took a relay in the next",
        );

        let cell = LifecycleCell::new();
        let started = Leash::over(&cell, None);
        assert!(started.runs() && started.stands());
        assert!(cell.prove_foreground());
        assert!(
            !started.stands() && started.mode() == DriveMode::FinishOnly,
            "a pass begun before the claim went on as the foreground's",
        );
    }

    /// A pass begins no further circle once its session is being stopped,
    /// though the lifecycle it was taken in has not changed.
    #[test]
    fn a_leash_stands_no_longer_once_its_session_is_being_stopped() {
        let cell = LifecycleCell::new();
        cell.set(Lifecycle::Foreground);
        let (halt, halted) = watch::channel(false);
        let leash = Leash::over(&cell, Some(halted));
        assert!(leash.runs() && leash.stands());
        halt.send_replace(true);
        assert!(
            !leash.stands(),
            "a pass went on beginning circles after its session was stopped",
        );
        assert!(
            Leash::over(&cell, None).stands(),
            "a pass no session owns read a stop",
        );
    }
}
