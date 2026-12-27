//! In-process fan-out of group events to SSE subscribers.
//!
//! One broadcast channel for the whole server; subscribers filter by group. A slow
//! subscriber lags instead of blocking publishers: it loses old events and the SSE
//! handler logs the gap (the client can resync with `GET /messages?after_seq=`).

use agentroom_shared::GroupEvent;
use mongodb::bson::oid::ObjectId;
use tokio::sync::broadcast;

/// Events buffered per subscriber before it counts as lagging.
const CHANNEL_CAPACITY: usize = 1024;

#[derive(Debug, Clone)]
pub struct BusEvent {
    pub group_id: ObjectId,
    pub event: GroupEvent,
}

#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<BusEvent>,
}

impl EventBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(CHANNEL_CAPACITY);
        Self { tx }
    }

    /// Never fails: with no subscribers the event is simply dropped.
    pub fn publish(&self, group_id: ObjectId, event: GroupEvent) {
        let _ = self.tx.send(BusEvent { group_id, event });
    }

    pub fn subscribe(&self) -> broadcast::Receiver<BusEvent> {
        self.tx.subscribe()
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}
