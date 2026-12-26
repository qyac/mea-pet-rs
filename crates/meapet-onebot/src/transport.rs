//! OneBot v11 senders (`SenderRegistry`, `HttpApiSender`, `WsSessionSender`),
//! constant-time authentication, and streaming 8 MiB body limit.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait_like::BoxFuture;
use axum::http::HeaderMap;
use serde_json::{json, Map, Value};
use subtle::ConstantTimeEq;
use tokio::sync::{mpsc, oneshot};

use crate::protocol::ApiResponse;

/// Hard streaming body cap for OneBot HTTP endpoints (8 MiB, `docs/onebot-architecture.md` §10/§11).
pub const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

pub mod async_trait_like {
    use std::future::Future;
    use std::pin::Pin;
    pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
}

/// Constant-time token verification: checks `Authorization: Bearer <token>` first,
/// then optional `?access_token=<token>`. Empty `expected` disables auth.
pub fn verify_onebot_auth(expected: &str, headers: &HeaderMap, query: Option<&str>) -> bool {
    let expected = expected.trim();
    if expected.is_empty() {
        return true;
    }
    let presented = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| {
            s.strip_prefix("Bearer ")
                .or_else(|| s.strip_prefix("bearer "))
                .or_else(|| s.strip_prefix("Token "))
        })
        .map(str::trim)
        .map(String::from)
        .or_else(|| {
            query.and_then(|q| {
                url::form_urlencoded::parse(q.as_bytes())
                    .find(|(k, _)| k == "access_token")
                    .map(|(_, v)| v.into_owned())
            })
        });

    match presented {
        Some(tok) if tok.len() == expected.len() => {
            bool::from(tok.as_bytes().ct_eq(expected.as_bytes()))
        }
        _ => false,
    }
}

/// Abstract upstream OneBot API sender (HTTP API, Forward WS, or Reverse WS).
pub trait UpstreamSender: Send + Sync {
    fn source_id(&self) -> &str;
    fn call<'a>(
        &'a self,
        action: &'a str,
        params: Map<String, Value>,
    ) -> BoxFuture<'a, ApiResponse>;
}

/// Registry routing replies back to the exact upstream source (with ordered fallback).
#[derive(Default)]
pub struct SenderRegistry {
    senders: Mutex<HashMap<String, Arc<dyn UpstreamSender>>>,
}

impl SenderRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&self, sender: Arc<dyn UpstreamSender>) {
        self.senders
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(sender.source_id().to_string(), sender);
    }

    pub fn unregister(&self, source_id: &str) {
        self.senders
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(source_id);
    }

    pub fn count(&self) -> usize {
        self.senders.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn pick(&self, preferred_source: Option<&str>) -> Option<Arc<dyn UpstreamSender>> {
        let guard = self.senders.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(src) = preferred_source.filter(|s| !s.is_empty()) {
            if let Some(exact) = guard.get(src) {
                return Some(Arc::clone(exact));
            }
        }
        if let Some(http) = guard.get("http_api") {
            return Some(Arc::clone(http));
        }
        guard.values().next().cloned()
    }

    pub async fn send(
        &self,
        action: &str,
        params: Map<String, Value>,
        preferred_source: Option<&str>,
    ) -> ApiResponse {
        let Some(sender) = self.pick(preferred_source) else {
            return ApiResponse::failed(102, "no upstream OneBot channel connected", None);
        };
        sender.call(action, params).await
    }
}

/// Outbound HTTP API sender (`POST {base}/{action}`, fallback on 404/405 to `POST {base}/`).
pub struct HttpApiSender {
    source_id: String,
    api_base: String,
    access_token: String,
    client: reqwest::Client,
}

impl HttpApiSender {
    pub fn new(api_base: String, access_token: String, timeout_s: f64) -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs_f64(timeout_s.clamp(1.0, 120.0)))
            .build()
            .map_err(|e| format!("failed to build OneBot HTTP client: {e}"))?;
        Ok(Self {
            source_id: "http_api".to_string(),
            api_base: api_base.trim().trim_end_matches('/').to_string(),
            access_token: access_token.trim().to_string(),
            client,
        })
    }
}

impl UpstreamSender for HttpApiSender {
    fn source_id(&self) -> &str {
        &self.source_id
    }

