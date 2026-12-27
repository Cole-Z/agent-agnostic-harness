mod client;
mod server;
use crate::agent::{Reply, Thread};
use anyhow::{bail, ensure, Context, Result};
pub use client::Remote;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
pub use server::{serve, Hosted};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
pub enum Version {
    #[default]
    #[serde(rename = "0.3", alias = "0.3.0")]
    #[value(name = "0.3", alias = "0.3.0")]
    V03,
    #[serde(rename = "1.0", alias = "1.0.0")]
    #[value(name = "1.0", alias = "1.0.0")]
    V1,
}

impl Version {
    pub fn label(self) -> &'static str {
        self.select("0.3", "1.0")
    }
    fn select<'a>(self, old: &'a str, new: &'a str) -> &'a str {
        if self == Self::V1 {
            new
        } else {
            old
        }
    }
    fn part(self, text: &str) -> Value {
        match self {
            Self::V03 => json!({"kind":"text","text":text}),
            Self::V1 => json!({"text":text}),
        }
    }
    fn message(self, text: &str, user: bool, thread: &Thread) -> Value {
        let mut msg = json!({"role":if user{self.select("user","ROLE_USER")}else{self.select("agent","ROLE_AGENT")},
            "messageId":crate::id(),"parts":[self.part(text)]});
        if self == Self::V03 {
            msg["kind"] = json!("message");
        }
        if let Some(id) = &thread.context_id {
            msg["contextId"] = json!(id);
        }
        if let Some(id) = &thread.task_id {
            msg["taskId"] = json!(id);
        }
        msg
    }
    fn params(self, text: &str, thread: &Thread, wait: bool) -> Value {
        let config = if self == Self::V1 {
            json!({"returnImmediately":!wait})
        } else {
            json!({"blocking":wait})
        };
        json!({"message":self.message(text,true,thread),"configuration":config})
    }
    fn state(self, state: &str) -> String {
        if self == Self::V03 {
            state.into()
        } else {
            format!(
                "TASK_STATE_{}",
                state.to_ascii_uppercase().replace('-', "_")
            )
        }
    }
}

fn parts_text(value: &Value) -> String {
    value["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn state(task: &Value) -> String {
    task["status"]["state"]
        .as_str()
        .unwrap_or_default()
        .trim_start_matches("TASK_STATE_")
        .to_ascii_lowercase()
        .replace('_', "-")
}

pub fn unwrap_response(value: &Value) -> &Value {
    value
        .get("task")
        .or_else(|| value.get("message"))
        .unwrap_or(value)
}

pub fn reply(value: &Value) -> Result<Reply> {
    let obj = unwrap_response(value);
    let mut remote = Thread {
        context_id: obj["contextId"].as_str().map(str::to_owned),
        task_id: None,
    };
    if obj.get("parts").is_some() {
        ensure!(
            matches!(obj["role"].as_str(), Some("agent" | "ROLE_AGENT")),
            "Expected an agent message"
        );
        return Ok(Reply {
            remote,
            ..Reply::text(parts_text(obj))?
        });
    }
    let state = state(obj);
    let message = parts_text(&obj["status"]["message"]);
    let task_id = obj["id"].as_str().context("Missing task ID")?;
    match state.as_str() {
        "completed" => {}
        "input-required" => remote.task_id = Some(task_id.to_owned()),
        "auth-required" => bail!("Task {task_id} requires authentication"),
        "failed" | "canceled" | "rejected" => bail!("Task {task_id} {state}: {message}"),
        _ => bail!("Unexpected A2A task state '{state}' for {task_id}"),
    }
    let artifacts = obj["artifacts"].as_array().cloned().unwrap_or_default();
    let output = artifacts
        .iter()
        .map(parts_text)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    let text = if !output.is_empty() && state == "completed" {
        output
    } else if !message.is_empty() {
        message
    } else if !artifacts.is_empty() {
        format!("Received {} non-text artifact(s)", artifacts.len())
    } else {
        bail!("Task {task_id} has no text or artifacts")
    };
    Ok(Reply {
        remote,
        needs_input: state == "input-required",
        artifacts,
        usage: obj["metadata"].get("harnessUsage").cloned(),
        ..Reply::text(text)?
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wire_formats() {
        for version in [Version::V03, Version::V1] {
            let params = version.params("hi", &Thread::default(), true);
            let msg = &params["message"];
            assert!(uuid::Uuid::parse_str(msg["messageId"].as_str().unwrap()).is_ok());
            assert_eq!(parts_text(msg), "hi");
            assert_eq!(msg.get("kind").is_some(), version == Version::V03);
            assert_eq!(msg["role"], version.select("user", "ROLE_USER"));
            assert!(msg.get("taskId").is_none());
        }
    }
    #[test]
    fn interrupted_task_resumes_but_completed_task_does_not() {
        let mut task = json!({"id":"1","contextId":"ctx","status":{"state":"TASK_STATE_INPUT_REQUIRED","message":{"parts":[{"text":"Which?"}]}}});
        let answer = reply(&json!({"task":task})).unwrap();
        assert!(answer.needs_input);
        assert_eq!(answer.remote.task_id.as_deref(), Some("1"));
        task["status"]["state"] = json!("completed");
        task["artifacts"] = json!([{"parts":[{"text":"done"}]}]);
        let answer = reply(&task).unwrap();
        assert_eq!(answer.text, "done");
        assert_eq!(answer.remote.task_id, None);
        assert_eq!(answer.remote.context_id.as_deref(), Some("ctx"));
    }
}
