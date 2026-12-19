//! Trae CN 本地代理：路由模式与聚合模式共用一套 OpenAI Chat 转发。
//!
//! - 路由模式：`/trae-cn/route/v1/chat/completions`，上游由当前选中的供应商决定；
//! - 聚合模式：`/trae-cn/agg/:route_key/v1/chat/completions`，一条模型一个 key。
//!
//! Trae 的 `base_url` 会原样当完整地址用（和官方自定义模型一致，带
//! `/chat/completions`），所以这里按完整路径注册。

use super::{
    handler_config::OPENAI_PARSER_CONFIG,
    handler_context::RequestContext, hyper_client::send_request,
    response_processor::process_response, server::ProxyState,
};
use crate::app_config::AppType;
use crate::provider::Provider;
use crate::services::trae_cn::{self, MODE_AGGREGATE, MODE_ROUTE};
use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const TRAE_TAG: &str = "Trae CN";

fn api_error(
    status: StatusCode,
    message: impl Into<String>,
    error_type: &str,
    code: &str,
) -> Response {
    (
        status,
        Json(json!({
            "error": {
                "message": message.into(),
                "type": error_type,
                "code": code,
            }
        })),
    )
        .into_response()
}

fn provider_record(provider: &trae_cn::TraeProvider) -> Provider {
    Provider::with_id(
        provider.id.clone(),
        provider.name.clone(),
        json!({
            "baseURL": provider.base_url,
            "apiKey": provider.api_key,
            "models": provider.models,
        }),
        None,
    )
}

async fn forward_chat(
    state: ProxyState,
    headers: HeaderMap,
    request: axum::extract::Request,
    provider: trae_cn::TraeProvider,
    upstream_model: String,
    requested_model: String,
) -> Response {
    let body_bytes = match request.into_body().collect().await {
        Ok(body) => body.to_bytes(),
        Err(error) => {
            return api_error(
                StatusCode::BAD_REQUEST,
                format!("Failed to read request body: {error}"),
                "invalid_request_error",
                "invalid_request",
            );
        }
    };
    let mut body: Value = match serde_json::from_slice(&body_bytes) {
        Ok(body) => body,
        Err(error) => {
            return api_error(
                StatusCode::BAD_REQUEST,
                format!("Invalid JSON body: {error}"),
                "invalid_request_error",
                "invalid_json",
            );
        }
    };

    let Some(upstream_url) = custom_chat_completions_url(&provider.base_url) else {
        return api_error(
            StatusCode::BAD_GATEWAY,
            "Selected provider has no valid base URL.",
            "upstream_error",
            "invalid_base_url",
        );
    };
    let upstream_uri: http::Uri = match upstream_url.parse() {
        Ok(uri) => uri,
        Err(error) => {
            return api_error(
                StatusCode::BAD_GATEWAY,
                format!("Selected provider base URL is invalid: {error}"),
                "upstream_error",
                "invalid_base_url",
            );
        }
    };

    let is_stream = body.get("stream").and_then(Value::as_bool).unwrap_or(false);
    body["model"] = Value::String(upstream_model.clone());
    let upstream_body = match serde_json::to_vec(&body) {
        Ok(body) => body,
        Err(error) => {
            return api_error(
                StatusCode::BAD_REQUEST,
                format!("Failed to encode request body: {error}"),
                "invalid_request_error",
                "invalid_request",
            );
        }
    };

    let mut upstream_headers = HeaderMap::new();
    upstream_headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    let accept = headers
        .get(header::ACCEPT)
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(if is_stream {
            "text/event-stream"
        } else {
            "application/json"
        });
    if let Ok(value) = HeaderValue::from_str(accept) {
        upstream_headers.insert(header::ACCEPT, value);
    }
    if let Some(user_agent) = headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| HeaderValue::from_str(value).ok())
    {
        upstream_headers.insert(header::USER_AGENT, user_agent);
    }
    if !provider.api_key.trim().is_empty() {
        match HeaderValue::from_str(&format!("Bearer {}", provider.api_key.trim())) {
            Ok(value) => {
                upstream_headers.insert(header::AUTHORIZATION, value);
            }
            Err(error) => {
                return api_error(
                    StatusCode::BAD_GATEWAY,
                    format!("Provider API key is invalid: {error}"),
                    "upstream_error",
                    "invalid_provider_key",
                );
            }
        }
    }

    let provider_record = provider_record(&provider);
    let mut ctx = match RequestContext::for_external_provider(
        &state,
        &body,
        &headers,
        AppType::TraeCn,
        provider_record,
        requested_model,
        TRAE_TAG,
        "trae-cn",
    )
    .await
    {
        Ok(ctx) => ctx,
        Err(error) => {
            log::warn!("[trae-cn] request context failed: {error}");
            return api_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to prepare Trae CN request",
                "server_error",
                "internal_error",
            );
        }
    };
    ctx.outbound_model = Some(upstream_model.clone());

    let timeout_secs = u64::from(ctx.app_config.non_streaming_timeout).max(1);
    let proxy_url = super::http_client::get_current_proxy_url();
    let started = Instant::now();
    let upstream = match send_request(
        upstream_uri,
        "trae-cn upstream",
        Method::POST,
        upstream_headers,
        http::Extensions::new(),
        upstream_body,
        Duration::from_secs(timeout_secs),
        proxy_url.as_deref(),
    )
    .await
    {
        Ok(response) => response,
        Err(error) => {
            log::warn!(
                "[trae-cn] upstream request failed after {}ms: {error}",
                started.elapsed().as_millis()
            );
            return api_error(
                StatusCode::BAD_GATEWAY,
                format!("Upstream request failed: {error}"),
                "upstream_error",
                "upstream_error",
            );
        }
    };

    match process_response(
        upstream,
        &ctx,
        &state,
        &OPENAI_PARSER_CONFIG,
        is_stream,
        None,
    )
    .await
    {
        Ok(response) => response,
        Err(error) => {
            log::warn!("[trae-cn] response processing failed: {error}");
            api_error(
                StatusCode::BAD_GATEWAY,
                format!("Upstream response failed: {error}"),
                "upstream_error",
                "upstream_error",
            )
        }
    }
}

