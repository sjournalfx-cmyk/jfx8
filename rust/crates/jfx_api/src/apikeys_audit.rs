//! Per-key audit-row helper (split from `apikeys` to respect the 400-LOC cap).

use serde_json::json;

/// Parameters of one audit row.
#[derive(Debug, Clone)]
pub struct AuditCall {
    /// Key id.
    pub key_id: Option<String>,
    /// User id.
    pub user_id: Option<String>,
    /// HTTP method.
    pub method: String,
    /// Request path.
    pub path: String,
    /// Response status.
    pub status: u16,
    /// Request duration.
    pub duration_ms: i64,
    /// User-Agent header.
    pub user_agent: String,
}

/// Fire-and-forget per-key audit row. No-op without identity/config.
pub async fn audit_api_key_call<U: crate::upstream::Upstream + ?Sized>(
    upstream: &U,
    configured: bool,
    call: &AuditCall,
) {
    let (key_id, user_id, method, path, status, duration_ms, user_agent) = (
        call.key_id.as_deref(),
        call.user_id.as_deref(),
        call.method.as_str(),
        call.path.as_str(),
        call.status,
        call.duration_ms,
        call.user_agent.as_str(),
    );
    let (Some(key_id), Some(user_id)) = (key_id, user_id) else {
        return;
    };
    if key_id.is_empty() || user_id.is_empty() || !configured {
        return;
    }
    let row = json!({
        "key_id": key_id,
        "user_id": user_id,
        "method": method,
        "path": path,
        "status": status,
        "duration_ms": duration_ms,
        "user_agent": if user_agent.is_empty() { "AI Agent" } else { user_agent },
    });
    upstream.audit_api_key_call(&row).await;
}