    fn call<'a>(
        &'a self,
        action: &'a str,
        params: Map<String, Value>,
    ) -> BoxFuture<'a, ApiResponse> {
        Box::pin(async move {
            let url = format!("{}/{}", self.api_base, action.trim_start_matches('/'));
            let mut req = self.client.post(&url).json(&Value::Object(params.clone()));
            if !self.access_token.is_empty() {
                req = req.header("Authorization", format!("Bearer {}", self.access_token));
            }
            let resp = match req.send().await {
                Ok(r) if matches!(r.status().as_u16(), 404 | 405) => {
                    let fallback_url = format!("{}/", self.api_base);
                    let mut fb = self.client.post(&fallback_url).json(&json!({
                        "action": action,
                        "params": params,
                    }));
                    if !self.access_token.is_empty() {
                        fb = fb.header("Authorization", format!("Bearer {}", self.access_token));
                    }
                    match fb.send().await {
                        Ok(r2) => r2,
                        Err(_) => {
                            return ApiResponse::failed(102, "OneBot HTTP API request failed", None)
                        }
                    }
                }
                Ok(r) => r,
                Err(_) => return ApiResponse::failed(102, "OneBot HTTP API request failed", None),
            };

            let status_code = resp.status().as_u16();
            match resp.json::<Value>().await {
                Ok(val) => ApiResponse {
                    status: val
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or(if status_code < 400 { "ok" } else { "failed" })
                        .to_string(),
                    retcode: val
                        .get("retcode")
                        .and_then(Value::as_i64)
                        .unwrap_or(if status_code < 400 { 0 } else { status_code as i64 }),
                    data: val.get("data").cloned().unwrap_or(Value::Null),
                    echo: val.get("echo").and_then(Value::as_str).map(String::from),
                },
                Err(_) => ApiResponse::failed(102, "invalid JSON from OneBot HTTP API", None),
            }
        })
    }
}

/// Echo-correlated WebSocket API sender shared by forward WS and reverse WS sessions.
pub type PendingApiMap = Arc<Mutex<HashMap<String, oneshot::Sender<ApiResponse>>>>;

pub struct WsSessionSender {
    source_id: String,
    out_tx: mpsc::Sender<String>,
    pending: PendingApiMap,
    timeout: Duration,
}

impl WsSessionSender {
    pub fn new(
        source_id: String,
        out_tx: mpsc::Sender<String>,
        timeout: Duration,
    ) -> (Arc<Self>, PendingApiMap) {
        let pending = Arc::new(Mutex::new(HashMap::new()));
        let sender = Arc::new(Self {
            source_id,
            out_tx,
            pending: Arc::clone(&pending),
            timeout,
        });
        (sender, pending)
    }

    /// Resolves a matching pending WS API call (supports SnowLuma's no-echo single-in-flight fallback).
    pub fn resolve_response(
        pending: &Mutex<HashMap<String, oneshot::Sender<ApiResponse>>>,
        val: &Value,
    ) {
        let resp = ApiResponse {
            status: val
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("ok")
                .to_string(),
            retcode: val.get("retcode").and_then(Value::as_i64).unwrap_or(0),
            data: val.get("data").cloned().unwrap_or(Value::Null),
            echo: val.get("echo").and_then(Value::as_str).map(String::from),
        };
        let mut guard = pending.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref echo) = resp.echo {
            if let Some(tx) = guard.remove(echo) {
                let _ = tx.send(resp);
            }
        } else if guard.len() == 1 {
            // SnowLuma single-in-flight fallback when response omits `echo`
            if let Some(only_key) = guard.keys().next().cloned() {
                if let Some(tx) = guard.remove(&only_key) {
                    let _ = tx.send(resp);
                }
            }
        }
    }

    /// Immediately fails all in-flight pending API calls when the WS closes (no hanging futures!).
    pub fn fail_all_pending(pending: &Mutex<HashMap<String, oneshot::Sender<ApiResponse>>>) {
        let mut guard = pending.lock().unwrap_or_else(|e| e.into_inner());
        for (echo, tx) in guard.drain() {
            let _ = tx.send(ApiResponse::failed(
                102,
                "upstream OneBot WebSocket closed",
                Some(echo),
            ));
        }
    }
}

fn next_echo_id() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    format!("ob-echo-{}", SEQ.fetch_add(1, Ordering::Relaxed))
}

impl UpstreamSender for WsSessionSender {
    fn source_id(&self) -> &str {
        &self.source_id
    }

    fn call<'a>(
        &'a self,
        action: &'a str,
        params: Map<String, Value>,
    ) -> BoxFuture<'a, ApiResponse> {
        Box::pin(async move {
            let echo = next_echo_id();
            let frame = json!({
                "action": action,
                "params": params,
                "echo": echo,
            });
            let Ok(raw) = serde_json::to_string(&frame) else {
                return ApiResponse::failed(102, "serialize API frame failed", Some(echo));
            };
            let (tx, rx) = oneshot::channel();
            {
                self.pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(echo.clone(), tx);
            }
            if self.out_tx.send(raw).await.is_err() {
                self.pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&echo);
                return ApiResponse::failed(102, "upstream WS disconnected", Some(echo));
            }
            match tokio::time::timeout(self.timeout, rx).await {
                Ok(Ok(resp)) => resp,
                _ => {
                    self.pending
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&echo);
                    ApiResponse::failed(102, "upstream OneBot API call timed out", Some(echo))
                }
            }
        })
    }
}
