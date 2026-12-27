use super::{state, unwrap_response, Version};
use crate::{
    agent::{Agent, Conversation, Reply, Thread},
    transport::{self, validate_url},
};
use anyhow::{ensure, Context, Result};
use async_trait::async_trait;
use futures_util::{StreamExt, TryStreamExt};
use reqwest::{Client, RequestBuilder, Url};
use serde_json::{json, Value};
use std::{io, time::Duration};
use tokio::{
    io::AsyncBufReadExt,
    time::{sleep, timeout},
};
use tokio_util::io::StreamReader;

#[derive(Clone)]
pub struct Remote {
    client: Client,
    endpoint: Url,
    pub version: Version,
    token_env: Option<String>,
    local_token: Option<String>,
}

impl Remote {
    pub fn new(
        client: Client,
        url: &str,
        version: Version,
        token_env: Option<String>,
    ) -> Result<Self> {
        Ok(Self {
            client,
            endpoint: validate_url(url)?,
            version,
            token_env,
            local_token: None,
        })
    }

    pub(crate) fn local(
        client: Client,
        url: &str,
        version: Version,
        token: String,
    ) -> Result<Self> {
        let mut remote = Self::new(client, url, version, None)?;
        remote.local_token = Some(token);
        Ok(remote)
    }

    fn headers(&self, request: RequestBuilder) -> Result<RequestBuilder> {
        let mut request = request.header("A2A-Version", self.version.label());
        if let Some(key) = &self.token_env {
            request = request.bearer_auth(transport::secret(key)?);
        }
        if let Some(token) = &self.local_token {
            request = request.bearer_auth(token);
        }
        Ok(request)
    }

    /// Discovery is informational. Never silently forward credentials or a
    /// conversation to a different destination from an untrusted card.
    pub async fn discover(&self) -> Result<Value> {
        let url = if self.endpoint.path().ends_with(".json") {
            self.endpoint.clone()
        } else {
            self.endpoint.join("/.well-known/agent-card.json")?
        };
        let card = transport::json(self.headers(self.client.get(url))?).await?;
        ensure!(
            card["name"].is_string() && card["skills"].is_array(),
            "Invalid agent card"
        );
        let rpc = if let Some(interfaces) = card["supportedInterfaces"].as_array() {
            interfaces
                .iter()
                .find(|v| v["protocolBinding"] == "JSONRPC")
                .and_then(|v| v["url"].as_str())
        } else {
            card["url"].as_str()
        };
        validate_url(rpc.context("Card has no JSON-RPC address")?)?;
        Ok(card)
    }

    fn rpc(&self, old: &str, new: &str, params: Value) -> Result<(Value, RequestBuilder)> {
        let id = json!(crate::id());
        let payload =
            json!({"jsonrpc":"2.0","id":id,"method":self.version.select(old,new),"params":params});
        Ok((
            id,
            self.headers(self.client.post(self.endpoint.clone()).json(&payload))?,
        ))
    }

    async fn call(&self, old: &str, new: &str, params: Value) -> Result<Value> {
        let (id, request) = self.rpc(old, new, params)?;
        transport::rpc_result(transport::json(request).await?, &id)
    }

    pub async fn send(&self, text: &str, thread: &Thread, wait: bool) -> Result<Value> {
        ensure!(!text.trim().is_empty(), "Supply a message");
        self.call(
            "message/send",
            "SendMessage",
            self.version.params(text, thread, wait),
        )
        .await
    }

    pub async fn get(&self, id: &str) -> Result<Value> {
        let result = self.call("tasks/get", "GetTask", json!({"id":id})).await?;
        ensure!(result["id"] == id, "A2A task ID mismatch");
        Ok(result)
    }

    pub async fn cancel(&self, id: &str) -> Result<Value> {
        let result = self
            .call("tasks/cancel", "CancelTask", json!({"id":id}))
            .await?;
        ensure!(result["id"] == id, "A2A task ID mismatch");
        Ok(result)
    }

    pub async fn list(&self, context: Option<&str>, page_token: Option<&str>) -> Result<Value> {
        ensure!(
            self.version == Version::V1,
            "ListTasks requires --protocol 1.0"
        );
        let mut params = json!({});
        if let Some(c) = context {
            params["contextId"] = json!(c);
        }
        if let Some(t) = page_token {
            params["pageToken"] = json!(t);
        }
        self.call("", "ListTasks", params).await
    }

    pub async fn wait(&self, initial: Value) -> Result<Value> {
        let task = unwrap_response(&initial);
        if !matches!(state(task).as_str(), "submitted" | "working") {
            return Ok(initial);
        }
        let id = task["id"].as_str().context("Missing task ID")?;
        timeout(Duration::from_secs(180), async {
            let mut delay = Duration::from_millis(150);
            loop {
                sleep(delay).await;
                let task = self.get(id).await?;
                if !matches!(state(&task).as_str(), "submitted" | "working") {
                    return Ok(task);
                }
                delay = (delay * 2).min(Duration::from_secs(2));
            }
        })
        .await
        .with_context(|| format!("Timed out waiting for task {id}. Use 'a2a status' to check it"))?
    }

    pub async fn stream(
        &self,
        text: &str,
        thread: &Thread,
        mut emit: impl FnMut(Value),
    ) -> Result<()> {
        let (id, request) = self.rpc(
            "message/stream",
            "SendStreamingMessage",
            self.version.params(text, thread, true),
        )?;
        let response = transport::send(request.header("accept", "text/event-stream")).await?;
        ensure!(
            response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|t| t.starts_with("text/event-stream")),
            "Expected an SSE response"
        );
        let mut size = 0usize;
        let stream = response
            .bytes_stream()
            .map_err(|e| io::Error::other(e.without_url()))
            .map(move |item| {
                let chunk = item?;
                size += chunk.len();
                if size > crate::MAX_BYTES {
                    return Err(io::Error::other("Stream exceeds 2 MiB"));
                }
                Ok(chunk)
            });
        let mut lines = StreamReader::new(stream).lines();
        let mut data = String::new();
        let mut finished = false;
        while let Some(line) = lines.next_line().await? {
            if let Some(content) = line.strip_prefix("data:") {
                data.push_str(content.strip_prefix(' ').unwrap_or(content));
                data.push('\n');
            } else if line.is_empty() && !data.is_empty() {
                let event = transport::rpc_result(serde_json::from_str(&data)?, &id)?;
                let status = event
                    .get("statusUpdate")
                    .or_else(|| event.get("task"))
                    .unwrap_or(&event);
                finished = event["final"] == true
                    || event.get("message").is_some()
                    || event["kind"] == "message"
                    || matches!(
                        state(status).as_str(),
                        "completed"
                            | "canceled"
                            | "failed"
                            | "rejected"
                            | "input-required"
                            | "auth-required"
                    );
                emit(event);
                data.clear();
                if finished {
                    break;
                }
            }
        }
        ensure!(finished, "Stream ended before a final event");
        Ok(())
    }
}

#[async_trait]
impl Agent for Remote {
    async fn respond(&self, conv: &Conversation) -> Result<Reply> {
        let result = self.send(conv.prompt()?, &conv.remote, true).await?;
        let result = self.wait(result).await?;
        let mut reply = super::reply(&result)?;
        if reply.remote.context_id.is_none() {
            reply.remote.context_id = conv.remote.context_id.clone();
        }
        Ok(reply)
    }
}