/// GET /trae-cn/v1/models
pub async fn handle_models(State(state): State<ProxyState>, headers: HeaderMap) -> Response {
    let _ = headers;
    let Ok(mode) = trae_cn::get_mode(&state.db) else {
        return api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed to read Trae CN mode",
            "server_error",
            "internal_error",
        );
    };
    let Ok(providers) = trae_cn::list_providers(&state.db) else {
        return api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed to read Trae CN providers",
            "server_error",
            "internal_error",
        );
    };
    let active = trae_cn::get_active_provider(&state.db).ok().flatten();
    let selected: Vec<&trae_cn::TraeProvider> = match mode.as_str() {
        MODE_ROUTE => providers
            .iter()
            .filter(|provider| Some(&provider.id) == active.as_ref())
            .collect(),
        _ => providers.iter().collect(),
    };
    let aggregate = mode == MODE_AGGREGATE;
    let mut data: Vec<Value> = Vec::new();
    for provider in selected.into_iter() {
        for model in provider.models.iter() {
            let id = if aggregate {
                format!("{}__{}", model.id, provider.id)
            } else {
                model.id.clone()
            };
            data.push(json!({
                "id": id,
                "object": "model",
                "owned_by": provider.name,
                "name": model.name,
                "context_window": model.context_window,
            }));
        }
    }
    (
        StatusCode::OK,
        Json(json!({"object": "list", "data": data})),
    )
        .into_response()
}

/// POST /trae-cn/route/v1/chat/completions
pub async fn handle_route_chat(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    request: axum::extract::Request,
) -> Response {
    let Ok(mode) = trae_cn::get_mode(&state.db) else {
        return api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed to read Trae CN mode",
            "server_error",
            "internal_error",
        );
    };
    if mode != MODE_ROUTE {
        return api_error(
            StatusCode::CONFLICT,
            "Trae CN is not in route mode.",
            "invalid_request_error",
            "mode_mismatch",
        );
    }
    let Ok(Some(active)) = trae_cn::get_active_provider(&state.db) else {
        return api_error(
            StatusCode::CONFLICT,
            "No active provider selected for route mode.",
            "invalid_request_error",
            "no_active_provider",
        );
    };
    let Ok(providers) = trae_cn::list_providers(&state.db) else {
        return api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed to read Trae CN providers",
            "server_error",
            "internal_error",
        );
    };
    let Some(provider) = providers.into_iter().find(|item| item.id == active) else {
        return api_error(
            StatusCode::NOT_FOUND,
            format!("Provider '{active}' not found."),
            "invalid_request_error",
            "provider_not_found",
        );
    };

    // 从 body 里拿模型名，只允许该供应商声明过的模型。
    let body_bytes = match request.into_body().collect().await {
        Ok(body) => body.to_bytes(),
        Err(error) => {
            return api_error(
                StatusCode::BAD_REQUEST,
                format!("Failed to read request body: {error}"),
                "invalid_request_error",
                "invalid_request",
            );
        }
    };
    let body: Value = match serde_json::from_slice(&body_bytes) {
        Ok(body) => body,
        Err(error) => {
            return api_error(
                StatusCode::BAD_REQUEST,
                format!("Invalid JSON body: {error}"),
                "invalid_request_error",
                "invalid_json",
            );
        }
    };
    let Some(requested) = body
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .map(str::to_string)
    else {
        return api_error(
            StatusCode::BAD_REQUEST,
            "Field 'model' is required.",
            "invalid_request_error",
            "invalid_request",
        );
    };
    // Trae 发来的 `model` 可能是供应商声明的 ID，也可能是 Trae 内部的
    // `custom_openai_compatible//<model_name>` 全名，两种都认。
    let Some(upstream_model) = resolve_requested_model(&provider, &requested) else {
        return api_error(
            StatusCode::NOT_FOUND,
            format!(
                "Model '{requested}' not found in provider '{}'.",
                provider.name
            ),
            "invalid_request_error",
            "model_not_found",
        );
    };

    let replay = rebuild_request(&state, &headers, &body_bytes);
    forward_chat(state, headers, replay, provider, upstream_model, requested).await
}

