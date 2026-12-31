//! Every arm of every enum the bridge exposes, through the generated codec
//! and back: an encoder and a decoder that disagree on one is well-typed and
//! silent. The Dart half is held by the pin over the generated files
//! (`scripts/ci/check_generated_bridge_pinned.sh`), not here.

use flutter_rust_bridge::for_generated::{
    into_leak_vec_ptr, Dart2RustMessageSse, SseDeserializer, SseSerializer,
};

use crate::api::{
    AcceptFailureFfi, BacklogOutcomeFfi, BurstOpenFfi, ChangeNoteFfi, CircleEngineStateFfi,
    CircleSelectionOutcomeFfi, CircleSelectionStateFfi, DeviceClockComplaintFfi, DirectoryTierFfi,
    FfiRelayEventKind, FfiSyncStatusReason, ForceReleaseOutcomeFfi, GiftWrapIntakeFailureFfi,
    InboxReadFfi, KeyPackageAdmissionFfi, KpMaintenanceActionFfi, LeaveStatusFfi, LiveLifecycleFfi,
    LocationMessageResultKindFfi, LocationPublishFfi, LogAliasClassFfi, MemberLookupVerdictFfi,
    OpenDurationBucketFfi, OpenFailureKindFfi, OwnProfileRelayAnswerFfi, OwnPublishHoldFfi,
    OwnRelayStatusFfi, ProfileSyncOutcomeFfi, PublishRefusalFfi, PublishStatusFfi,
    ReceiveVerdictFfi, RecoveryCauseFfi, RefusalFfi, ReinviteResultFfi, RelayListActionFfi,
    RelayTypeFfi, RepairKindFfi, SendHeldFfi, SessionOpenPhaseFfi, SkipReasonFfi,
    SubscriptionHealthActionFfi,
};
use crate::frb_generated::{SseDecode, SseEncode};

/// `value`, as the other side of the bridge would read it.
fn crossed<T: SseEncode + SseDecode>(value: T) -> T {
    let mut serializer = SseSerializer::new();
    value.sse_encode(&mut serializer);
    let (bytes, len) = into_leak_vec_ptr(serializer.cursor.into_inner());
    // SAFETY: `bytes` and `len` are the vector leaked just above, taken back
    // here once.
    let message = unsafe { Dart2RustMessageSse::from_wire(bytes, len, len) };
    let mut deserializer = SseDeserializer::new(message);
    let read = T::sse_decode(&mut deserializer);
    deserializer.end();
    read
}

/// The names of the enums listed, each arm of each checked. The match has no
/// wildcard, so an arm the list lacks breaks compilation.
macro_rules! cross_each {
    ($($bridged:ident { $($arm:ident)+ })+) => {{
        $($(
            assert!(
                matches!(crossed($bridged::$arm), $bridged::$arm),
                concat!(stringify!($bridged), "::", stringify!($arm), " crossed as another arm"),
            );
        )+)+
        $(let _: fn($bridged) = |arm| match arm { $($bridged::$arm => {})+ };)+
        [$(stringify!($bridged)),+]
    }};
}

