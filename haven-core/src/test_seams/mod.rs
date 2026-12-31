//! What the soak rig reads, stages and times the product by.
//!
//! Compiled only with `test-utils`: none of it exists in a shipped build.

use std::sync::Arc;

// ── The clocks a session is opened on ────────────────────────────────────────

pub use cgka_engine::{ConvergenceClock, ConvergenceTime};
pub use cgka_traits::{SystemWallClock, Timestamp, WallClock};
pub use marmot_session::{MonotonicClock, SystemMonotonicClock};

/// Where a session's sends dial a relay, by the address the circle, the inbox
/// or the account names it by.
pub type RelayMap = Arc<dyn Fn(&str) -> String + Send + Sync>;
