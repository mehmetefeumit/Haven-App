//! Concurrency tests for `CircleManager`.
//!
//! These tests exist because the FFI wrapper (`CircleManagerFfi` in
//! `haven/rust_builder/src/api.rs`) was changed from
//! `tokio::sync::Mutex<CoreCircleManager>` to `Arc<CoreCircleManager>` so
//! that concurrent Dart→Rust calls no longer serialise behind a single
//! global lock. The mechanical sketch of the refactor is sound only if
//! `CircleManager` is itself safe to call concurrently from many threads
//! — every test below would have hit a data race, panic, or DB
//! corruption under the old assumption that it wasn't.
//!
//! Each test exercises a different concurrent access pattern:
//!
//! 1. `concurrent_contact_writes_are_safe` — many writers hammering
//!    `set_contact` for distinct keys, then a single reader verifying
//!    every row landed.
//! 2. `concurrent_reads_and_writes_are_safe` — read/write interleaving
//!    on overlapping keys (verifies the storage's internal mutex
//!    actually serialises writes correctly).
//! 3. `concurrent_last_known_upserts_are_idempotent` — overlapping
//!    writes for the **same** sender (the realistic
//!    location-broadcast race) leave a single row with the latest
//!    timestamp.
//! 4. `concurrent_prune_and_upsert_do_not_deadlock` — pruning runs in
//!    parallel with upserts; no deadlock and no negative-time row
//!    survives.
//!
//! **Not tested here**: concurrent MLS `encrypt_location`/`decrypt_location`
//! for the same group. MDK's `create_message` performs a non-atomic
//! read-modify-write on MLS group state, so concurrent calls for the same
//! group can race on the epoch counter. The Dart-side callers are
//! responsible for serialising MLS operations per group. Testing this
//! requires a full MLS key exchange and belongs in a separate integration
//! test file.
//!
//! All tests use `CircleManager::new_unencrypted` to avoid keyring
//! dependencies in CI.

use std::sync::Arc;
use std::thread;

use haven_core::circle::{CircleManager, LastKnownLocation};
use tempfile::TempDir;

/// 32-byte hex pubkey derived from a u64 seed (deterministic, valid).
fn pubkey(seed: u64) -> String {
    let mut bytes = [0u8; 32];
    bytes[..8].copy_from_slice(&seed.to_be_bytes());
    hex::encode(bytes)
}

fn make_location(ngid: [u8; 32], sender: &str, ts: i64) -> LastKnownLocation {
    LastKnownLocation {
        nostr_group_id: ngid,
        sender_pubkey: sender.to_string(),
        latitude: 12.34,
        longitude: 56.78,
        geohash: "u4pruydqqvj".to_string(),
        display_name: None,
        timestamp: ts,
        expires_at: ts + 3600,
        purge_after: ts + 7200,
        updated_at: ts,
    }
}

#[test]
fn concurrent_contact_writes_are_safe() {
    let dir = TempDir::new().expect("temp dir");
    let manager = Arc::new(
        CircleManager::new_unencrypted(dir.path(), &nostr::prelude::Keys::generate())
            .expect("manager"),
    );

    let writers: Vec<_> = (0..16u64)
        .map(|i| {
            let m = manager.clone();
            thread::spawn(move || {
                for j in 0..32u64 {
                    let pk = pubkey(i * 1000 + j);
                    let name = format!("user_{i}_{j}");
                    m.set_contact(&pk, Some(&name), None)
                        .expect("set_contact must not fail under concurrency");
                }
            })
        })
        .collect();
    for w in writers {
        w.join().expect("writer panicked");
    }

    let all = manager.get_all_contacts().expect("get_all_contacts");
    assert_eq!(all.len(), 16 * 32, "every concurrent write must be visible");
}

