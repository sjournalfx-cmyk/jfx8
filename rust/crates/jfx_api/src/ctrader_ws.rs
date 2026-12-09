//! Production cTrader WebSocket session (tokio-tungstenite).
//!
//! Speaks the same JSON framing as the TS `ws` clients: connect to
//! `wss://{demo,live}.ctraderapi.com:5036`, app-auth (2100), optional
//! account-auth (2102), then correlated request/response by `clientMsgId`.
//! Unsolicited frames (spot events) are fanned out on a broadcast channel.
//!
//! Deviation (documented): each `send` is bounded to 30s — the TS session
//! has no per-request timeout, so one hung broker reply hangs the whole
//! invocation; a bounded send fails cleanly instead.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::{broadcast, oneshot};
use tokio_tungstenite::tungstenite::Message;

use crate::ctrader::pt;
use crate::ctrader_broker::{BrokerSession, SessionOpen, SharedSession};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(25);
const SEND_TIMEOUT: Duration = Duration::from_secs(30);

type Pending = Arc<Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>>;
type Writer = Arc<
    tokio::sync::Mutex<
        futures_util::stream::SplitSink<
            tokio_tungstenite::WebSocketStream<
                tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
            >,
            Message,
        >,
    >,
>;

struct WsSessionInner {
    writer: Writer,
    pending: Pending,
    events: broadcast::Sender<(i64, Value)>,
    counter: AtomicU64,
    closed: AtomicBool,
    reader_task: Mutex<Option<tokio::task::AbortHandle>>,
}

/// WebSocket-backed [`BrokerSession`].
pub struct WsBrokerSession {
    inner: Arc<WsSessionInner>,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Open a session: connect + app-auth (+ account-auth), 25s bound overall.
pub async fn open_ws_session(req: &SessionOpen) -> Result<SharedSession, String> {
    let host = if req.is_demo {
        "demo.ctraderapi.com"
    } else {
        "live.ctraderapi.com"
    };
    let url = format!("wss://{host}:5036");
    let fut = async {
        let (stream, _) = tokio_tungstenite::connect_async(&url)
            .await
            .map_err(|e| e.to_string())?;
        let (writer_half, mut reader_half) = stream.split();
        let writer: Writer = Arc::new(tokio::sync::Mutex::new(writer_half));
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let (events_tx, _) = broadcast::channel::<(i64, Value)>(64);

        let pending_reader = Arc::clone(&pending);
        let events_reader = events_tx.clone();
        let reader_task = tokio::spawn(async move {
            while let Some(message) = reader_half.next().await {
                let Ok(Message::Text(text)) = message else {
                    continue;
                };
                let Ok(parsed) = serde_json::from_str::<Value>(&text) else {
                    continue;
                };
                let payload_type = parsed
                    .get("payloadType")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let payload = parsed.get("payload").cloned().unwrap_or(Value::Null);
                let _ = events_reader.send((payload_type, payload.clone()));
                let client_msg_id = parsed
                    .get("clientMsgId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                if client_msg_id.is_empty() {
                    continue;
                }
                let waiter = pending_reader
                    .lock()
                    .ok()
                    .and_then(|mut map| map.remove(&client_msg_id));
                if let Some(waiter) = waiter {
                    let result = if payload_type == pt::ERROR_RES {
                        let desc = payload
                            .get("description")
                            .and_then(Value::as_str)
                            .or_else(|| payload.get("errorCode").and_then(Value::as_str))
                            .unwrap_or("cTrader Error")
                            .to_string();
                        Err(desc)
                    } else {
                        Ok(payload)
                    };
                    let _ = waiter.send(result);
                }
            }
        });

        let session: SharedSession = Arc::new(WsBrokerSession {
            inner: Arc::new(WsSessionInner {
                writer,
                pending,
                events: events_tx,
                counter: AtomicU64::new(0),
                closed: AtomicBool::new(false),
                reader_task: Mutex::new(Some(reader_task.abort_handle())),
            }),
        });

        session
            .send(
                pt::APPLICATION_AUTH_REQ,
                json!({ "clientId": req.client_id, "clientSecret": req.client_secret }),
            )
            .await?;
        if let Some(account_id) = req.account_id {
            if account_id > 0 {
                session
                    .send(
                        pt::ACCOUNT_AUTH_REQ,
                        json!({
                            "ctidTraderAccountId": account_id,
                            "accessToken": req.access_token,
                        }),
                    )
                    .await?;
            }
        }
        Ok(session)
    };
    match tokio::time::timeout(CONNECT_TIMEOUT, fut).await {
        Ok(result) => result,
        Err(_) => Err(format!("Connection timeout to {host}")),
    }
}

#[async_trait]
impl BrokerSession for WsBrokerSession {
    async fn send(&self, payload_type: i64, payload: Value) -> Result<Value, String> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err("cTrader session closed".to_string());
        }
        let sequence = self.inner.counter.fetch_add(1, Ordering::SeqCst) + 1;
        let client_msg_id = format!("api_{sequence}_{}", now_ms());
        let (tx, rx) = oneshot::channel();
        self.inner
            .pending
            .lock()
            .map_err(|_| "cTrader session lock poisoned".to_string())?
            .insert(client_msg_id.clone(), tx);
        let frame = json!({
            "clientMsgId": client_msg_id,
            "payloadType": payload_type,
            "payload": payload,
        })
        .to_string();
        {
            let mut writer = self.inner.writer.lock().await;
            writer
                .send(Message::Text(frame))
                .await
                .map_err(|e| e.to_string())?;
        }
        match tokio::time::timeout(SEND_TIMEOUT, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("cTrader session closed while awaiting response".to_string()),
            Err(_) => {
                if let Ok(mut pending) = self.inner.pending.lock() {
                    pending.remove(&client_msg_id);
                }
                Err(format!("Request timed out (payloadType {payload_type})"))
            }
        }
    }

    fn close(&self) {
        self.inner.closed.store(true, Ordering::SeqCst);
        if let Ok(mut slot) = self.inner.reader_task.lock() {
            if let Some(handle) = slot.take() {
                handle.abort();
            }
        }
        let writer = Arc::clone(&self.inner.writer);
        tokio::spawn(async move {
            let mut sink = writer.lock().await;
            let _ = sink.send(Message::Close(None)).await;
        });
    }

    fn heartbeat(&self) {
        if self.inner.closed.load(Ordering::SeqCst) {
            return;
        }
        let frame = json!({
            "clientMsgId": format!("heartbeat_{}", now_ms()),
            "payloadType": pt::HEARTBEAT_EVENT,
            "payload": {},
        })
        .to_string();
        let writer = Arc::clone(&self.inner.writer);
        tokio::spawn(async move {
            let mut sink = writer.lock().await;
            let _ = sink.send(Message::Text(frame)).await;
        });
    }

    fn subscribe_events(&self) -> Option<broadcast::Receiver<(i64, Value)>> {
        Some(self.inner.events.subscribe())
    }
}
