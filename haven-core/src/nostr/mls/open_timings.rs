//! How long the MLS session's open took, by stage, to a fixed bucket.
//!
//! MDK times its own open (`AccountDeviceRuntime::open_timings`). Haven keeps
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

/// How many migrations an open ran, to the bucket the number falls in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrationCountBucket {
    /// None: the store was already at this version's schema.
    None,
    /// 1 to 10.
    UpTo10,
    /// 11 to 100.
    UpTo100,
    /// More than 100.
    Over100,
}

/// What the store's migration came to at one open: how many steps ran and
/// how long they took, each to a bucket. The numbers themselves are not kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MigrationBuckets {
    /// How many migrations ran.
    pub ran: MigrationCountBucket,
    /// How long they took together.
    pub took: OpenDurationBucket,
}

impl MigrationBuckets {
    /// Buckets the store's own summary of its open, `(migrations, elapsed)`.
    pub(super) const fn of((ran, took): (usize, Duration)) -> Self {
        Self {
            ran: match ran {
                0 => MigrationCountBucket::None,
                1..=10 => MigrationCountBucket::UpTo10,
                11..=100 => MigrationCountBucket::UpTo100,
                _ => MigrationCountBucket::Over100,
            },
            took: OpenDurationBucket::of(took),
        }
    }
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

    #[test]
    fn a_migration_keeps_a_bucket_for_how_many_steps_ran_and_one_for_how_long() {
        use MigrationCountBucket as C;
        for (lowest, highest, bucket) in [
            (0, 0, C::None),
            (1, 10, C::UpTo10),
            (11, 100, C::UpTo100),
            (101, usize::MAX, C::Over100),
        ] {
            for ran in [lowest, highest] {
                assert_eq!(
                    MigrationBuckets::of((ran, Duration::from_millis(40))),
                    MigrationBuckets {
                        ran: bucket,
                        took: OpenDurationBucket::Under100Ms,
                    }
                );
            }
        }
        // One byte each: neither the count nor the duration is kept.
        assert_eq!(size_of::<MigrationBuckets>(), 2);
    }

    /// The open hands its own timings on: every stage once, the whole first,
    /// and no stage in a longer bucket than the whole it is part of.
    #[test]
    fn a_session_carries_the_buckets_of_its_own_open() {
        use SessionOpenPhase as P;
        let party = crate::nostr::mls::host::tests::Party::open();
        let buckets = party.host.open_timings();
        assert_eq!(
            buckets.map(|(phase, _)| phase),
            [P::Total, P::StorageOpen, P::EngineBuild, P::GroupHydration]
        );
        let (_, whole) = buckets[0];
        for (_, stage) in buckets {
            assert!(stage as u8 <= whole as u8);
        }
    }
}
