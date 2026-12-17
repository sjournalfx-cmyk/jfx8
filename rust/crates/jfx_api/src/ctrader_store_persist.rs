//! Rotated-token persistence (upsert-then-PATCH) for the grant chain.

use crate::reqwest_upstream::{truncate, urlencoding_simple, ReqwestUpstream};
use crate::upstream::PersistTokenArgs;

pub(crate) async fn persist_rotated_token(
    upstream: &ReqwestUpstream,
    args: &PersistTokenArgs,
) -> Result<(), String> {
    if upstream.supabase_url.is_empty()
        || upstream.service_key.is_empty()
        || args.user_id.is_empty()
        || args.new_refresh_token.is_empty()
    {
        return Err(
            "Cannot persist cTrader token: database configuration or token is missing.".to_string(),
        );
    }
    let mut record = serde_json::json!({
        "user_id": args.user_id,
        "refresh_token": args.new_refresh_token,
        "updated_at": chrono::Utc::now().to_rfc3339(),
    });
    if let Some(access) = &args.new_access_token {
        record["access_token"] = serde_json::json!(access);
    }
    if let Some(expires) = &args.access_token_expires_at {
        record["access_token_expires_at"] = serde_json::json!(expires);
    }
    let timeout = std::time::Duration::from_secs(25);
    let (upsert_status, upsert_text) = upstream
        .rest_post(
            "/rest/v1/user_ctrader_tokens",
            &record,
            Some("resolution=merge-duplicates"),
            timeout,
        )
        .await
        .unwrap_or((0, "network error".to_string()));
    if (200..300).contains(&upsert_status) {
        // Non-authoritative legacy mirror (fire-and-forget in TS).
        let mirror = serde_json::json!({
            "key": format!("ctrader_refresh_{}", args.user_id),
            "value": args.new_refresh_token,
        });
        let _ = upstream
            .rest_post(
                "/rest/v1/service_config",
                &mirror,
                Some("resolution=merge-duplicates"),
                std::time::Duration::from_secs(5),
            )
            .await;
        return Ok(());
    }
    // PATCH fallback for existing rows on strict configs; surface both.
    let mut patch = serde_json::json!({ "refresh_token": args.new_refresh_token });
    if let Some(access) = &args.new_access_token {
        patch["access_token"] = serde_json::json!(access);
    }
    if let Some(expires) = &args.access_token_expires_at {
        patch["access_token_expires_at"] = serde_json::json!(expires);
    }
    let path = format!(
        "/rest/v1/user_ctrader_tokens?user_id=eq.{}",
        urlencoding_simple(&args.user_id)
    );
    let mut req = upstream
        .client
        .patch(format!("{}{path}", upstream.supabase_url))
        .headers(upstream.service_headers())
        .timeout(timeout)
        .json(&patch);
    let _ = &mut req;
    match req.send().await {
        Ok(patch_resp) if patch_resp.status().is_success() => Ok(()),
        Ok(patch_resp) => {
            let patch_status = patch_resp.status().as_u16();
            let patch_text = patch_resp.text().await.unwrap_or_default();
            Err(format!(
                "Failed to persist rotated cTrader token (upsert HTTP {upsert_status}: {}; patch HTTP {patch_status}: {}).",
                truncate(&upsert_text, 300),
                truncate(&patch_text, 300)
            ))
        }
        Err(e) => Err(format!(
            "Failed to persist rotated cTrader token (upsert HTTP {upsert_status}: {}; patch transport error: {}).",
            truncate(&upsert_text, 300),
            truncate(&e.to_string(), 200)
        )),
    }
}
