//! Location data types.

use std::fmt;

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

/// Freshness window for a location update, in seconds.
///
/// Used as the offset for `LocationMessage::expires_at` (client-side
/// freshness signal). After this window passes, clients display the
/// event as stale / last-known rather than fresh. At 15 minutes and a
/// 2-minute nominal publish cadence, this covers ~7 missed publish cycles
/// before a location degrades to "stale" — providing resilience against
/// brief reconnects without holding stale data as "fresh".
///
/// Typed as `i64` to match `jiff::SignedDuration::from_secs`, so no
/// fallible conversion is needed at call sites.
pub const LOCATION_FRESHNESS_TTL_SECS: i64 = 15 * 60;

/// Receiver-side persistent retention window, in seconds.
///
/// Every receiver hard-codes this value when computing `purge_after`
/// for cached last-known-location rows. It is not configurable: stale
/// rows are dropped from disk after exactly 1 day, regardless of any
/// hint embedded in the encrypted payload.
pub const LOCATION_RETENTION_SECS: u64 = 24 * 60 * 60;

/// A location message shared with circle members.
///
/// Coordinates are sent at full GPS precision. Privacy-sensitive metadata
/// (device ID, altitude, speed, heading, raw accuracy) is never serialized.
///
/// # Example
///
/// ```
/// use haven_core::location::LocationMessage;
///
/// let location = LocationMessage::new(37.7749295, -122.4194155);
/// assert_eq!(location.latitude, 37.7749295);
/// assert_eq!(location.longitude, -122.4194155);
/// ```
#[derive(Clone, Serialize, Deserialize)]
pub struct LocationMessage {
    /// Latitude (exact GPS reading)
    pub latitude: f64,

    /// Longitude (exact GPS reading)
    pub longitude: f64,

    /// Geohash representation for compact location matching
    pub geohash: String,

    /// When location was recorded (UTC).
    ///
    /// On the wire an RFC 3339 string. jiff writes the fraction in as few digits
    /// as it needs and reads every shape chrono wrote (0, 3, 6 or 9 digits, `Z`);
    /// the chrono parser of earlier releases reads any count of digits, so a
    /// peer on either side reads the other.
    pub timestamp: Timestamp,

    /// When this location becomes stale (15 minutes default).
    ///
    /// Client-side freshness signal. After this timestamp, the event
    /// should be displayed as a last-known/stale position, not as
    /// fresh data. Distinct from the receiver-side persistence window
    /// (`LOCATION_RETENTION_SECS`, hard-coded at 1 day): this is when
    /// the displayed pin turns "stale", not when the row is purged.
    pub expires_at: Timestamp,

    /// Legacy sender display name.
    ///
    /// **New clients never populate this** — display names moved to public
    /// kind-0 profiles at the public-profile migration
    /// (`docs/PUBLIC_PROFILE_MIGRATION_PLAN.md`, D8). The field is retained only
    /// for read-tolerance: a location JSON from an OLD client that still carries
    /// a `display_name` key must deserialize cleanly (and be ignored), which the
    /// `#[serde(default, skip_serializing_if = "Option::is_none")]` here
    /// guarantees — the key is absent on serialize and optional on parse, and
    /// `deny_unknown_fields` must never be added (pinned by a wire-compat test).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,

    // Privacy-sensitive fields - NEVER serialized
    /// Device ID (not serialized for privacy)
    #[serde(skip)]
    pub device_id: Option<String>,

    /// Raw GPS accuracy in meters (not serialized for privacy)
    #[serde(skip)]
    pub raw_accuracy: Option<f64>,

    /// Altitude in meters (not serialized for privacy)
    #[serde(skip)]
    pub altitude: Option<f64>,

    /// Speed in meters/second (not serialized for privacy)
    #[serde(skip)]
    pub speed: Option<f64>,

    /// Heading in degrees (not serialized for privacy)
    #[serde(skip)]
    pub heading: Option<f64>,
}

