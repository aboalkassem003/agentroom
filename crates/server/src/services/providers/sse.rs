//! Minimal Server-Sent Events reader for provider streams, plus the glue that turns
//! parsed events into `Delta`s. Handles chunk splits anywhere (including mid-line and
//! mid-UTF-8), CRLF, comments, multi-line `data:` and events missing a final blank line.

use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::Arc;

use axum::body::Bytes;
use futures::stream::{BoxStream, Stream, StreamExt};

use super::{Delta, ProviderError, transport_error};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
}

/// Incremental parser. Feed bytes, get back whatever events became complete.
#[derive(Debug, Default)]
pub struct SseParser {
    buf: Vec<u8>,
    event: Option<String>,
    data: Vec<u8>,
    has_data: bool,
}

impl SseParser {
    pub fn push(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(pos) = self.buf.iter().position(|b| *b == b'\n') {
            let mut line: Vec<u8> = self.buf.drain(..=pos).collect();
            line.pop(); // '\n'
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            self.line(&line, &mut out);
        }
        out
    }

    /// Call once the stream ends: flushes a trailing line and the pending event even
    /// when the server did not send the final blank line.
    pub fn finish(&mut self) -> Option<SseEvent> {
        let mut out = Vec::new();
        if !self.buf.is_empty() {
            let mut rest = std::mem::take(&mut self.buf);
            if rest.last() == Some(&b'\r') {
                rest.pop();
            }
            self.line(&rest, &mut out);
        }
        self.dispatch(&mut out);
        out.pop()
    }

    fn line(&mut self, raw: &[u8], out: &mut Vec<SseEvent>) {
        if raw.is_empty() {
            self.dispatch(out);
            return;
        }
        if raw[0] == b':' {
            return; // comment / keep-alive
        }
        let text = String::from_utf8_lossy(raw);
        let (field, value) = match text.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (text.as_ref(), ""),
        };
        match field {
            "event" => self.event = Some(value.to_string()),
            "data" => {
                if self.has_data {
                    self.data.push(b'\n');
                }
                self.data.extend_from_slice(value.as_bytes());
                self.has_data = true;
            }
            // `id` and `retry` are connection-level hints the provider layer ignores.
            _ => {}
        }
    }

    fn dispatch(&mut self, out: &mut Vec<SseEvent>) {
        if self.has_data {
            let data = String::from_utf8_lossy(&std::mem::take(&mut self.data)).into_owned();
            out.push(SseEvent {
                event: self.event.take(),
                data,
            });
        } else {
            self.event = None;
        }
        self.has_data = false;
    }
}

struct EventStreamState {
    chunks: Pin<Box<dyn Stream<Item = Result<Bytes, reqwest::Error>> + Send>>,
    parser: SseParser,
    pending: VecDeque<SseEvent>,
    secret: Arc<str>,
    ended: bool,
}

/// Parsed SSE events from a streaming response.
pub fn events(
    resp: reqwest::Response,
    secret: Arc<str>,
) -> BoxStream<'static, Result<SseEvent, ProviderError>> {
    let state = EventStreamState {
        chunks: Box::pin(resp.bytes_stream()),
        parser: SseParser::default(),
        pending: VecDeque::new(),
        secret,
        ended: false,
    };
    Box::pin(futures::stream::unfold(state, |mut st| async move {
        loop {
            if let Some(ev) = st.pending.pop_front() {
                return Some((Ok(ev), st));
            }
            if st.ended {
                return None;
            }
            match st.chunks.next().await {
                Some(Ok(bytes)) => {
                    let parsed = st.parser.push(&bytes);
                    st.pending.extend(parsed);
                }
                Some(Err(err)) => {
                    st.ended = true;
                    let err = transport_error(&err, &st.secret);
                    return Some((Err(err), st));
                }
                None => {
                    st.ended = true;
                    if let Some(ev) = st.parser.finish() {
                        st.pending.push_back(ev);
                    }
                }
            }
        }
    }))
}

struct DeltaStreamState<F> {
    events: BoxStream<'static, Result<SseEvent, ProviderError>>,
    map: F,
    finished: bool,
}

/// Maps provider events to `Delta`s. Stops the stream as soon as `map` reports `Done`
/// (so a server that keeps the connection open after `[DONE]` cannot hang us), emits
/// exactly one `Done` at a clean end of stream, and forwards errors followed by end.
pub fn delta_stream<F>(
    resp: reqwest::Response,
    secret: Arc<str>,
    map: F,
) -> BoxStream<'static, Result<Delta, ProviderError>>
where
    F: FnMut(&SseEvent) -> Result<Option<Delta>, ProviderError> + Send + 'static,
{
    let state = DeltaStreamState {
        events: events(resp, secret),
        map,
        finished: false,
    };
    Box::pin(futures::stream::unfold(state, |mut st| async move {
        loop {
            if st.finished {
                return None;
            }
            match st.events.next().await {
                None => {
                    st.finished = true;
                    return Some((Ok(Delta::Done), st));
                }
                Some(Err(err)) => {
                    st.finished = true;
                    return Some((Err(err), st));
                }
                Some(Ok(ev)) => match (st.map)(&ev) {
                    Ok(None) => continue,
                    Ok(Some(Delta::Done)) => {
                        st.finished = true;
                        return Some((Ok(Delta::Done), st));
                    }
                    Ok(Some(delta)) => return Some((Ok(delta), st)),
                    Err(err) => {
                        st.finished = true;
                        return Some((Err(err), st));
                    }
                },
            }
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(event: Option<&str>, data: &str) -> SseEvent {
        SseEvent {
            event: event.map(str::to_string),
            data: data.to_string(),
        }
    }

    #[test]
    fn parses_events_split_across_chunks_without_losing_bytes() {
        let mut p = SseParser::default();
        // "héllo" is 6 bytes in UTF-8; split right inside the é.
        let raw = "data: {\"a\":\"héllo\"}\n\n";
        let bytes = raw.as_bytes();
        let cut = raw.find('é').unwrap() + 1;
        assert!(p.push(&bytes[..cut]).is_empty());
        let out = p.push(&bytes[cut..]);
        assert_eq!(out, vec![ev(None, "{\"a\":\"héllo\"}")]);
    }

    #[test]
    fn handles_crlf_comments_and_multiline_data() {
        let mut p = SseParser::default();
        let out = p.push(
            b": keep-alive\r\n\r\nevent: message\r\ndata: line one\r\ndata: line two\r\n\r\n",
        );
        assert_eq!(out, vec![ev(Some("message"), "line one\nline two")]);
    }

    #[test]
    fn finish_flushes_an_event_without_trailing_blank_line() {
        let mut p = SseParser::default();
        assert!(p.push(b"data: {\"x\":1}").is_empty());
        assert_eq!(p.finish(), Some(ev(None, "{\"x\":1}")));
        // Nothing left after the flush.
        assert_eq!(p.finish(), None);
        // A trailing empty dispatch with no data emits nothing.
        let mut p = SseParser::default();
        assert!(p.push(b"event: ping\n\n").is_empty());
        assert_eq!(p.finish(), None);
    }
}
