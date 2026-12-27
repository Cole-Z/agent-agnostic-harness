use anyhow::{bail, ensure, Context, Result};
use reqwest::{Client, RequestBuilder, Response, Url};
use serde_json::Value;
use std::time::Duration;

pub fn client() -> Result<Client> {
    Ok(Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(185))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!(
            "agent-agnostic-harness/",
            env!("CARGO_PKG_VERSION")
        ))
        .build()?)
}

pub fn validate_url(url: &str) -> Result<Url> {
    let parsed = Url::parse(url).context("Invalid endpoint URL")?;
    let local = matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    ensure!(
        parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.fragment().is_none()
            && parsed.host().is_some()
            && (parsed.scheme() == "https" || (parsed.scheme() == "http" && local)),
        "Use HTTPS or loopback HTTP, without URL credentials or fragments"
    );
    Ok(parsed)
}

pub fn secret(name: &str) -> Result<String> {
    std::env::var(name)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .with_context(|| format!("Set {name} in the environment"))
}

pub async fn send(builder: RequestBuilder) -> Result<Response> {
    let r = builder.send().await.map_err(|e| e.without_url())?;
    if !r.status().is_success() {
        bail!("HTTP {} from endpoint", r.status());
    }
    Ok(r)
}

pub async fn json(builder: RequestBuilder) -> Result<Value> {
    let mut response = send(builder).await?;
    let mut buf = Vec::new();
    while let Some(part) = response.chunk().await.map_err(|e| e.without_url())? {
        ensure!(
            buf.len() + part.len() <= crate::MAX_BYTES,
            "Response exceeds 2 MiB"
        );
        buf.extend_from_slice(&part);
    }
    serde_json::from_slice(&buf).context("Invalid JSON response")
}

#[derive(thiserror::Error, Debug)]
#[error("JSON-RPC error {code}: {message}")]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

pub fn rpc_result(mut response: Value, id: &Value) -> Result<Value> {
    ensure!(
        response["jsonrpc"] == "2.0" && response.get("method").is_none(),
        "Invalid JSON-RPC response"
    );
    ensure!(response.get("id") == Some(id), "Response ID mismatch");
    ensure!(
        response.get("result").is_some() ^ response.get("error").is_some(),
        "Expected exactly one of result or error"
    );
    if let Some(error) = response.get("error") {
        return Err(RpcError {
            code: error["code"].as_i64().context("Missing error code")?,
            message: error["message"]
                .as_str()
                .context("Missing error message")?
                .into(),
        }
        .into());
    }
    ensure!(!response["result"].is_null(), "Missing JSON-RPC result");
    Ok(response["result"].take())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn url_policy() {
        for url in [
            "https://example.org/rpc",
            "http://127.0.0.1:8000/rpc",
            "http://[::1]:8888",
            "http://localhost",
        ] {
            assert!(validate_url(url).is_ok());
        }
        for url in [
            "http://example.org/rpc",
            "https://user:pass@example.org/rpc",
            "http://localhost.example",
            "file:///tmp/x",
            "https://x/#secret",
        ] {
            assert!(validate_url(url).is_err());
        }
    }

    #[test]
    fn invalid_envelopes() {
        for v in [
            json!({"id":"a","result":1}),
            json!({"jsonrpc":"2.0","id":"a","error":{},"result":1}),
            json!({"jsonrpc":"2.0","id":"b","result":1}),
            json!({"jsonrpc":"2.0","id":"a","result":null}),
        ] {
            assert!(rpc_result(v, &json!("a")).is_err());
        }
    }
}