/// POST /trae-cn/agg/:route_key/v1/chat/completions
pub async fn handle_aggregate_chat(
    State(state): State<ProxyState>,
    Path(route_key): Path<String>,
    headers: HeaderMap,
    request: axum::extract::Request,
) -> Response {
    let Ok(mode) = trae_cn::get_mode(&state.db) else {
        return api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed to read Trae CN mode",
            "server_error",
            "internal_error",
        );
    };
    if mode != MODE_AGGREGATE {
        return api_error(
            StatusCode::CONFLICT,
            "Trae CN is not in aggregate mode.",
            "invalid_request_error",
            "mode_mismatch",
        );
    }
    let Ok(Some((provider, model))) = trae_cn::resolve_aggregate_route(&state.db, &route_key)
    else {
        return api_error(
            StatusCode::NOT_FOUND,
            format!("Aggregate route '{route_key}' not found."),
            "invalid_request_error",
            "model_not_found",
        );
    };

    let body_bytes = match request.into_body().collect().await {
        Ok(body) => body.to_bytes(),
        Err(error) => {
            return api_error(
                StatusCode::BAD_REQUEST,
                format!("Failed to read request body: {error}"),
                "invalid_request_error",
                "invalid_request",
            );
        }
    };
    let body: Value = match serde_json::from_slice(&body_bytes) {
        Ok(body) => body,
        Err(error) => {
            return api_error(
                StatusCode::BAD_REQUEST,
                format!("Invalid JSON body: {error}"),
                "invalid_request_error",
                "invalid_json",
            );
        }
    };
    let requested = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let replay = rebuild_request(&state, &headers, &body_bytes);
    forward_chat(state, headers, replay, provider, model.id, requested).await
}

/// 把 Trae 传回来的模型名映射回供应商声明的模型 ID。
fn resolve_requested_model(provider: &trae_cn::TraeProvider, requested: &str) -> Option<String> {
    let short = requested.rsplit("//").next().unwrap_or(requested);
    provider
        .models
        .iter()
        .find(|model| model.id == requested || model.id == short || model.name == requested)
        .map(|model| model.id.clone())
}

/// 已经读过 body 了，`forward_chat` 还要再读一次，这里拼一个等价的请求。
fn rebuild_request(
    _state: &ProxyState,
    _headers: &HeaderMap,
    body_bytes: &bytes::Bytes,
) -> axum::extract::Request {
    axum::extract::Request::builder()
        .method(Method::POST)
        .uri("/trae-cn/v1/chat/completions")
        .body(axum::body::Body::from(body_bytes.clone()))
        .unwrap_or_else(|_| axum::extract::Request::new(axum::body::Body::empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_record_carries_credentials() {
        let provider = trae_cn::TraeProvider {
            id: "deepseek".to_string(),
            name: "DeepSeek".to_string(),
            base_url: "https://api.deepseek.com".to_string(),
            api_key: "sk-test".to_string(),
            ..Default::default()
        };
        let record = provider_record(&provider);
        assert_eq!(record.id, "deepseek");
        assert_eq!(record.settings_config["apiKey"], "sk-test");
    }
}

/// 把供应商 base URL 拼成 OpenAI chat/completions 端点（Trae 的自定义模型一律走这个形状）。
pub(crate) fn custom_chat_completions_url(base_url: &str) -> Option<String> {
    let base_url = base_url.trim().trim_end_matches('/');
    if base_url.is_empty() {
        return None;
    }
    let lower = base_url.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return None;
    }
    if lower.ends_with("/chat/completions") {
        Some(base_url.to_string())
    } else if lower.ends_with("/v1") || lower.ends_with("/v1beta") {
        Some(format!("{base_url}/chat/completions"))
    } else {
        Some(format!("{base_url}/v1/chat/completions"))
    }
}
