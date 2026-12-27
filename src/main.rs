use reqwest::blocking::{Client, RequestBuilder};
use serde_json::{json, Value};
use std::env;
use std::error::Error;
use std::io::{self, BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;
use uuid::Uuid;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn client() -> Result<Client> {
    Ok(Client::builder()
        .timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::none())
        .build()?)
}

fn response(request: RequestBuilder) -> Result<Value> {
    Ok(request.send()?.error_for_status()?.json()?)
}

fn validate_url(url: &str) -> Result<()> {
    let parsed = reqwest::Url::parse(url)?;
    let local = matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || !(parsed.scheme() == "https" || (parsed.scheme() == "http" && local))
    {
        return Err("Use HTTPS or loopback HTTP, without URL credentials".into());
    }
    Ok(())
}

fn prompt(label: &str) -> Result<Option<String>> {
    print!("{label}");
    io::stdout().flush()?;
    let mut line = String::new();
    if io::stdin().read_line(&mut line)? == 0 {
        return Ok(None);
    }
    Ok(Some(line.trim().to_owned()))
}

fn cli_reply(provider: &str, messages: &[Value]) -> Result<String> {
    let transcript = messages
        .iter()
        .map(|m| {
            format!(
                "{}: {}",
                m["role"].as_str().unwrap_or(""),
                m["content"].as_str().unwrap_or("")
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut command = if provider == "codex" {
        let mut c = Command::new("codex");
        c.args([
            "exec",
            "--skip-git-repo-check",
            "--sandbox",
            "read-only",
            "-",
        ]);
        c
    } else {
        let mut c = Command::new("claude");
        c.args(["-p", "--tools", ""]);
        c
    };
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or("missing CLI stdin")?
        .write_all(transcript.as_bytes())?;
    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Err(format!(
            "Provider CLI failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

fn chat_reply(
    http: &Client,
    provider: &str,
    model: Option<&str>,
    messages: &[Value],
) -> Result<String> {
    if provider == "echo" {
        return Ok(messages
            .last()
            .and_then(|m| m["content"].as_str())
            .unwrap_or("")
            .to_owned());
    }
    if provider == "codex" || provider == "claude" {
        return cli_reply(provider, messages);
    }
    let model = model.ok_or("Supply a model for API chat")?;
    let value = match provider {
        "openai" => {
            let key = env::var("OPENAI_API_KEY").map_err(|_| "Set OPENAI_API_KEY")?;
            response(
                http.post("https://api.openai.com/v1/chat/completions")
                    .bearer_auth(key)
                    .json(&json!({"model": model, "messages": messages})),
            )?
        }
        "anthropic" => {
            let key = env::var("ANTHROPIC_API_KEY").map_err(|_| "Set ANTHROPIC_API_KEY")?;
            response(
                http.post("https://api.anthropic.com/v1/messages")
                    .header("x-api-key", key)
                    .header("anthropic-version", "2023-06-01")
                    .json(&json!({"model": model, "max_tokens": 1024, "messages": messages})),
            )?
        }
        _ => return Err("Unknown provider".into()),
    };
    let text = if provider == "openai" {
        value["choices"][0]["message"]["content"]
            .as_str()
            .unwrap_or("")
            .to_owned()
    } else {
        value["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|b| b["type"] == "text")
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    };
    if text.is_empty() {
        return Err("Provider returned no text".into());
    }
    Ok(text)
}

fn chat(provider: &str, model: Option<&str>) -> Result<()> {
    let http = client()?;
    let mut messages = Vec::new();
    println!("Chat: /quit exits; /clear resets history.");
    while let Some(line) = prompt("you> ")? {
        if line == "/quit" {
            break;
        }
        if line == "/clear" {
            messages.clear();
            continue;
        }
        if line.is_empty() {
            continue;
        }
        messages.push(json!({"role":"user", "content":line}));
        match chat_reply(&http, provider, model, &messages) {
            Ok(reply) => {
                println!("agent> {reply}");
                messages.push(json!({"role":"assistant", "content":reply}));
            }
            Err(e) => {
                messages.pop();
                eprintln!("Error: {e}");
            }
        }
    }
    Ok(())
}

fn a2a_payload(message: &str, request_id: &str) -> Value {
    json!({"jsonrpc":"2.0", "id":request_id, "method":"message/send",
        "params":{"message":{"role":"user", "messageId":Uuid::new_v4().to_string(),
            "parts":[{"kind":"text", "text":message}]}}})
}

fn a2a(url: &str, message: &str) -> Result<()> {
    validate_url(url)?;
    let id = Uuid::new_v4().to_string();
    let result = response(client()?.post(url).json(&a2a_payload(message, &id)))?;
    if result["id"].as_str() != Some(id.as_str()) {
        return Err("A2A response ID mismatch".into());
    }
    if !result["error"].is_null() {
        return Err(format!("A2A error: {}", result["error"]).into());
    }
    if result.get("result").is_none() {
        return Err("A2A response missing result".into());
    }
    println!("{}", serde_json::to_string_pretty(&result["result"])?);
    Ok(())
}

struct Mcp {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    next_id: u64,
}

impl Mcp {
    fn start(args: &[String]) -> Result<Self> {
        if args.is_empty() {
            return Err("Supply a local MCP server command".into());
        }
        let mut child = Command::new(&args[0])
            .args(&args[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let stdin = child.stdin.take().ok_or("missing MCP stdin")?;
        let stdout = child.stdout.take().ok_or("missing MCP stdout")?;
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                match line {
                    Ok(line) => {
                        if tx.send(line).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });
        Ok(Self {
            child,
            stdin,
            lines,
            next_id: 0,
        })
    }

    fn send(&mut self, value: &Value) -> Result<()> {
        writeln!(self.stdin, "{}", serde_json::to_string(value)?)?;
        self.stdin.flush()?;
        Ok(())
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params}))?;
        loop {
            let line = self.lines.recv_timeout(Duration::from_secs(60))?;
            let msg: Value = serde_json::from_str(&line)?;
            if msg.get("method").is_none() && msg["id"] == id {
                if !msg["error"].is_null() {
                    return Err(format!("MCP error: {}", msg["error"]).into());
                }
                return msg
                    .get("result")
                    .cloned()
                    .ok_or_else(|| "MCP response missing result".into());
            }
            if msg.get("method").is_some() && msg.get("id").is_some() {
                self.send(&json!({"jsonrpc":"2.0", "id":msg["id"],
                    "error":{"code":-32601, "message":"Client method not supported"}}))?;
            }
        }
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn mcp(args: &[String]) -> Result<()> {
    let mut server = Mcp::start(args)?;
    let info = server.call(
        "initialize",
        json!({"protocolVersion":"2025-06-18",
        "capabilities":{}, "clientInfo":{"name":"simple-harness", "version":"0.1"}}),
    )?;
    println!("Connected: {}", serde_json::to_string_pretty(&info)?);
    server.send(&json!({"jsonrpc":"2.0", "method":"notifications/initialized"}))?;
    let mut cursor: Option<String> = None;
    loop {
        let params = cursor.as_ref().map_or(json!({}), |c| json!({"cursor":c}));
        let page = server.call("tools/list", params)?;
        println!("{}", serde_json::to_string_pretty(&page)?);
        cursor = page["nextCursor"].as_str().map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    println!("Enter a tool name, then JSON object arguments. /quit exits.");
    while let Some(name) = prompt("tool> ")? {
        if name.is_empty() || name == "/quit" {
            break;
        }
        let Some(args) = prompt("arguments> ")? else {
            break;
        };
        let args: Value = match serde_json::from_str(&args) {
            Ok(Value::Object(map)) => Value::Object(map),
            _ => {
                eprintln!("Arguments must be a JSON object");
                continue;
            }
        };
        match server.call("tools/call", json!({"name":name, "arguments":args})) {
            Ok(result) => println!("{}", serde_json::to_string_pretty(&result)?),
            Err(e) => eprintln!("Error: {e}"),
        }
    }
    Ok(())
}

const USAGE: &str = "Usage:\n  agent-agnostic-harness chat <echo|openai|anthropic|codex|claude> [model]\n  agent-agnostic-harness a2a <json-rpc-url> <message...>\n  agent-agnostic-harness mcp <server-command> [args...]";

fn run() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.as_slice() {
        [cmd, provider] if cmd == "chat" => chat(provider, None),
        [cmd, provider, model] if cmd == "chat" => chat(provider, Some(model)),
        [cmd, url, message @ ..] if cmd == "a2a" && !message.is_empty() => {
            a2a(url, &message.join(" "))
        }
        [cmd, server @ ..] if cmd == "mcp" && !server.is_empty() => mcp(server),
        [cmd] if cmd == "help" || cmd == "--help" => {
            println!("{USAGE}");
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("Error: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_policy() {
        assert!(validate_url("https://example.org/rpc").is_ok());
        assert!(validate_url("http://127.0.0.1:8000/rpc").is_ok());
        assert!(validate_url("http://example.org/rpc").is_err());
        assert!(validate_url("https://user:pass@example.org/rpc").is_err());
    }

    #[test]
    fn a2a_message_shape() {
        let payload = a2a_payload("hello", "request-1");
        assert_eq!(payload["method"], "message/send");
        assert_eq!(payload["id"], "request-1");
        assert_eq!(payload["params"]["message"]["parts"][0]["text"], "hello");
        assert!(
            Uuid::parse_str(payload["params"]["message"]["messageId"].as_str().unwrap()).is_ok()
        );
    }

    #[test]
    fn echo_reply() {
        let messages = vec![json!({"role":"user", "content":"hello"})];
        assert_eq!(
            chat_reply(&client().unwrap(), "echo", None, &messages).unwrap(),
            "hello"
        );
    }
}
