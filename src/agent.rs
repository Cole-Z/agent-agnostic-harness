use anyhow::{ensure, Result};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: String,
}

#[derive(Default, Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Thread {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Conversation {
    pub messages: Vec<Message>,
    pub remote: Thread,
}

impl Conversation {
    pub fn push(&mut self, role: Role, content: String) {
        self.messages.push(Message { role, content });
    }

    pub fn prompt(&self) -> Result<&str> {
        let last = self
            .messages
            .last()
            .ok_or_else(|| anyhow::anyhow!("Empty conversation"))?;
        ensure!(
            last.role == Role::User && !last.content.trim().is_empty(),
            "Expected user input"
        );
        Ok(&last.content)
    }

    pub fn transcript(&self) -> String {
        if let [msg] = &self.messages[..] {
            return msg.content.clone();
        }
        self.messages
            .iter()
            .map(|m| format!("{:?}: {}", m.role, m.content))
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    pub fn check_size(&self) -> Result<()> {
        self.check_bounds(0, 0)
    }

    pub(crate) fn check_next(&self, prompt: &str) -> Result<()> {
        ensure!(!prompt.trim().is_empty(), "Expected user input");
        self.check_bounds(1, prompt.len())
    }

    fn check_bounds(&self, messages: usize, bytes: usize) -> Result<()> {
        ensure!(
            self.messages.len() + messages <= 256
                && self.messages.iter().map(|m| m.content.len()).sum::<usize>() + bytes
                    <= 512 * 1024,
            "Conversation limit reached. Use /clear or start a new session"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Reply {
    pub text: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_input: bool,
    #[serde(default, skip_serializing_if = "Thread::is_empty")]
    pub remote: Thread,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifacts: Vec<Value>,
}

impl Thread {
    pub fn is_empty(&self) -> bool {
        self.task_id.is_none() && self.context_id.is_none()
    }
}
impl Reply {
    pub fn text(text: impl Into<String>) -> Result<Self> {
        let text = text.into();
        ensure!(!text.trim().is_empty(), "Agent returned no text");
        ensure!(text.len() <= 512 * 1024, "Agent reply exceeds 512 KiB");
        Ok(Self {
            text,
            ..Self::default()
        })
    }
}

/// Each adapter gets the complete local transcript. Stateful remotes use only the
/// latest message and the server-issued context and pending task identifiers.
#[async_trait]
pub trait Agent: Send + Sync {
    async fn respond(&self, conversation: &Conversation) -> Result<Reply>;
}
