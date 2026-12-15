//! Supabase REST store for the cTrader grant chain (Phase 2b bodies
//! behind `Upstream` delegations in `reqwest_upstream`).

use serde_json::Value;

use crate::reqwest_upstream::{urlencoding_simple, ReqwestUpstream};
use crate::upstream::{HarvestJob, IdempotencyStoreArgs, UpstreamResponse};

pub(crate) async fn ctrader_token_row(
    upstream: &ReqwestUpstream,
    user_id: &str,
) -> Result<Option<Value>, String> {
    let path = format!(
        "/rest/v1/user_ctrader_tokens?user_id=eq.{}&select=refresh_token,default_account_id,is_demo,access_token,access_token_expires_at",
        urlencoding_simple(user_id)
    );
    let resp = upstream.rest_get(&path).await?;
    if !resp.is_ok() {
        return Err("ctrader_token_store_unavailable".to_string());
    }
    let rows: Value = serde_json::from_slice(&resp.body).unwrap_or(Value::Null);
    Ok(rows.as_array().and_then(|a| a.first()).cloned())
}

pub(crate) async fn legacy_refresh_token(
    upstream: &ReqwestUpstream,
    user_id: &str,
) -> Result<String, String> {
    let path = format!(
        "/rest/v1/service_config?key=eq.ctrader_refresh_{}&select=value",
        urlencoding_simple(user_id)
    );
    let Ok(resp) = upstream.rest_get(&path).await else {
        return Ok(String::new());
    };
    if !resp.is_ok() {
        return Ok(String::new());
    }
    let rows: Value = serde_json::from_slice(&resp.body).unwrap_or(Value::Null);
    Ok(rows
        .as_array()
        .and_then(|a| a.first())
        .and_then(|r| r.get("value"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string())
}

pub(crate) async fn set_refresh_lease(
    upstream: &ReqwestUpstream,
    user_id: &str,
    acquire: bool,
) -> Result<bool, String> {
    let rpc = if acquire {
        "try_acquire_ctrader_token_refresh_lock"
    } else {
        "release_ctrader_token_refresh_lock"
    };
    let body = if acquire {
        serde_json::json!({ "p_user_id": user_id, "p_lease_seconds": 30 })
    } else {
        serde_json::json!({ "p_user_id": user_id })
    };
    let (status, text) = upstream
        .rest_post(
            &format!("/rest/v1/rpc/{rpc}"),
            &body,
            None,
            std::time::Duration::from_secs(25),
        )
        .await?;
    if !(200..300).contains(&status) {
        return Err("ctrader_refresh_lock_unavailable".to_string());
    }
    if !acquire {
        return Ok(true);
    }
    Ok(serde_json::from_str::<Value>(&text).unwrap_or(Value::Null) == Value::Bool(true))
}

pub(crate) async fn portfolio_rows(
    upstream: &ReqwestUpstream,
    user_id: &str,
) -> Result<Option<Vec<Value>>, String> {
    let encoded = urlencoding_simple(user_id);
    for select in [
        "id,name,is_default,is_archived,created_at,accounts",
        "id,accounts",
    ] {
        let path = format!("/rest/v1/portfolios?user_id=eq.{encoded}&select={select}");
        if let Ok(resp) = upstream.rest_get(&path).await {
            if resp.is_ok() {
                let rows: Value = serde_json::from_slice(&resp.body).unwrap_or(Value::Null);
                if let Some(list) = rows.as_array() {
                    return Ok(Some(list.clone()));
                }
            }
        }
    }
    Ok(None)
}

pub(crate) async fn portfolio_locks_strict(
    upstream: &ReqwestUpstream,
    user_id: &str,
    portfolio_id: &str,
) -> Result<Option<Value>, String> {
    let path = format!(
        "/rest/v1/portfolio_locks?user_id=eq.{}&portfolio_id=eq.{}&select=locks&limit=1",
        urlencoding_simple(user_id),
        urlencoding_simple(portfolio_id)
    );
    let resp = upstream.rest_get(&path).await?;
    if !resp.is_ok() {
        return Err(format!("rest {}", resp.status));
    }
    let rows: Value = serde_json::from_slice(&resp.body).unwrap_or(Value::Null);
    let locks = rows
        .as_array()
        .and_then(|a| a.first())
        .and_then(|r| r.get("locks"))
        .cloned();
    Ok(locks.filter(|v| v.is_object()))
}

pub(crate) async fn user_timezone(
    upstream: &ReqwestUpstream,
    user_id: &str,
) -> Result<String, String> {
    let path = format!(
        "/rest/v1/profiles?id=eq.{}&select=timezone&limit=1",
        urlencoding_simple(user_id)
    );
    let fallback = "Africa/Johannesburg".to_string();
    let Ok(resp) = upstream.rest_get(&path).await else {
        return Ok(fallback);
    };
    if !resp.is_ok() {
        return Ok(fallback);
    }
    let rows: Value = serde_json::from_slice(&resp.body).unwrap_or(Value::Null);
    Ok(rows
        .as_array()
        .and_then(|a| a.first())
        .and_then(|r| r.get("timezone"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map_or_else(|| fallback.clone(), ToString::to_string))
}

pub(crate) async fn lookup_idempotency(upstream: &ReqwestUpstream, key: &str) -> Option<Value> {
    let path = format!(
        "/rest/v1/api_order_idempotency?idempotency_key=eq.{}",
        urlencoding_simple(key)
    );
    let resp = upstream.rest_get(&path).await.ok()?;
    if !resp.is_ok() {
        return None;
    }
    let rows: Value = serde_json::from_slice(&resp.body).unwrap_or(Value::Null);
    rows.as_array().and_then(|a| a.first()).cloned()
}

pub(crate) async fn store_idempotency(upstream: &ReqwestUpstream, args: &IdempotencyStoreArgs) {
    let body = serde_json::json!({
        "idempotency_key": args.key,
        "user_id": args.user_id,
        "account_id": args.account_id,
        "params_hash": args.params_hash,
        "status": "completed",
        "result": args.result,
    });
    let _ = upstream
        .rest_post(
            "/rest/v1/api_order_idempotency",
            &body,
            Some("resolution=merge-duplicates"),
            std::time::Duration::from_secs(10),
        )
        .await;
}

pub(crate) async fn record_lock_block(
    upstream: &ReqwestUpstream,
    user_id: &str,
    portfolio_id: &str,
    rule: &str,
) {
    let body = serde_json::json!({
        "user_id": user_id, "portfolio_id": portfolio_id, "rule": rule,
    });
    let _ = upstream
        .rest_post(
            "/rest/v1/lock_blocks",
            &body,
            None,
            std::time::Duration::from_millis(2500),
        )
        .await;
}

pub(crate) async fn service_config_get(
    upstream: &ReqwestUpstream,
    key: &str,
) -> Result<Option<String>, String> {
    let path = format!(
        "/rest/v1/service_config?key=eq.{}&select=value",
        urlencoding_simple(key)
    );
    let resp = upstream.rest_get(&path).await?;
    if !resp.is_ok() {
        return Err(format!("rest {}", resp.status));
    }
    let rows: Value = serde_json::from_slice(&resp.body).unwrap_or(Value::Null);
    Ok(rows
        .as_array()
        .and_then(|a| a.first())
        .and_then(|r| r.get("value"))
        .and_then(Value::as_str)
        .map(ToString::to_string))
}

pub(crate) async fn service_config_set(
    upstream: &ReqwestUpstream,
    key: &str,
    value: &str,
) -> Result<(), String> {
    let body = serde_json::json!({ "key": key, "value": value });
    let (status, text) = upstream
        .rest_post(
            "/rest/v1/service_config",
            &body,
            Some("resolution=merge-duplicates"),
            std::time::Duration::from_secs(10),
        )
        .await?;
    if (200..300).contains(&status) {
        Ok(())
    } else {
        Err(format!("rest {status}: {text}"))
    }
}

pub(crate) async fn record_agent_mark(upstream: &ReqwestUpstream, row: &Value) {
    let _ = upstream
        .rest_post(
            "/rest/v1/agent_trade_marks",
            row,
            None,
            std::time::Duration::from_secs(5),
        )
        .await;
}

fn id_query_value(id: &Value) -> String {
    if let Some(v) = id.as_i64() {
        v.to_string()
    } else if let Some(v) = id.as_u64() {
        v.to_string()
    } else {
        urlencoding_simple(id.as_str().unwrap_or_default())
    }
}

fn parse_harvest_job(row: &Value) -> Option<HarvestJob> {
    let symbol = row.get("symbol").and_then(Value::as_str)?.to_string();
    let timeframe = row.get("timeframe").and_then(Value::as_str)?.to_string();
    if symbol.is_empty() || timeframe.is_empty() {
        return None;
    }
    let num = |key: &str, fallback: i64| {
        row.get(key)
            .and_then(|v| {
                v.as_i64()
                    .or_else(|| v.as_f64().map(|f| f as i64))
                    .or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
            })
            .unwrap_or(fallback)
    };
    Some(HarvestJob {
        id: row.get("id").cloned().unwrap_or(Value::Null),
        symbol,
        symbol_id: num("symbol_id", 0),
        digits: num("digits", 5),
        timeframe,
        attempts: num("attempts", 0),
    })
}

pub(crate) async fn harvest_recent_claims(
    upstream: &ReqwestUpstream,
    minutes: i64,
) -> Result<bool, String> {
    let cutoff = chrono::Utc::now() - chrono::Duration::minutes(minutes.max(1));
    let path = format!(
        "/rest/v1/harvest_queue?status=eq.processing&claimed_at=gt.{}&select=id&limit=1",
        urlencoding_simple(&cutoff.to_rfc3339())
    );
    let resp = upstream.rest_get(&path).await?;
    if !resp.is_ok() {
        return Err(format!("harvest queue query failed: rest {}", resp.status));
    }
    let rows: Value = serde_json::from_slice(&resp.body).unwrap_or(Value::Null);
    Ok(rows.as_array().is_some_and(|a| !a.is_empty()))
}

pub(crate) async fn harvest_seed_queue(
    upstream: &ReqwestUpstream,
    rows: &[Value],
) -> Result<(), String> {
    if rows.is_empty() {
        return Ok(());
    }
    let (status, text) = upstream
        .rest_post(
            "/rest/v1/harvest_queue",
            &Value::Array(rows.to_vec()),
            Some("resolution=ignore-duplicates,return=minimal"),
            std::time::Duration::from_secs(20),
        )
        .await?;
    if (200..300).contains(&status) {
        Ok(())
    } else {
        Err(format!("harvest queue seed failed: rest {status}: {text}"))
    }
}

pub(crate) async fn harvest_claim_jobs(
    upstream: &ReqwestUpstream,
    limit: i64,
) -> Result<Vec<HarvestJob>, String> {
    let (status, text) = upstream
        .rest_post(
            "/rest/v1/rpc/claim_harvest_jobs",
            &serde_json::json!({ "p_limit": limit }),
            None,
            std::time::Duration::from_secs(25),
        )
        .await?;
    if !(200..300).contains(&status) {
        return Err(format!("harvest claim failed: rest {status}: {text}"));
    }
    let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let rows: Vec<Value> = match value {
        Value::Array(items) => items,
        Value::Object(_) => vec![value],
        _ => Vec::new(),
    };
    Ok(rows.iter().filter_map(parse_harvest_job).collect())
}

pub(crate) async fn harvest_mark_job(
    upstream: &ReqwestUpstream,
    id: &Value,
    status: &str,
) -> Result<(), String> {
    let path = format!(
        "/rest/v1/harvest_queue?id=eq.{}",
        id_query_value(id)
    );
    let body = serde_json::json!({
        "status": status,
        "updated_at": chrono::Utc::now().to_rfc3339(),
        "claimed_at": Value::Null,
    });
    let (code, text) = upstream
        .rest_patch(
            &path,
            &body,
            Some("return=minimal"),
            std::time::Duration::from_secs(15),
        )
        .await?;
    if (200..300).contains(&code) {
        Ok(())
    } else {
        Err(format!("harvest job update failed: rest {code}: {text}"))
    }
}

pub(crate) async fn harvest_remaining(upstream: &ReqwestUpstream) -> Result<i64, String> {
    let path = "/rest/v1/harvest_queue?status=eq.pending&select=id&limit=10000";
    let resp = upstream.rest_get(path).await?;
    if !resp.is_ok() {
        return Err(format!("harvest remaining query failed: rest {}", resp.status));
    }
    let rows: Value = serde_json::from_slice(&resp.body).unwrap_or(Value::Null);
    Ok(rows.as_array().map_or(0, |a| a.len() as i64))
}

pub(crate) async fn harvest_upsert_candle_series(
    upstream: &ReqwestUpstream,
    row: &Value,
) -> Result<(), String> {
    let (status, text) = upstream
        .rest_post(
            "/rest/v1/candle_series",
            row,
            Some("resolution=merge-duplicates,return=minimal"),
            std::time::Duration::from_secs(20),
        )
        .await?;
    if (200..300).contains(&status) {
        Ok(())
    } else {
        Err(format!("candle series upsert failed: rest {status}: {text}"))
    }
}

impl ReqwestUpstream {
    pub(crate) fn service_headers(&self) -> reqwest::header::HeaderMap {
        let mut headers = reqwest::header::HeaderMap::new();
        if let Ok(v) = self.service_key.parse() {
            headers.insert("apikey", v);
        }
        if let Ok(v) = format!("Bearer {}", self.service_key).parse() {
            headers.insert(reqwest::header::AUTHORIZATION, v);
        }
        headers
    }

    pub(crate) async fn rest_get(&self, path: &str) -> Result<UpstreamResponse, String> {
        let resp = self
            .client
            .get(format!("{}{path}", self.supabase_url))
            .headers(self.service_headers())
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = resp.status().as_u16();
        let headers = resp
            .headers()
            .iter()
            .filter_map(|(k, v)| v.to_str().ok().map(|s| (k.to_string(), s.to_string())))
            .collect();
        let body = resp.bytes().await.map_err(|e| e.to_string())?.to_vec();
        Ok(UpstreamResponse {
            status,
            headers,
            body,
        })
    }

    pub(crate) async fn rest_post(
        &self,
        path: &str,
        body: &Value,
        prefer: Option<&str>,
        timeout: std::time::Duration,
    ) -> Result<(u16, String), String> {
        let mut req = self
            .client
            .post(format!("{}{path}", self.supabase_url))
            .headers(self.service_headers())
            .timeout(timeout)
            .json(body);
        if let Some(prefer) = prefer {
            req = req.header("Prefer", prefer);
        }
        let resp = req.send().await.map_err(|e| e.to_string())?;
        let status = resp.status().as_u16();
        let text = resp.text().await.map_err(|e| e.to_string())?;
        Ok((status, text))
    }

    pub(crate) async fn rest_patch(
        &self,
        path: &str,
        body: &Value,
        prefer: Option<&str>,
        timeout: std::time::Duration,
    ) -> Result<(u16, String), String> {
        let mut req = self
            .client
            .patch(format!("{}{path}", self.supabase_url))
            .headers(self.service_headers())
            .timeout(timeout)
            .json(body);
        if let Some(prefer) = prefer {
            req = req.header("Prefer", prefer);
        }
        let resp = req.send().await.map_err(|e| e.to_string())?;
        let status = resp.status().as_u16();
        let text = resp.text().await.map_err(|e| e.to_string())?;
        Ok((status, text))
    }

    pub(crate) async fn collect(resp: reqwest::Response) -> Result<UpstreamResponse, String> {
        let status = resp.status().as_u16();
        let headers = resp
            .headers()
            .iter()
            .filter_map(|(k, v)| v.to_str().ok().map(|s| (k.to_string(), s.to_string())))
            .collect();
        let body = resp.bytes().await.map_err(|e| e.to_string())?.to_vec();
        Ok(UpstreamResponse {
            status,
            headers,
            body,
        })
    }
}
