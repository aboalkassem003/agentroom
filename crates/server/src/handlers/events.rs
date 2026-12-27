//! `GET /api/groups/{id}/events`: the group's realtime stream (Server-Sent Events).
//!
//! Every SSE `id:` is the message `seq` of the event. A client that reconnects sends
//! the last id it saw as `Last-Event-ID`, and the stream first replays what it missed
//! from MongoDB, **inclusive** of that seq: a reply cut off mid-stream is re-sent as
//! `message.created` + `message.done` carrying the final stored text, so the client
//! heals by upserting the message with that id/seq. `group.updated` has no seq and
//! is only delivered live (a reconnect should re-fetch the group).
//!
//! Subscribing to the live channel happens before the replay query, so nothing
//! published during the replay is lost; duplicates between replay and live are
//! expected and harmless for an upserting client.

use std::convert::Infallible;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use agentroom_shared::{GroupEvent, MessageStatus};
use axum::{
    extract::{Path, State},
    http::HeaderMap,
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
};
use futures::SinkExt;
use futures::stream::{BoxStream, Stream};
use mongodb::bson::oid::ObjectId;
use tokio::sync::broadcast::error::RecvError;

use crate::{
    error::{AppError, AppResult},
    ids,
    middleware::auth::AuthUser,
    services::{events::BusEvent, groups as group_service, messages as message_service},
    state::AppState,
};

/// Most messages replayed after a reconnect. More than this and the client is told
/// to resync with `GET /messages?after_seq=`.
const REPLAY_LIMIT: i64 = 200;
/// Comment frame interval; also keeps proxies from closing an idle stream.
const KEEP_ALIVE: Duration = Duration::from_secs(15);
/// Live events buffered per connection between the forwarding task and the socket.
const LIVE_BUFFER: usize = 256;

type EventStream = BoxStream<'static, Result<Event, Infallible>>;

pub async fn stream(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> AppResult<Response> {
    let group_id = ids::parse(&id, "id")?;
    // Missing group → 404, someone else's → 403, before any stream is opened.
    group_service::load_owned(&state.db, user.id, group_id).await?;

    let cursor = match headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        None => None,
        Some(raw) => Some(raw.parse::<i64>().ok().filter(|n| *n >= 0).ok_or_else(|| {
            AppError::validation("Last-Event-ID must be a non-negative integer (a message seq)")
        })?),
    };

    // Subscribe first, query second: an event published while we replay stays queued.
    let mut rx = state.events.subscribe();
    let (mut live_tx, live_rx) = futures::channel::mpsc::channel::<BusEvent>(LIVE_BUFFER);
    // One forwarding task per open stream turns the broadcast receiver into a stream
    // that can be polled (`broadcast::Receiver` has no `poll_recv`).
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(event) => {
                    if live_tx.send(event).await.is_err() {
                        break; // client went away
                    }
                }
                // This subscriber fell behind and lost events: end the stream so the
                // client reconnects with its Last-Event-ID and replays them.
                Err(RecvError::Lagged(skipped)) => {
                    tracing::warn!(
                        skipped,
                        "SSE subscriber lagged; closing stream so it replays"
                    );
                    break;
                }
                // The server-wide sender lives in AppState, so this only happens at
                // shutdown. A closed stream makes the client reconnect.
                Err(RecvError::Closed) => break,
            }
        }
    });
    let replay = match cursor {
        None => Vec::new(),
        Some(from_seq) => {
            let missed =
                message_service::list_from_seq(&state.db, group_id, from_seq, REPLAY_LIMIT).await?;
            let mut frames = Vec::new();
            let truncated = missed.len() as i64 == REPLAY_LIMIT;
            for message in missed {
                frames.push(Ok(event_frame(&GroupEvent::MessageCreated {
                    message: message.clone(),
                })));
                // A stored message that is no longer streaming will never send a live
                // `message.done` again, so replay it: that is what heals a cut-off reply.
                if message.status != MessageStatus::Streaming {
                    frames.push(Ok(event_frame(&GroupEvent::MessageDone { message })));
                }
            }
            if truncated {
                frames.push(Ok(Event::default().event("resync").data(format!(
                    "more than {REPLAY_LIMIT} messages since seq {from_seq}; fetch /messages?after_seq={from_seq}"
                ))));
            }
            frames
        }
    };

    let subscription = Subscription {
        group_id,
        live: live_rx,
        replay: if replay.is_empty() {
            None
        } else {
            Some(Box::pin(futures::stream::iter(replay)))
        },
    };
    let sse =
        Sse::new(subscription).keep_alive(KeepAlive::new().interval(KEEP_ALIVE).text("keep-alive"));
    Ok(sse.into_response())
}

fn event_frame(event: &GroupEvent) -> Event {
    let mut frame = Event::default().event(event.kind());
    if let Some(seq) = event.seq() {
        frame = frame.id(seq.to_string());
    }
    frame
        .json_data(event)
        .unwrap_or_else(|_| Event::default().comment("event could not be serialised"))
}

/// Replays buffered frames, then forwards this group's live events.
struct Subscription {
    group_id: ObjectId,
    live: futures::channel::mpsc::Receiver<BusEvent>,
    replay: Option<EventStream>,
}

impl Stream for Subscription {
    type Item = Result<Event, Infallible>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if let Some(replay) = this.replay.as_mut() {
            match replay.as_mut().poll_next(cx) {
                Poll::Ready(Some(frame)) => return Poll::Ready(Some(frame)),
                Poll::Ready(None) => this.replay = None,
                Poll::Pending => return Poll::Pending,
            }
        }
        loop {
            match Pin::new(&mut this.live).poll_next(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Some(bus_event)) => {
                    if bus_event.group_id != this.group_id {
                        continue;
                    }
                    return Poll::Ready(Some(Ok(event_frame(&bus_event.event))));
                }
                // Forwarding task ended (shutdown, lagged, or the client left).
                Poll::Ready(None) => return Poll::Ready(None),
            }
        }
    }
}