#[test]
fn concurrent_reads_and_writes_are_safe() {
    let dir = TempDir::new().expect("temp dir");
    let manager = Arc::new(
        CircleManager::new_unencrypted(dir.path(), &nostr::prelude::Keys::generate())
            .expect("manager"),
    );

    // Seed.
    for i in 0..20u64 {
        manager
            .set_contact(&pubkey(i), Some(&format!("seed_{i}")), None)
            .expect("seed");
    }

    // Deterministically derive the exact set of keys each writer thread will
    // insert, so we can assert *every* concurrent write landed rather than a
    // weak lower bound. The reader/writer split (`(t + j) % 2`) is pure
    // arithmetic, and the writer key `1000 + t*100 + j` is collision-free
    // (j < 40 < 100), so the expected set is fully predictable up front.
    let mut expected_writer_keys: Vec<String> = Vec::new();
    for t in 0..8u64 {
        for j in 0..40u64 {
            if (t + j) % 2 != 0 {
                expected_writer_keys.push(pubkey(1000 + (t * 100) + j));
            }
        }
    }

    let mut handles = Vec::new();
    for t in 0..8u64 {
        let m = manager.clone();
        handles.push(thread::spawn(move || {
            for j in 0..40u64 {
                if (t + j) % 2 == 0 {
                    // Reader: existing seeded keys.
                    let pk = pubkey(j % 20);
                    let _ = m.get_contact(&pk).expect("get_contact");
                } else {
                    // Writer: distinct keys to avoid logical conflicts.
                    let pk = pubkey(1000 + (t * 100) + j);
                    m.set_contact(&pk, Some("mixed"), None)
                        .expect("set_contact");
                }
            }
        }));
    }
    for h in handles {
        h.join().expect("worker panicked");
    }

    // Every concurrent write must be durable: each expected writer key is
    // present AND the total row count equals the 20 seeds plus every write
    // (no lost updates, no phantom rows from interleaving with readers).
    let all = manager.get_all_contacts().expect("get_all_contacts");
    let stored: std::collections::HashSet<String> = all.iter().map(|c| c.pubkey.clone()).collect();
    for pk in &expected_writer_keys {
        assert!(
            stored.contains(pk),
            "a concurrent write was lost: writer key missing from storage"
        );
    }
    assert_eq!(
        all.len(),
        20 + expected_writer_keys.len(),
        "row count must equal seeds + every concurrent write (no lost or phantom rows)"
    );
}

#[test]
fn concurrent_last_known_upserts_are_idempotent() {
    let dir = TempDir::new().expect("temp dir");
    let manager = Arc::new(
        CircleManager::new_unencrypted(dir.path(), &nostr::prelude::Keys::generate())
            .expect("manager"),
    );

    let ngid = [42u8; 32];
    manager.keep_circle_row_for_test(ngid);
    let sender = pubkey(7);

    // 16 threads × 50 writes for the SAME (circle, sender). The store ranks a
    // fix by `min(timestamp, ceiling)` with ties on `timestamp`, and each
    // write's `updated_at` is its own `timestamp` (`make_location`), so every
    // rank collapses to the timestamp and the maximum survives regardless of
    // thread scheduling order.
    let handles: Vec<_> = (0..16i64)
        .map(|t| {
            let m = manager.clone();
            let s = sender.clone();
            thread::spawn(move || {
                for j in 0..50i64 {
                    let ts = 1_000_000 + (t * 100) + j;
                    let loc = make_location(ngid, &s, ts);
                    m.upsert_last_known_location(&loc)
                        .expect("upsert must not fail");
                }
            })
        })
        .collect();
    for h in handles {
        h.join().expect("upsert worker panicked");
    }

    // Snapshot must contain exactly one row for this sender.
    let rows = manager
        .snapshot_last_known_for_circle(&ngid, 0)
        .expect("snapshot");
    let mine: Vec<_> = rows.iter().filter(|r| r.sender_pubkey == sender).collect();
    assert_eq!(mine.len(), 1, "exactly one row per (circle, sender)");

    // The surviving timestamp must be the maximum we wrote.
    let max_ts = 1_000_000 + (15 * 100) + 49;
    assert_eq!(mine[0].timestamp, max_ts, "latest write must win");
}

#[test]
fn concurrent_prune_and_upsert_do_not_deadlock() {
    let dir = TempDir::new().expect("temp dir");
    let manager = Arc::new(
        CircleManager::new_unencrypted(dir.path(), &nostr::prelude::Keys::generate())
            .expect("manager"),
    );

    let ngid = [9u8; 32];
    manager.keep_circle_row_for_test(ngid);

    // Writers insert rows whose `purge_after` is sometimes in the past so
    // the parallel pruner has actual work to do.
    let writers: Vec<_> = (0..8u64)
        .map(|t| {
            let m = manager.clone();
            thread::spawn(move || {
                for j in 0..50u64 {
                    let sender = pubkey(t * 1000 + j);
                    let mut loc = make_location(ngid, &sender, 2_000_000);
                    if j % 2 == 0 {
                        loc.purge_after = 1; // already expired
                    }
                    m.upsert_last_known_location(&loc).expect("upsert");
                }
            })
        })
        .collect();

    let pruners: Vec<_> = (0..4)
        .map(|_| {
            let m = manager.clone();
            thread::spawn(move || {
                for _ in 0..20 {
                    let _ = m.prune_expired_last_known(10).expect("prune");
                }
            })
        })
        .collect();

    for w in writers {
        w.join().expect("writer panicked");
    }
    for p in pruners {
        p.join().expect("pruner panicked");
    }

    // After everything settles, run one final prune and verify via a
    // snapshot with now=0 (no purge_after filtering in the snapshot query)
    // that all rows were truly deleted, not just filtered.
    manager
        .prune_expired_last_known(i64::MAX)
        .expect("final prune");
    let rows = manager
        .snapshot_last_known_for_circle(&ngid, 0)
        .expect("snapshot");
    assert!(
        rows.is_empty(),
        "no row should survive a final prune at far-future now"
    );
}
