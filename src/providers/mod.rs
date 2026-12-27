mod cli;
use crate::{
    agent::{Agent, Conversation, Reply},
    config::AgentSpec,
    transport::{json as request, secret},
};
use anyhow::{bail, Result};
use async_trait::async_trait;
use reqwest::Client;
use serde_json::json;

pub struct Provider {
    pub spec: AgentSpec,
    pub http: Client,
}

#[async_trait]
impl Agent for Provider {
    async fn respond(&self, conv: &Conversation) -> Result<Reply> {
        conv.check_size()?;
        let prompt = conv.prompt()?;
        let model = &self.spec.model;
        let provider = self.spec.provider.as_str();
        let data = match provider {
            "echo" => return Reply::text(prompt),
            "codex" | "claude" | "grok" | "agy" | "opencode" | "command" => {
                return cli::reply(&self.spec, conv).await
            }
            "openai" => {
                request(
                    self.http
                        .post("https://api.openai.com/v1/chat/completions")
                        .bearer_auth(secret("OPENAI_API_KEY")?)
                        .json(&json!({"model":model,"messages":conv.messages})),
                )
                .await?
            }
            "anthropic" => {
                request(
                    self.http
                        .post("https://api.anthropic.com/v1/messages")
                        .header("x-api-key", secret("ANTHROPIC_API_KEY")?)
                        .header("anthropic-version", "2023-06-01")
                        .json(&json!({"model":model,"max_tokens":2048,"messages":conv.messages})),
                )
                .await?
            }
            "ollama" => {
                request(
                    self.http
                        .post(
                            self.spec
                                .url
                                .as_deref()
                                .unwrap_or("http://127.0.0.1:11434/api/chat"),
                        )
                        .json(&json!({"model":model,"messages":conv.messages,"stream":false})),
                )
                .await?
            }
            _ => bail!("Unknown provider {provider}"),
        };
        decode(provider, &data)
    }
}

fn decode(provider: &str, data: &serde_json::Value) -> Result<Reply> {
    let text = match provider {
        "openai" => data["choices"][0]["message"]["content"]
            .as_str()
            .unwrap_or_default()
            .into(),
        "anthropic" => data["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|b| b["type"] == "text")
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => data["message"]["content"]
            .as_str()
            .unwrap_or_default()
            .into(),
    };
    let mut reply = Reply::text(text)?;
    reply.usage = data.get("usage").cloned().or_else(|| {
        data.get("eval_count")
            .map(|count| json!({"input_tokens":data["prompt_eval_count"],"output_tokens":count}))
    });
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn api_text_and_usage() {
        let openai =
            json!({"choices":[{"message":{"content":"hello"}}],"usage":{"total_tokens":8}});
        let reply = decode("openai", &openai).unwrap();
        assert_eq!(reply.text, "hello");
        assert_eq!(reply.usage.unwrap()["total_tokens"], 8);
        let anthropic = json!({"content":[{"type":"text","text":"one"},{"type":"tool","text":"ignore"},{"type":"text","text":"two"}]});
        assert_eq!(decode("anthropic", &anthropic).unwrap().text, "one\ntwo");
        assert!(decode("openai", &json!({"choices":[]})).is_err());
        assert!(decode("anthropic", &json!({})).is_err());
    }
}