impl fmt::Debug for LocationMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The two instants go too: a capture moment and a freshness deadline
        // place the sender in a timeline even with the position withheld.
        f.debug_struct("LocationMessage")
            .field("latitude", &"<redacted>")
            .field("longitude", &"<redacted>")
            .field("geohash", &"<redacted>")
            .field("display_name", &"<redacted>")
            .field("device_id", &"<redacted>")
            .field("raw_accuracy", &"<redacted>")
            .field("altitude", &"<redacted>")
            .field("speed", &"<redacted>")
            .field("heading", &"<redacted>")
            .finish_non_exhaustive()
    }
}

impl LocationMessage {
    /// Creates a new `LocationMessage` with the exact GPS coordinates.
    ///
    /// Geohash is generated at precision 8 (~19m × 38m cell).
    /// `expires_at` is set to `LOCATION_FRESHNESS_TTL_SECS` (15 minutes) from
    /// now — this is the freshness window, not the persistence window.
    ///
    /// # Arguments
    ///
    /// * `lat` - Latitude from GPS
    /// * `lon` - Longitude from GPS
    ///
    /// # Examples
    ///
    /// ```
    /// use haven_core::location::LocationMessage;
    ///
    /// let location = LocationMessage::new(37.7749295, -122.4194155);
    /// assert_eq!(location.latitude, 37.7749295);
    /// assert_eq!(location.longitude, -122.4194155);
    /// assert_eq!(location.geohash.len(), 8);
    /// ```
    #[must_use]
    pub fn new(lat: f64, lon: f64) -> Self {
        use crate::location::geohash::location_to_geohash;

        // SECURITY: Input validation - ensure coordinates are valid.
        // Latitude must be -90.0 to 90.0, Longitude must be -180.0 to 180.0.
        let validated_lat = if lat.is_finite() && (-90.0..=90.0).contains(&lat) {
            lat
        } else {
            0.0
        };

        let validated_lon = if lon.is_finite() && (-180.0..=180.0).contains(&lon) {
            lon
        } else {
            0.0
        };

        let now = Timestamp::now();
        Self {
            latitude: validated_lat,
            longitude: validated_lon,
            geohash: location_to_geohash(validated_lat, validated_lon, 8),
            timestamp: now,
            expires_at: now + SignedDuration::from_secs(LOCATION_FRESHNESS_TTL_SECS),
            display_name: None,
            device_id: None,
            raw_accuracy: None,
            altitude: None,
            speed: None,
            heading: None,
        }
    }

    /// Checks if this location has expired.
    ///
    /// # Examples
    ///
    /// ```
    /// use haven_core::location::LocationMessage;
    ///
    /// let location = LocationMessage::new(37.7749, -122.4194);
    /// assert!(!location.is_expired());
    /// ```
    #[must_use]
    pub fn is_expired(&self) -> bool {
        Timestamp::now() > self.expires_at
    }

    /// Creates a `LocationMessage` from a string.
    ///
    /// # Errors
    ///
    /// Returns an error if the string is invalid or missing required fields.
    pub fn from_string(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }

    /// Converts this `LocationMessage` to a string.
    ///
    /// Note: Privacy-sensitive fields (`device_id`, `altitude`, etc.) are NOT included.
    ///
    /// # Errors
    ///
    /// Returns an error if serialization fails (extremely rare).
    pub fn to_string(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }
}

/// Settings for location sharing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocationSettings {
    /// Update interval in minutes (5-60)
    pub update_interval_minutes: u32,
}

