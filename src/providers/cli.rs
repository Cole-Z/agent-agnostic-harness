use crate::{
    agent::{Conversation, Reply},
    config::AgentSpec,
    MAX_BYTES,
};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::Command,
    time::timeout,
};

async fn read_pipe(pipe: impl AsyncRead + Unpin) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    pipe.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut buf)
        .await?;
    ensure!(buf.len() <= MAX_BYTES, "CLI output exceeded 2 MiB");
    Ok(buf)
}

pub async fn reply(spec: &AgentSpec, conv: &Conversation) -> Result<Reply> {
    let provider = spec.provider.as_str();
    // Give CLIs an empty working directory unless the operator selected one.
    let scratch = tempfile::tempdir()?;
    let cwd = spec.workspace.as_deref().unwrap_or(scratch.path());
    let mut cmd = spec
        .command
        .as_ref()
        .map_or_else(|| Command::new(provider), |command| command.process());
    cmd.current_dir(cwd).kill_on_drop(true);
    let mut input = conv.transcript();
    match provider {
        "command" => &mut cmd,
        "codex" => cmd.args([
            "exec",
            "--skip-git-repo-check",
            "--sandbox",
            "read-only",
            "--ephemeral",
            "--color",
            "never",
        ]),
        "claude" => cmd.args(["-p", "--tools", "", "--no-session-persistence"]),
        "grok" => cmd.args([
            "--tools",
            "",
            "--no-subagents",
            "--no-memory",
            "--disable-web-search",
            "--max-turns",
            "1",
        ]),
        "agy" => {
            input = json!({"event":"user","message":{"content":input}}).to_string() + "\n";
            cmd.args([
                "--sandbox",
                "--disable-slash-commands",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
            ])
        }
        "opencode" => cmd
            .args([
                "run",
                "--standalone",
                "--agent",
                "plan",
                "--archived",
                "--format",
                "json",
            ])
            .env("OPENCODE_CONFIG_CONTENT", r#"{"permission":{"*":"deny"}}"#),
        _ => bail!("Unsupported CLI {provider}"),
    };
    if let Some(model) = &spec.model {
        cmd.arg("--model").arg(model);
    }
    if provider == "codex" {
        cmd.arg("-");
    }
    if provider == "grok" {
        cmd.arg("-p");
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| {
            let program = cmd.as_std().get_program().to_string_lossy();
            format!("Could not start {program}. Check the executable and PATH")
        })?;
    let mut stdin = child.stdin.take().context("CLI input")?;
    let stdout = child.stdout.take().context("CLI output")?;
    let stderr = child.stderr.take().context("CLI diagnostics")?;
    let write = async move {
        let sent = stdin.write_all(input.as_bytes()).await;
        drop(stdin);
        Ok::<_, anyhow::Error>(sent)
    };
    let (write, stdout, stderr, status) = timeout(Duration::from_secs(180), async {
        tokio::try_join!(write, read_pipe(stdout), read_pipe(stderr), async {
            Ok(child.wait().await?)
        })
    })
    .await
    .context("Provider exceeded 180 seconds")??;
    if !status.success() {
        let detail = String::from_utf8_lossy(&stderr);
        let reason = detail
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("Check provider login and model");
        bail!(
            "{provider} failed ({status}): {}",
            reason.chars().take(300).collect::<String>()
        );
    }
    write?;
    parse(provider, &String::from_utf8(stdout)?)
}

/// Extract only the final answers. Tool activity and private model reasoning
/// from event-oriented CLIs must never be replayed as the assistant's message.
fn parse(provider: &str, raw: &str) -> Result<Reply> {
    if !matches!(provider, "agy" | "opencode") {
        return Reply::text(raw.trim());
    }
    let mut fragments = Vec::new();
    let mut usage = None;
    for line in raw.lines().filter(|l| !l.trim().is_empty()) {
        let e: Value = serde_json::from_str(line).context("Invalid CLI event stream")?;
        if provider == "agy" && e["event"] == "result" {
            let res = &e["result"];
            ensure!(
                res["status"] != "ERROR",
                "AGY failed: {}",
                res["error"].as_str().unwrap_or("check login and model")
            );
            fragments.push(res["response"].as_str().unwrap_or_default().to_owned());
            usage = res.get("usage").cloned();
        }
        if provider == "opencode" {
            match e["type"].as_str() {
                Some("text") => {
                    fragments.push(e["part"]["text"].as_str().unwrap_or_default().to_owned())
                }
                Some("step_finish") => {
                    usage = Some(json!({"tokens":e["part"]["tokens"],"cost":e["part"]["cost"]}))
                }
                Some("error") => bail!(
                    "OpenCode failed: {}",
                    e["error"]["data"]["message"]
                        .as_str()
                        .unwrap_or("check login and model")
                ),
                _ => {}
            }
        }
    }
    let mut result = Reply::text(fragments.join("\n").trim())?;
    result.usage = usage;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_public_text() {
        let input="{\"type\":\"reasoning\",\"part\":{\"text\":\"ignored\"}}\n{\"type\":\"text\",\"part\":{\"text\":\"reply\"}}";
        assert_eq!(parse("opencode", input).unwrap().text, "reply");
        assert!(parse("opencode", r#"{"type":"error"}"#).is_err());
        assert_eq!(
            parse(
                "agy",
                r#"{"event":"result","result":{"status":"OK","response":"result"}} "#
            )
            .unwrap()
            .text,
            "result"
        );
        assert!(parse("grok", " ").is_err());
    }
}