#[test]
#[allow(clippy::cognitive_complexity, clippy::too_many_lines)]
fn every_arm_of_every_bridged_enum_crosses_as_itself() {
    let listed = cross_each! {
        AcceptFailureFfi {
            NeedsNewInvite RejoinConfirmationRequired OwnChangeUnresolved
        }
        BacklogOutcomeFfi {
            Settled TimedOut
        }
        BurstOpenFfi {
            Opened NoSession
        }
        ChangeNoteFfi {
            RemovalUndone ChangeUndone MayBeOutOfStep ReinviteOwed ChangeUnrecorded
            QueuedChangeDropped QueuedChangesHeld UnreadChange UnreadLocation
            AwaitsForeground QueuedRemovalDropped ChangeWithdrawn WelcomeOwed
            RoutingCollision CircleFull WelcomeTooLarge
        }
        CircleEngineStateFfi {
            Live Quarantined Disbanded Removed Unrecoverable
        }
        CircleSelectionOutcomeFfi {
            Stored UnknownCircle
        }
        CircleSelectionStateFfi {
            NeverChosen NoCircle Circle
        }
        DeviceClockComplaintFfi {
            Ahead Behind Unspecified
        }
        DirectoryTierFfi {
            Current Recent
        }
        FfiRelayEventKind {
            Location GroupUpdate Welcome Status
        }
        FfiSyncStatusReason {
            Connecting Connected Reconnecting Disconnected Unprocessable InboxError
            RelayError SessionStarted SessionStopped BackgroundResumed Paused RefetchOwed
        }
        ForceReleaseOutcomeFfi {
            NoSession Drained StopTimedOut
        }
        GiftWrapIntakeFailureFfi {
            Unusable StoreFailed
        }
        InboxReadFfi {
            Served Refused Incomplete Unreached
        }
        KeyPackageAdmissionFfi {
            Admissible NeedsUpdate Unusable
        }
        KpMaintenanceActionFfi {
            AlreadyHealthy SeededD RepublishedStableD RotatedExpiringMaterial
            AwaitingResetAcknowledgement AwaitingForeground
        }
        LeaveStatusFfi {
            Proposed Pending Completed NotLeaving ForegroundOnly AdminMustStepDown
            CircleNotFound EngineHeld
        }
        LiveLifecycleFfi {
            NoSession Stopped Launched Foreground Burst Paused
        }
        LocationMessageResultKindFfi {
            Location Joined GroupUpdate Invalidated Unrecoverable
        }
        LocationPublishFfi {
            Accepted Refused Unreachable Expired Ended ClockAhead ClockBehind
            ClockUnspecified
        }
        LogAliasClassFfi {
            Circle Peer Event Relay KeyPackage Subscription
        }
        MemberLookupVerdictFfi {
            Found NotFound LookupIncomplete
        }
        OpenDurationBucketFfi {
            Under10Ms Under30Ms Under100Ms Under300Ms Under1S Under3S AtLeast3S
        }
        OpenFailureKindFfi {
            SessionHeld StoreUnreadable Other
        }
        OwnProfileRelayAnswerFfi {
            Unanswered Published Absent
        }
        OwnPublishHoldFfi {
            AwaitingResetAcknowledgement NoRelaysConfigured PublishingSuppressed
        }
        OwnRelayStatusFfi {
            Checking Current Publishing Missing Outdated Refused Unconfirmed NoAnswer
        }
        ProfileSyncOutcomeFfi {
            NothingPending Published UploadFailed PublishFailed PoolUnderflow
        }
        PublishRefusalFfi {
            GroupMessage GiftWrap InvalidEvent InvalidRelay
        }
        PublishStatusFfi {
            Confirmed Unresolved RolledBack Queued Refused
        }
        ReceiveVerdictFfi {
            Applied Deferred NoEvidence
        }
        RecoveryCauseFfi {
            Disbanded Removed Unrecoverable Quarantined RoutingCollision Leaving Stalled
            RelaysRequireAuth RemovalUnmade DepartureDue AwaitsForeground AwaitingRelays
            Acknowledged StagedWithoutRecord StoredInput
        }
        RefusalFfi {
            LeaveInProgress ForegroundOnly MissingWelcomeRelays EngineHeld
            SendBlockedByDeparture RoutingCollision NoLocationRelay CircleFull
        }
        ReinviteResultFfi {
            ReissuedAwaitingRelays Queued NotDue Unsettled KeyPackageMissing NoInbox
            GaveUp Ended Unmade
        }
        RelayListActionFfi {
            Suppressed AlreadyCurrent Republished AwaitingResetAcknowledgement
            NothingConfigured Unacknowledged AwaitingForeground
        }
        RelayTypeFfi {
            Inbox Nip65 Profile
        }
        RepairKindFfi {
            Scheduled Skipped Deferred Refused
        }
        SendHeldFfi {
            AwaitingRelays Acknowledged StagedWithoutRecord DepartureDue AwaitsForeground
            RemovalUnmade Leaving Disbanded RoutingCollision StoredInput Nothing Stopped
        }
        SessionOpenPhaseFfi {
            Total StorageOpen EngineBuild GroupHydration
        }
        SkipReasonFfi {
            EpochNotStable EpochUnrecoverable RecentEpochChange RecentInboundTraffic
            PendingProposal RotatedRecently
        }
        SubscriptionHealthActionFfi {
            EngineOff Healthy Resubscribed TargetedReanchor Paused AwaitingForeground
        }
    };
    let mut declared: Vec<&str> = include_str!("api.rs")
        .lines()
        .filter_map(|line| line.strip_prefix("pub enum "))
        .map(|rest| rest.trim_end_matches(" {"))
        .collect();
    declared.sort_unstable();
    assert_eq!(
        listed.to_vec(),
        declared,
        "an enum of the bridge is not listed here"
    );
}
