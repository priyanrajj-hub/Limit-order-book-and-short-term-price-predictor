use std::collections::VecDeque;

use chrono::{DateTime, Utc};

use crate::binance::{DepthUpdateEvent, ParsedDepthSnapshot};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncState {
    Buffering {
        first_u: Option<u64>,
        buffered: usize,
        stale_retries: u32,
    },
    Synced {
        local_update_id: u64,
        last_event_ts: DateTime<Utc>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncAction {
    NeedSnapshot,
    RefetchSnapshot {
        snapshot_last_update_id: u64,
        first_buffered_u: u64,
    },
    IgnoreStale,
    ApplyUpdate(DepthUpdateEvent),
    ApplySyncedSnapshotAndUpdates {
        snapshot: ParsedDepthSnapshot,
        updates: Vec<DepthUpdateEvent>,
    },
    GapDetected {
        expected_next_id: Option<i64>,
        received_first_id: Option<i64>,
        reason: &'static str,
        details: String,
    },
}

/// Deterministic Binance Spot order-book synchronisation state machine per symbol.
///
/// Implements the official Spot depth sync protocol:
/// 1. Buffer `<symbol>@depth@100ms` events and record `U` of the first event.
/// 2. Fetch REST depth snapshot (`limit=5000`).
/// 3. If `snapshot.lastUpdateId < first_U`, refetch the snapshot.
/// 4. Drop buffered events where `u <= snapshot.lastUpdateId`.
/// 5. Verify bridging (`U <= local_update_id + 1`) and detect any sequence gap (`U > local_update_id + 1`).
#[derive(Debug)]
pub struct SymbolSyncEngine {
    pub symbol: String,
    buffer: VecDeque<DepthUpdateEvent>,
    first_u: Option<u64>,
    stale_retries: u32,
    snapshot_in_flight: bool,
    local_update_id: Option<u64>,
    last_event_ts: Option<DateTime<Utc>>,
    max_stale_retries: u32,
}

impl SymbolSyncEngine {
    pub fn new(symbol: impl Into<String>) -> Self {
        Self {
            symbol: symbol.into(),
            buffer: VecDeque::with_capacity(256),
            first_u: None,
            stale_retries: 0,
            snapshot_in_flight: false,
            local_update_id: None,
            last_event_ts: None,
            max_stale_retries: 10,
        }
    }

    pub fn state(&self) -> SyncState {
        match self.local_update_id {
            Some(local_update_id) => SyncState::Synced {
                local_update_id,
                last_event_ts: self.last_event_ts.unwrap_or_else(Utc::now),
            },
            None => SyncState::Buffering {
                first_u: self.first_u,
                buffered: self.buffer.len(),
                stale_retries: self.stale_retries,
            },
        }
    }

    pub fn is_synced(&self) -> bool {
        self.local_update_id.is_some()
    }

    pub fn snapshot_in_flight(&self) -> bool {
        self.snapshot_in_flight
    }

    pub fn mark_snapshot_requested(&mut self) {
        self.snapshot_in_flight = true;
    }

    pub fn reset_on_disconnect(&mut self) {
        self.buffer.clear();
        self.first_u = None;
        self.stale_retries = 0;
        self.snapshot_in_flight = false;
        self.local_update_id = None;
        self.last_event_ts = None;
    }

    pub fn on_depth_event(&mut self, ev: DepthUpdateEvent) -> Vec<SyncAction> {
        let Some(local_id) = self.local_update_id else {
            if self.first_u.is_none() {
                self.first_u = Some(ev.first_update_id);
            }
            let need_snap = !self.snapshot_in_flight;
            self.buffer.push_back(ev);
            return if need_snap {
                vec![SyncAction::NeedSnapshot]
            } else {
                vec![]
            };
        };

        if ev.final_update_id <= local_id {
            return vec![SyncAction::IgnoreStale];
        }

        if ev.first_update_id > local_id + 1 {
            let expected = (local_id + 1) as i64;
            let received = ev.first_update_id as i64;
            self.reset_on_disconnect();
            self.first_u = Some(ev.first_update_id);
            self.buffer.push_back(ev);
            return vec![
                SyncAction::GapDetected {
                    expected_next_id: Some(expected),
                    received_first_id: Some(received),
                    reason: "sequence_gap",
                    details: format!(
                        "{} live sequence gap: expected U <= {}, received U={}",
                        self.symbol, expected, received
                    ),
                },
                SyncAction::NeedSnapshot,
            ];
        }

        self.local_update_id = Some(ev.final_update_id);
        self.last_event_ts = Some(ev.ts);
        vec![SyncAction::ApplyUpdate(ev)]
    }

    pub fn on_snapshot(&mut self, snap: ParsedDepthSnapshot) -> Vec<SyncAction> {
        self.snapshot_in_flight = false;

        let Some(first_u) = self.first_u else {
            return vec![];
        };

        if snap.last_update_id < first_u {
            self.stale_retries += 1;
            if self.stale_retries > self.max_stale_retries {
                let first_u_i64 = first_u as i64;
                let snap_id_i64 = snap.last_update_id as i64;
                self.reset_on_disconnect();
                return vec![SyncAction::GapDetected {
                    expected_next_id: Some(first_u_i64),
                    received_first_id: Some(snap_id_i64),
                    reason: "snapshot_stale",
                    details: format!(
                        "{} snapshot remained older than buffered first_U={} after {} attempts (lastUpdateId={})",
                        self.symbol, first_u, self.max_stale_retries, snap.last_update_id
                    ),
                }];
            }
            return vec![SyncAction::RefetchSnapshot {
                snapshot_last_update_id: snap.last_update_id,
                first_buffered_u: first_u,
            }];
        }

        // Drop buffered events with u <= snapshot.lastUpdateId
        while let Some(front) = self.buffer.front() {
            if front.final_update_id <= snap.last_update_id {
                self.buffer.pop_front();
            } else {
                break;
            }
        }

        let mut local_id = snap.last_update_id;
        let mut updates = Vec::with_capacity(self.buffer.len());

        while let Some(ev) = self.buffer.pop_front() {
            if ev.final_update_id <= local_id {
                continue;
            }
            if ev.first_update_id > local_id + 1 {
                let expected = (local_id + 1) as i64;
                let received = ev.first_update_id as i64;
                self.reset_on_disconnect();
                self.first_u = Some(ev.first_update_id);
                self.buffer.push_back(ev);
                return vec![
                    SyncAction::GapDetected {
                        expected_next_id: Some(expected),
                        received_first_id: Some(received),
                        reason: "sequence_gap",
                        details: format!(
                            "{} buffered sequence gap during snapshot align: expected U <= {}, got U={}",
                            self.symbol, expected, received
                        ),
                    },
                    SyncAction::NeedSnapshot,
                ];
            }
            local_id = ev.final_update_id;
            self.last_event_ts = Some(ev.ts);
            updates.push(ev);
        }

        self.stale_retries = 0;
        self.local_update_id = Some(local_id);
        if self.last_event_ts.is_none() {
            self.last_event_ts = Some(snap.ts);
        }

        vec![SyncAction::ApplySyncedSnapshotAndUpdates {
            snapshot: snap,
            updates,
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_depth(first_u: u64, final_u: u64) -> DepthUpdateEvent {
        let now = Utc::now();
        DepthUpdateEvent {
            symbol: "BTCUSDT".into(),
            ts: now,
            received_at: now,
            first_update_id: first_u,
            final_update_id: final_u,
            bid_prices: vec![4_700_000_000_000],
            bid_qtys: vec![100_000_000],
            ask_prices: vec![4_700_100_000_000],
            ask_qtys: vec![100_000_000],
        }
    }

    fn mk_snap(last_update_id: u64) -> ParsedDepthSnapshot {
        ParsedDepthSnapshot {
            symbol: "BTCUSDT".into(),
            ts: Utc::now(),
            last_update_id,
            bid_prices: vec![4_700_000_000_000],
            bid_qtys: vec![200_000_000],
            ask_prices: vec![4_700_100_000_000],
            ask_qtys: vec![200_000_000],
        }
    }

    #[test]
    fn retries_when_snapshot_older_than_first_buffered_event() {
        let mut eng = SymbolSyncEngine::new("BTCUSDT");
        assert_eq!(
            eng.on_depth_event(mk_depth(100, 105)),
            vec![SyncAction::NeedSnapshot]
        );
        eng.mark_snapshot_requested();
        let actions = eng.on_snapshot(mk_snap(99));
        assert_eq!(
            actions,
            vec![SyncAction::RefetchSnapshot {
                snapshot_last_update_id: 99,
                first_buffered_u: 100
            }]
        );
        assert!(!eng.is_synced());
    }

    #[test]
    fn drops_stale_events_and_bridges_cleanly() {
        let mut eng = SymbolSyncEngine::new("BTCUSDT");
        assert_eq!(
            eng.on_depth_event(mk_depth(100, 104)),
            vec![SyncAction::NeedSnapshot]
        );
        eng.mark_snapshot_requested();
        assert!(eng.on_depth_event(mk_depth(105, 110)).is_empty());
        assert!(eng.on_depth_event(mk_depth(111, 115)).is_empty());

        let actions = eng.on_snapshot(mk_snap(107));
        assert_eq!(actions.len(), 1);
        match &actions[0] {
            SyncAction::ApplySyncedSnapshotAndUpdates { snapshot, updates } => {
                assert_eq!(snapshot.last_update_id, 107);
                // Event (100..=104) must be dropped; (105..=110) contains 107 so it stays, followed by (111..=115).
                assert_eq!(updates.len(), 2);
                assert_eq!(updates[0].first_update_id, 105);
                assert_eq!(updates[1].final_update_id, 115);
            }
            other => panic!("unexpected action: {other:?}"),
        }
        assert!(eng.is_synced());
        assert_eq!(
            eng.state(),
            SyncState::Synced {
                local_update_id: 115,
                last_event_ts: match eng.state() {
                    SyncState::Synced { last_event_ts, .. } => last_event_ts,
                    _ => unreachable!(),
                }
            }
        );
    }

    #[test]
    fn detects_sequence_gap_and_resets_to_buffering() {
        let mut eng = SymbolSyncEngine::new("BTCUSDT");
        eng.on_depth_event(mk_depth(200, 205));
        eng.mark_snapshot_requested();
        let _ = eng.on_snapshot(mk_snap(202));
        assert!(eng.is_synced());

        // Continuous event succeeds
        assert!(matches!(
            eng.on_depth_event(mk_depth(206, 210)).as_slice(),
            [SyncAction::ApplyUpdate(_)]
        ));

        // Gap: expected U <= 211, got U=215
        let actions = eng.on_depth_event(mk_depth(215, 220));
        assert_eq!(actions.len(), 2);
        assert!(matches!(
            &actions[0],
            SyncAction::GapDetected {
                expected_next_id: Some(211),
                received_first_id: Some(215),
                reason: "sequence_gap",
                ..
            }
        ));
        assert_eq!(actions[1], SyncAction::NeedSnapshot);
        assert!(!eng.is_synced());
    }
}
