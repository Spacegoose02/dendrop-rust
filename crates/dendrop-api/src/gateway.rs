//! The live gateway (`/api/gateway`): a WebSocket the server pushes [`ServerEvent`]s down.
//! [`connect`] keeps it up, reconnecting with backoff, and reports what happens as a stream of
//! [`GatewayEvent`]s. It needs a Tokio runtime.

use std::time::Duration;

use futures::{SinkExt, Stream, StreamExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::http::header::COOKIE;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use url::Url;

use crate::client::SESSION_COOKIE;
use crate::types::{ClientEvent, ServerEvent};

/// How often to ping, so proxies don't drop an idle connection.
const PING_EVERY: Duration = Duration::from_secs(25);
/// The close code the server uses when the session isn't valid.
const SIGNED_OUT_CODE: u16 = 4401;

/// A handle for sending [`ClientEvent`]s (typing, active) while connected.
#[derive(Debug, Clone)]
pub struct Sender(mpsc::UnboundedSender<ClientEvent>);

impl Sender {
    /// Sends an event; quietly does nothing if the connection has closed.
    pub fn send(&self, event: ClientEvent) {
        let _ = self.0.send(event);
    }
}

#[derive(Debug, Clone)]
pub enum GatewayEvent {
    /// Connected (or reconnected): anything could have been missed, so refresh what's shown.
    Connected(Sender),
    Event(Box<ServerEvent>),
    /// Lost the connection; it retries by itself after `retry_in`.
    Disconnected {
        reason: String,
        retry_in: Duration,
    },
    /// The server refused the session. The stream ends: sign in again.
    SignedOut,
}

/// The gateway's address for a server base like `https://chat.example.com/`.
pub fn gateway_url(base: &Url) -> Url {
    let mut url = base
        .join("api/gateway")
        .expect("api/gateway is a valid relative path");
    let scheme = if base.scheme() == "http" { "ws" } else { "wss" };
    url.set_scheme(scheme)
        .expect("ws and wss are valid schemes");
    url
}

/// Connects to the gateway with `session` and keeps the connection up until the stream is
/// dropped or the server says the session is gone.
///
/// Nothing starts until the stream is first polled, so it can be built outside the runtime.
pub fn connect(base: Url, session: String) -> impl Stream<Item = GatewayEvent> + Send + 'static {
    futures::stream::once(async move {
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(run(gateway_url(&base), session, tx));
        tokio_stream(rx)
    })
    .flatten()
}

fn tokio_stream(mut rx: mpsc::UnboundedReceiver<GatewayEvent>) -> impl Stream<Item = GatewayEvent> {
    futures::stream::poll_fn(move |cx| rx.poll_recv(cx))
}

enum Ended {
    SignedOut,
    Dropped(String),
    /// Nobody is listening any more.
    Stop,
}

async fn run(url: Url, session: String, out: mpsc::UnboundedSender<GatewayEvent>) {
    let mut failures: u32 = 0;
    loop {
        let ended = match once(&url, &session, &out).await {
            Ok((ended, was_connected)) => {
                if was_connected {
                    failures = 0;
                }
                ended
            }
            Err(e) => Ended::Dropped(e),
        };
        let reason = match ended {
            Ended::Stop => return,
            Ended::SignedOut => {
                let _ = out.send(GatewayEvent::SignedOut);
                return;
            }
            Ended::Dropped(reason) => reason,
        };
        failures = failures.saturating_add(1);
        let retry_in = backoff(failures);
        if out
            .send(GatewayEvent::Disconnected { reason, retry_in })
            .is_err()
        {
            return;
        }
        tokio::time::sleep(retry_in).await;
        if out.is_closed() {
            return;
        }
    }
}

/// 1s, 2s, 4s ... up to 30s.
fn backoff(failures: u32) -> Duration {
    Duration::from_secs(1u64 << failures.saturating_sub(1).min(5)).min(Duration::from_secs(30))
}

/// One connection, until it ends. Returns how it ended and whether it got as far as `ready`.
async fn once(
    url: &Url,
    session: &str,
    out: &mpsc::UnboundedSender<GatewayEvent>,
) -> Result<(Ended, bool), String> {
    let mut req = url
        .as_str()
        .into_client_request()
        .map_err(|e| e.to_string())?;
    let cookie =
        HeaderValue::from_str(&format!("{SESSION_COOKIE}={session}")).map_err(|e| e.to_string())?;
    req.headers_mut().insert(COOKIE, cookie);
    let (ws, _) = tokio_tungstenite::connect_async(req)
        .await
        .map_err(|e| e.to_string())?;
    let (mut sink, mut stream) = ws.split();

    let (client_tx, mut client_rx) = mpsc::unbounded_channel::<ClientEvent>();
    let mut ping = tokio::time::interval(PING_EVERY);
    ping.tick().await;
    let mut connected = false;

    loop {
        tokio::select! {
            frame = stream.next() => {
                let Some(frame) = frame else { return Ok((Ended::Dropped("connection closed".into()), connected)) };
                match frame.map_err(|e| e.to_string())? {
                    WsMessage::Text(text) => {
                        let event = match serde_json::from_str::<ServerEvent>(&text) {
                            Ok(event) => event,
                            // A known kind with a shape this client doesn't expect: skip it rather than drop the connection.
                            Err(_) => continue,
                        };
                        if !connected && matches!(event, ServerEvent::Ready { .. }) {
                            connected = true;
                            if out.send(GatewayEvent::Connected(Sender(client_tx.clone()))).is_err() {
                                return Ok((Ended::Stop, connected));
                            }
                        }
                        if out.send(GatewayEvent::Event(Box::new(event))).is_err() {
                            return Ok((Ended::Stop, connected));
                        }
                    }
                    WsMessage::Close(frame) => {
                        if frame.as_ref().is_some_and(|f| f.code == CloseCode::from(SIGNED_OUT_CODE)) {
                            return Ok((Ended::SignedOut, connected));
                        }
                        let reason = frame.map(|f| f.reason.to_string()).filter(|r| !r.is_empty()).unwrap_or_else(|| "server closed the connection".into());
                        return Ok((Ended::Dropped(reason), connected));
                    }
                    _ => {}
                }
            }
            Some(event) = client_rx.recv() => {
                send(&mut sink, &event).await?;
            }
            _ = ping.tick() => {
                if out.is_closed() {
                    return Ok((Ended::Stop, connected));
                }
                send(&mut sink, &ClientEvent::Ping).await?;
            }
        }
    }
}

async fn send<S>(sink: &mut S, event: &ClientEvent) -> Result<(), String>
where
    S: futures::Sink<WsMessage> + Unpin,
    S::Error: std::fmt::Display,
{
    let text = serde_json::to_string(event).map_err(|e| e.to_string())?;
    sink.send(WsMessage::text(text))
        .await
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_gateway_address() {
        let https = Url::parse("https://chat.example.com/").unwrap();
        assert_eq!(
            gateway_url(&https).as_str(),
            "wss://chat.example.com/api/gateway"
        );
        let http = Url::parse("http://10.0.0.5:8080/dendrop/").unwrap();
        assert_eq!(
            gateway_url(&http).as_str(),
            "ws://10.0.0.5:8080/dendrop/api/gateway"
        );
    }

    #[test]
    fn backs_off_up_to_thirty_seconds() {
        assert_eq!(backoff(1), Duration::from_secs(1));
        assert_eq!(backoff(2), Duration::from_secs(2));
        assert_eq!(backoff(5), Duration::from_secs(16));
        assert_eq!(backoff(6), Duration::from_secs(30));
        assert_eq!(backoff(100), Duration::from_secs(30));
    }
}
