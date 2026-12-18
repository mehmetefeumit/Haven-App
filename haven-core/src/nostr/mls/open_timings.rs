//! How long the MLS session's open took, by stage, to a fixed bucket.
//!
//! MDK times its own open (`AccountDeviceSession::open_timings`). Haven keeps
//! each stage's bucket and nothing else — no duration, and not MDK's count of
//! quarantined groups, which is exact (Security Rule 15). It is read to rank
//! start-up work, and no log line carries it.

use std::time::Duration;

use marmot_session::SessionOpenTimings;

/// A stage of the session's open, as MDK divides it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionOpenPhase {
    /// The whole open.
    Total,
    /// Opening, keying and migrating the encrypted store.
    StorageOpen,
    /// Building the engine.
    EngineBuild,
    /// Listing and hydrating the stored groups.
    GroupHydration,
}

/// A duration, to the bucket it falls in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenDurationBucket {
    /// Under 10 ms.
    Under10Ms,
    /// 10 ms or more, under 30 ms.
    Under30Ms,
    /// 30 ms or more, under 100 ms.
    Under100Ms,
    /// 100 ms or more, under 300 ms.
    Under300Ms,
    /// 300 ms or more, under 1 s.
    Under1S,
    /// 1 s or more, under 3 s.
    Under3S,
    /// 3 s or more.
    AtLeast3S,
}

impl OpenDurationBucket {
    /// The bucket `elapsed` falls in.
    #[must_use]
    pub const fn of(elapsed: Duration) -> Self {
        match elapsed.as_millis() {
            0..10 => Self::Under10Ms,
            10..30 => Self::Under30Ms,
            30..100 => Self::Under100Ms,
            100..300 => Self::Under300Ms,
            300..1_000 => Self::Under1S,
            1_000..3_000 => Self::Under3S,
            _ => Self::AtLeast3S,
        }
    }
}

/// Every stage of one open with its bucket, [`SessionOpenPhase::Total`] first.
pub type SessionOpenBuckets = [(SessionOpenPhase, OpenDurationBucket); 4];

/// Buckets MDK's timings; its quarantined-group count is not carried over.
pub(super) const fn bucketed(timings: &SessionOpenTimings) -> SessionOpenBuckets {
    [
        (
            SessionOpenPhase::Total,
            OpenDurationBucket::of(timings.total),
        ),
        (
            SessionOpenPhase::StorageOpen,
            OpenDurationBucket::of(timings.storage_open),
        ),
        (
            SessionOpenPhase::EngineBuild,
            OpenDurationBucket::of(timings.engine_build),
        ),
        (
            SessionOpenPhase::GroupHydration,
            OpenDurationBucket::of(timings.group_hydration),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_bucket_starts_at_its_lower_bound_and_ends_just_under_the_next() {
        use OpenDurationBucket as B;
        let ms = Duration::from_millis;
        let just_under = |millis: u64| Duration::from_nanos(millis * 1_000_000 - 1);
        for (lowest, highest, bucket) in [
            (Duration::ZERO, just_under(10), B::Under10Ms),
            (ms(10), just_under(30), B::Under30Ms),
            (ms(30), just_under(100), B::Under100Ms),
            (ms(100), just_under(300), B::Under300Ms),
            (ms(300), just_under(1_000), B::Under1S),
            (ms(1_000), just_under(3_000), B::Under3S),
            (ms(3_000), Duration::MAX, B::AtLeast3S),
        ] {
            assert_eq!(B::of(lowest), bucket);
            assert_eq!(B::of(highest), bucket);
        }
    }

    #[test]
    fn each_stage_keeps_its_own_bucket_and_the_quarantined_count_goes_nowhere() {
        use OpenDurationBucket as B;
        use SessionOpenPhase as P;
        let timings = |groups_quarantined| SessionOpenTimings {
            total: Duration::from_secs(4),
            storage_open: Duration::from_millis(5),
            engine_build: Duration::from_millis(50),
            group_hydration: Duration::from_millis(500),
            groups_quarantined,
        };
        let buckets = bucketed(&timings(7));
        assert_eq!(
            buckets,
            [
                (P::Total, B::AtLeast3S),
                (P::StorageOpen, B::Under10Ms),
                (P::EngineBuild, B::Under100Ms),
                (P::GroupHydration, B::Under1S),
            ]
        );
        assert_eq!(
            buckets,
            bucketed(&timings(0)),
            "how many groups were quarantined must not show"
        );
        // One byte each: a bucket or a stage that carried a number would not fit.
        assert_eq!(
            size_of::<SessionOpenBuckets>(),
            2 * buckets.len(),
            "nothing but a stage and a bucket is kept per stage"
        );
    }

    /// The open hands its own timings on: every stage once, the whole first,
    /// and no stage in a longer bucket than the whole it is part of.
    #[test]
    fn a_session_carries_the_buckets_of_its_own_open() {
        use SessionOpenPhase as P;
        let dir = tempfile::TempDir::new().unwrap();
        let session = crate::nostr::mls::SessionManager::new_unencrypted(
            dir.path(),
            &nostr::prelude::Keys::generate(),
        )
        .expect("the session opens");
        let buckets = session.open_timings();
        assert_eq!(
            buckets.map(|(phase, _)| phase),
            [P::Total, P::StorageOpen, P::EngineBuild, P::GroupHydration]
        );
        let (_, whole) = buckets[0];
        for (_, stage) in buckets {
            assert!(stage as u8 <= whole as u8);
        }

        let manager = crate::circle::CircleManager::new_unencrypted(
            &dir.path().join("m"),
            &nostr::prelude::Keys::generate(),
        )
        .expect("the circle manager opens");
        assert_eq!(
            manager.session_open_timings(),
            manager.session().open_timings()
        );
    }
}