impl Default for LocationSettings {
    fn default() -> Self {
        Self {
            update_interval_minutes: 5,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    // `float_cmp` is inverted here: EXACT equality is the assertion. These
    // coordinates must survive verbatim (a sanitizer that nudged a value would
    // silently move a user on the map), and the rejection tests must land on the
    // literal `0.0` sentinel — an epsilon compare would accept `1e-300` as
    // "rejected" and hide a validator that stopped clamping.
    #[allow(clippy::float_cmp)]
    fn location_message_new_preserves_exact_coordinates() {
        let location = LocationMessage::new(37.774_929_5, -122.419_415_5);

        assert_eq!(location.latitude, 37.774_929_5);
        assert_eq!(location.longitude, -122.419_415_5);
    }

    #[test]
    fn location_message_geohash_has_8_characters() {
        let location = LocationMessage::new(37.7749, -122.4194);
        assert_eq!(location.geohash.len(), 8);
    }

    #[test]
    fn location_message_not_expired_when_created() {
        let location = LocationMessage::new(37.7749, -122.4194);
        assert!(!location.is_expired());
    }

    #[test]
    fn location_message_is_expired_when_past_expiration() {
        let mut location = LocationMessage::new(37.7749, -122.4194);
        location.expires_at = Timestamp::now() - SignedDuration::from_hours(1);
        assert!(location.is_expired());
    }

    #[test]
    fn location_message_json_excludes_private_fields() {
        let mut location = LocationMessage::new(37.7749, -122.4194);
        location.device_id = Some("secret-device-id".to_string());
        location.altitude = Some(100.0);
        location.speed = Some(5.5);
        location.heading = Some(270.0);
        location.raw_accuracy = Some(10.0);

        let json = location.to_string().unwrap();

        assert!(!json.contains("device_id"));
        assert!(!json.contains("secret-device-id"));
        assert!(!json.contains("altitude"));
        assert!(!json.contains("speed"));
        assert!(!json.contains("heading"));
        assert!(!json.contains("raw_accuracy"));

        assert!(json.contains("latitude"));
        assert!(json.contains("longitude"));
        assert!(json.contains("geohash"));
        assert!(json.contains("timestamp"));
        assert!(json.contains("expires_at"));
    }

    #[test]
    fn location_message_debug_redacts_sensitive_values() {
        // Regression guard for Security Rule #6: the custom Debug impl must
        // keep coordinates/geohash/identity out of any `{:?}` rendering (logs,
        // panic messages, error chains, anyhow/eyre reports).
        let mut location = LocationMessage::new(37.774_929_5, -122.419_415_5);
        location.display_name = Some("Alice Bramble".to_string());
        location.device_id = Some("secret-device-id".to_string());

        crate::assert_debug_redacted!(
            &location,
            "LocationMessage",
            &[
                "37.7749",
                "122.4194",
                &location.geohash,
                "Alice Bramble",
                "secret-device-id",
                &location.timestamp.as_second().to_string(),
            ]
        );
        let debug = format!("{location:?}");

        assert!(
            !debug.contains("37.7749"),
            "Debug output leaked latitude: {debug}"
        );
        assert!(
            !debug.contains("122.4194"),
            "Debug output leaked longitude: {debug}"
        );
        assert!(
            !debug.contains(&location.geohash),
            "Debug output leaked geohash: {debug}"
        );
        assert!(
            !debug.contains("Alice Bramble"),
            "Debug output leaked display_name: {debug}"
        );
        assert!(
            !debug.contains("secret-device-id"),
            "Debug output leaked device_id: {debug}"
        );
        // Non-vacuous: confirm the redacting Debug impl actually ran.
        assert!(
            debug.contains("<redacted>"),
            "Debug output should contain redaction markers: {debug}"
        );
        // An absolute capture instant is a timeline position (Rule 15).
        assert!(
            !debug.contains(&location.timestamp.as_second().to_string()),
            "Debug output leaked the capture instant: {debug}"
        );
    }

    #[test]
    // Exact equality is the assertion — see the note on the first
    // `#[allow(clippy::float_cmp)]` in this module.
    #[allow(clippy::float_cmp)]
    fn location_message_roundtrip_json() {
        let original = LocationMessage::new(37.7749, -122.4194);
        let json = original.to_string().unwrap();
        let deserialized = LocationMessage::from_string(&json).unwrap();

        assert_eq!(original.latitude, deserialized.latitude);
        assert_eq!(original.longitude, deserialized.longitude);
        assert_eq!(original.geohash, deserialized.geohash);
    }

    #[test]
    fn location_settings_default_values() {
        let settings = LocationSettings::default();
        assert_eq!(settings.update_interval_minutes, 5);
    }

    // SECURITY TESTS - Input Validation

    #[test]
    // Exact equality is the assertion — see the note on the first
    // `#[allow(clippy::float_cmp)]` in this module.
    #[allow(clippy::float_cmp)]
    fn location_message_rejects_nan_latitude() {
        let location = LocationMessage::new(f64::NAN, -122.4194);
        assert_eq!(location.latitude, 0.0);
    }

    #[test]
    // Exact equality is the assertion — see the note on the first
    // `#[allow(clippy::float_cmp)]` in this module.
    #[allow(clippy::float_cmp)]
    fn location_message_rejects_nan_longitude() {
        let location = LocationMessage::new(37.7749, f64::NAN);
        assert_eq!(location.longitude, 0.0);
    }

    #[test]
    // Exact equality is the assertion — see the note on the first
    // `#[allow(clippy::float_cmp)]` in this module.
    #[allow(clippy::float_cmp)]
    fn location_message_rejects_infinity_latitude() {
        let location = LocationMessage::new(f64::INFINITY, -122.4194);
        assert_eq!(location.latitude, 0.0);
    }

    #[test]
    // Exact equality is the assertion — see the note on the first
    // `#[allow(clippy::float_cmp)]` in this module.
    #[allow(clippy::float_cmp)]
    fn location_message_rejects_out_of_range_latitude() {
        let location = LocationMessage::new(91.0, -122.4194);
        assert_eq!(location.latitude, 0.0);

        let location2 = LocationMessage::new(-91.0, -122.4194);
        assert_eq!(location2.latitude, 0.0);
    }

    #[test]
    // Exact equality is the assertion — see the note on the first
    // `#[allow(clippy::float_cmp)]` in this module.
    #[allow(clippy::float_cmp)]
    fn location_message_rejects_out_of_range_longitude() {
        let location = LocationMessage::new(37.7749, 181.0);
        assert_eq!(location.longitude, 0.0);

        let location2 = LocationMessage::new(37.7749, -181.0);
        assert_eq!(location2.longitude, 0.0);
    }

    #[test]
    // Exact equality is the assertion — see the note on the first
    // `#[allow(clippy::float_cmp)]` in this module.
    #[allow(clippy::float_cmp)]
    fn location_message_accepts_valid_boundaries() {
        let north_pole = LocationMessage::new(90.0, 0.0);
        assert_eq!(north_pole.latitude, 90.0);

        let south_pole = LocationMessage::new(-90.0, 0.0);
        assert_eq!(south_pole.latitude, -90.0);

        let date_line = LocationMessage::new(0.0, 180.0);
        assert_eq!(date_line.longitude, 180.0);

        let neg_date_line = LocationMessage::new(0.0, -180.0);
        assert_eq!(neg_date_line.longitude, -180.0);
    }

    // DISPLAY NAME TESTS
    //
    // New clients never populate `LocationMessage.display_name` (names moved to
    // public kind-0 profiles at the migration). The field survives only for
    // read-tolerance of OLD-client location JSON; the sanitizer that guards it
    // now lives in `crate::directory` alongside the search fold, and is tested
    // there. These tests cover the serde read-tolerance only.

    #[test]
    fn display_name_none_by_default() {
        let location = LocationMessage::new(0.0, 0.0);
        assert_eq!(location.display_name, None);
    }

    #[test]
    fn display_name_serialized_when_present() {
        // A locally-set display_name still round-trips through serde (the field
        // remains for read-tolerance) — `skip_serializing_if` emits the key only
        // when the value is `Some`.
        let mut location = LocationMessage::new(0.0, 0.0);
        location.display_name = Some("Alice".to_string());
        let json = location.to_string().unwrap();
        assert!(json.contains("\"display_name\":\"Alice\""));
    }

    #[test]
    fn display_name_omitted_when_none() {
        let location = LocationMessage::new(0.0, 0.0);
        let json = location.to_string().unwrap();
        assert!(!json.contains("display_name"));
    }

    #[test]
    // Exact equality is the assertion — see the note on the first
    // `#[allow(clippy::float_cmp)]` in this module.
    #[allow(clippy::float_cmp)]
    fn unknown_legacy_fields_are_ignored() {
        // Older Haven builds emitted a `precision` field; deserialization must
        // tolerate it (and any other unknown field) for forward compatibility.
        let json = r#"{"latitude":0.0,"longitude":0.0,"geohash":"s0000000","timestamp":"2025-01-01T00:00:00Z","expires_at":"2025-01-02T00:00:00Z","precision":"Enhanced","retention_secs":86400}"#;
        let location = LocationMessage::from_string(json).unwrap();
        assert_eq!(location.latitude, 0.0);
        assert_eq!(location.longitude, 0.0);
    }

    #[test]
    fn new_client_ignores_legacy_display_name_field_in_location_json() {
        // Wire-compat (public-profile migration D8): an OLD client still emits a
        // `display_name` key inside its location JSON. A NEW client (which never
        // sends the key) MUST deserialize that payload cleanly — the field is
        // read-tolerant, NOT rejected. This test pins that `deny_unknown_fields`
        // never creeps onto `LocationMessage` (which would hard-fail every
        // location from an old client) and that the coordinate/timestamp fields
        // read correctly alongside the legacy name.
        let json = r#"{"latitude":37.7749295,"longitude":-122.4194155,"geohash":"9q8yyk8y","timestamp":"2025-01-01T00:00:00Z","expires_at":"2025-01-01T00:15:00Z","display_name":"Old Client Name"}"#;

        let location = LocationMessage::from_string(json)
            .expect("a location carrying a legacy display_name must deserialize, not hard-error");

        // (a) Coordinate / freshness data reads correctly.
        assert!((location.latitude - 37.774_929_5).abs() < f64::EPSILON);
        assert!((location.longitude + 122.419_415_5).abs() < f64::EPSILON);
        assert_eq!(location.geohash, "9q8yyk8y");
        assert_eq!(location.timestamp.as_second(), 1_735_689_600);
        assert_eq!(location.expires_at.as_second(), 1_735_690_500);

        // (b) The legacy name deserialized into the read-tolerant field; new
        // clients simply ignore it (names now come from public kind-0 profiles).
        assert_eq!(location.display_name.as_deref(), Some("Old Client Name"));
    }

    // WIRE TIMESTAMP TESTS
    //
    // The strings below are what `LocationMessage::new` and chrono's serializer
    // wrote before the move to jiff, captured from that code: every release up
    // to it sends these shapes, and this build must read each to the instant it
    // names.

    #[test]
    fn every_timestamp_shape_chrono_wrote_parses_to_its_instant() {
        let cases: [(&str, i128); 12] = [
            ("2025-01-01T00:00:00Z", 1_735_689_600_000_000_000),
            ("2025-01-01T00:00:00.000000001Z", 1_735_689_600_000_000_001),
            ("2025-01-01T00:00:00.000000010Z", 1_735_689_600_000_000_010),
            ("2025-01-01T00:00:00.000100Z", 1_735_689_600_000_100_000),
            ("2025-01-01T00:00:00.120Z", 1_735_689_600_120_000_000),
            ("2025-01-01T00:00:00.123Z", 1_735_689_600_123_000_000),
            ("2025-01-01T00:00:00.123456Z", 1_735_689_600_123_456_000),
            ("2025-01-01T00:00:00.123456789Z", 1_735_689_600_123_456_789),
            ("2025-01-01T00:00:00.500Z", 1_735_689_600_500_000_000),
            ("2025-01-01T00:00:00.999999999Z", 1_735_689_600_999_999_999),
            ("2026-12-26T02:50:43.784877102Z", 1_798_253_443_784_877_102),
            ("1969-12-31T23:59:59.500Z", -500_000_000),
        ];
        for (wire, nanos) in cases {
            let json = format!(
                r#"{{"latitude":0.0,"longitude":0.0,"geohash":"s0000000","timestamp":"{wire}","expires_at":"{wire}"}}"#
            );
            let location = LocationMessage::from_string(&json)
                .unwrap_or_else(|_| panic!("a chrono-era timestamp must parse: {wire}"));
            assert_eq!(location.timestamp.as_nanosecond(), nanos, "{wire}");
            assert_eq!(location.expires_at.as_nanosecond(), nanos, "{wire}");
        }
    }

    #[test]
    fn a_timestamp_is_written_as_utc_rfc3339_with_the_fewest_fraction_digits() {
        let cases: [(i64, i32, &str); 6] = [
            (1_735_689_600, 0, "2025-01-01T00:00:00Z"),
            (1_735_689_600, 1, "2025-01-01T00:00:00.000000001Z"),
            (1_735_689_600, 120_000_000, "2025-01-01T00:00:00.12Z"),
            (1_735_689_600, 500_000_000, "2025-01-01T00:00:00.5Z"),
            (1_735_689_600, 123_456_000, "2025-01-01T00:00:00.123456Z"),
            (1_798_253_443, 784_877_102, "2026-12-26T02:50:43.784877102Z"),
        ];
        for (secs, nanos, wire) in cases {
            let mut location = LocationMessage::new(0.0, 0.0);
            location.timestamp = Timestamp::new(secs, nanos).unwrap();
            location.expires_at = location.timestamp;
            let json = location.to_string().unwrap();
            assert!(
                json.contains(&format!(r#""timestamp":"{wire}","expires_at":"{wire}""#)),
                "{json}"
            );
            assert_eq!(
                LocationMessage::from_string(&json).unwrap().timestamp,
                location.timestamp
            );
        }
    }

    #[test]
    fn what_new_writes_is_the_shape_earlier_releases_read() {
        // `YYYY-MM-DDTHH:MM:SS`, an optional `.` and one to nine digits, `Z`:
        // a shape the chrono RFC 3339 parser of earlier releases accepts.
        let json = LocationMessage::new(0.0, 0.0).to_string().unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        for field in ["timestamp", "expires_at"] {
            let wire = value[field].as_str().unwrap();
            let bytes = wire.as_bytes();
            let digit = |i: usize| bytes[i].is_ascii_digit();
            assert!(bytes.len() >= 20, "{wire}");
            assert!(
                (0..4)
                    .chain([5, 6, 8, 9, 11, 12, 14, 15, 17, 18])
                    .all(digit),
                "{wire}"
            );
            assert_eq!(
                [bytes[4], bytes[7], bytes[10], bytes[13], bytes[16]],
                *b"--T::",
                "{wire}"
            );
            assert_eq!(bytes.last(), Some(&b'Z'), "{wire}");
            let fraction = &wire[19..wire.len() - 1];
            assert!(
                fraction.is_empty()
                    || (fraction.starts_with('.')
                        && (2..=10).contains(&fraction.len())
                        && fraction[1..].bytes().all(|b| b.is_ascii_digit())),
                "{wire}"
            );
        }
    }

    // FRESHNESS WINDOW TESTS

    #[test]
    fn expires_at_uses_freshness_ttl() {
        let location = LocationMessage::new(0.0, 0.0);
        assert_eq!(
            location.expires_at.duration_since(location.timestamp),
            SignedDuration::from_secs(LOCATION_FRESHNESS_TTL_SECS)
        );
    }

    #[test]
    fn location_retention_secs_is_pinned_at_one_day() {
        // Read through a `let` for the same reason as the freshness/jitter
        // pins elsewhere in this crate — see `clock_skew_threshold_is_pinned`
        // in `relay/clock_skew.rs`.
        let retention = LOCATION_RETENTION_SECS;
        // The receiver-side persistence horizon, disclosed as "stays on their
        // phones for up to a day" (leaveCircleDialogBody). NARROWING silently
        // makes that promise generous (a stale peer location disappears sooner
        // than users are told); WIDENING silently makes it false. Neither
        // direction is caught by anything else: the derivation site only
        // asserts `purge_after > timestamp`, and the overwrite-on-write
        // property is pinned in `circle::manager::tests::
        // upsert_last_known_location_overwrites_caller_supplied_purge_after`.
        assert_eq!(retention, 24 * 60 * 60, "LOCATION_RETENTION_SECS moved");
    }

    #[test]
    fn display_name_deserialization_with_field() {
        let json = r#"{"latitude":0.0,"longitude":0.0,"geohash":"s0000000","timestamp":"2025-01-01T00:00:00Z","expires_at":"2025-01-02T00:00:00Z","display_name":"Bob"}"#;
        let location = LocationMessage::from_string(json).unwrap();
        assert_eq!(location.display_name, Some("Bob".to_string()));
    }

    #[test]
    fn display_name_roundtrip() {
        // A locally-set display_name survives serialize → deserialize (field
        // retained for read-tolerance).
        let mut original = LocationMessage::new(37.7749, -122.4194);
        original.display_name = Some("Alice".to_string());
        let json = original.to_string().unwrap();
        let deserialized = LocationMessage::from_string(&json).unwrap();
        assert_eq!(deserialized.display_name, Some("Alice".to_string()));
    }
}
