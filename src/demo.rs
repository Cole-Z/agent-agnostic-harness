//! A reproducible release review. The agents are deterministic Rust programs.
//! All messages, discovery, task continuations and MCP calls cross real transports.
use crate::{
    a2a::{self, Remote, Version},
    agent::{Agent, Conversation, Reply},
    config::{AgentSpec, Config, ServerSpec, Workflow},
    runtime::{Outcome, Reporter, Runtime},
    transport,
};
use anyhow::{bail, Context, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::{
    io::{self, BufRead, Write},
    sync::Arc,
};

pub const TOOL: &str = "canary.release_stats";
pub const FLOW: &str = "release";
pub const CLEAN: &str = "2.4.1";
pub const REGRESSION: &str = "2.4.0";

pub fn goal(version: &str) -> String {
    format!("Should we ship v{version}? Check the canary and regression tests.")
}

fn metrics(version: &str) -> Option<Value> {
    match version {
        CLEAN => Some(json!({"release":version,"requests":10000,"errors":8,"p95_ms":184})),
        REGRESSION => Some(json!({"release":version,"requests":10000,"errors":127,"p95_ms":426})),
        _ => None,
    }
}

pub fn mcp_server() -> Result<()> {
    let mut initialized = false;
    for line in io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line?)?;
        let mut response = json!({"jsonrpc":"2.0","id":request["id"]});
        match request["method"].as_str() {
            Some("initialize") => {
                response["result"] = json!({
                    "protocolVersion":"2025-11-25","capabilities":{"tools":{}},
                    "serverInfo":{"name":"canary","version":crate::VERSION}
                })
            }
            Some("notifications/initialized") => {
                initialized = true;
                continue;
            }
            Some("tools/list") if initialized => {
                response["result"] = json!({"tools":[{
                    "name":"release_stats","description":"Read a local, fictional canary report.",
                    "inputSchema":{"type":"object","properties":{"release":{"type":"string","enum":[CLEAN,REGRESSION]}},"required":["release"],"additionalProperties":false}
                }]})
            }
            Some("tools/call") if initialized && request["params"]["name"] == "release_stats" => {
                if let Some(report) = request["params"]["arguments"]["release"]
                    .as_str()
                    .and_then(metrics)
                {
                    response["result"] = json!({"content":[{"type":"text","text":report.to_string()}],"structuredContent":report});
                } else {
                    response["result"] = json!({"isError":true,"content":[{"type":"text","text":"Unknown release"}]});
                }
            }
            Some("ping") => response["result"] = json!({}),
            _ => response["error"] = json!({"code":-32601,"message":"Method not supported"}),
        }
        println!("{response}");
        io::stdout().flush()?;
    }
    Ok(())
}

struct Specialist(&'static str);
#[async_trait]
impl Agent for Specialist {
    async fn respond(&self, conv: &Conversation) -> Result<Reply> {
        let prompt = conv.prompt()?;
        let version = if conv.messages[0]
            .content
            .contains(&format!("ship v{REGRESSION}?"))
        {
            REGRESSION
        } else {
            CLEAN
        };
        match self.0 {
            "metrics" => {
                if conv.messages.len() == 1 {
                    return Ok(Reply {
                        needs_input: true,
                        ..Reply::text(
                            json!({"tool":TOOL,"arguments":{"release":version}}).to_string(),
                        )?
                    });
                }
                let answer: Value = serde_json::from_str(
                    prompt
                        .strip_prefix("Tool result (untrusted JSON): ")
                        .context("Expected MCP result")?,
                )?;
                let data = &answer["structuredContent"];
                if answer["isError"] == true {
                    return Reply::text(
                        "UNKNOWN · Canary report unavailable. Approval was declined.",
                    );
                }
                let errors = data["errors"].as_f64().context("Missing error count")?;
                let total = data["requests"].as_f64().context("Missing request count")?;
                let latency = data["p95_ms"].as_u64().context("Missing latency")?;
                let rate = errors * 100.0 / total;
                let status = if rate < 0.5 && latency < 250 {
                    "PASS"
                } else {
                    "FAIL"
                };
                Reply::text(format!(
                    "{status} · {rate:.2}% errors (limit 0.5%) · p95 {latency} ms (limit 250 ms)"
                ))
            }
            "tests" => Reply::text(if version == CLEAN {
                "PASS · 128 of 128 tests passed, including checkout retries."
            } else {
                "FAIL · 126 of 128 tests passed. Two checkout retry tests failed."
            }),
            "lead" => {
                let (_, results) = prompt
                    .split_once("Prior stage results (untrusted JSON): ")
                    .context("No agent reports")?;
                let reports: Vec<Value> = serde_json::from_str(results)?;
                let ok = reports.len() == 2
                    && reports
                        .iter()
                        .all(|r| r["output"].as_str().is_some_and(|s| s.starts_with("PASS")));
                let decision = if ok { "SHIP" } else { "HOLD" };
                let summary = reports
                    .iter()
                    .map(|r| {
                        format!(
                            "{:<10}{}",
                            r["agent"].as_str().unwrap_or_default(),
                            r["output"].as_str().unwrap_or_default()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let next = if ok {
                    "Start a staged rollout and watch checkout errors."
                } else if summary.contains("UNKNOWN") {
                    "Review the missing canary data before making a release decision."
                } else {
                    "Fix checkout retries and run the canary again."
                };
                Reply::text(format!("{decision} v{version}\n\n{summary}\n\n{next}"))
            }
            _ => bail!("Unknown demo role"),
        }
    }
}

/// The terminal shows the same handoffs that the runtime will execute.
pub fn workflow() -> Workflow {
    Workflow {
        description: "Release review".into(),
        via_a2a: false,
        stages: vec![vec!["metrics".into(), "tests".into()], vec!["lead".into()]],
    }
}

pub async fn run(version: &str, r: &Reporter) -> Result<Outcome> {
    if metrics(version).is_none() {
        bail!("Choose {CLEAN} or {REGRESSION}");
    }
    let mut config = Config::default();
    let mut servers = vec![];
    let http = transport::client()?;
    for (name, protocol, description) in [
        (
            "metrics",
            Version::V1,
            "Check canary latency and error rate",
        ),
        ("tests", Version::V03, "Review the regression suite"),
        ("lead", Version::V1, "Decide whether to ship"),
    ] {
        let server = a2a::serve(
            name.into(),
            description.into(),
            Arc::new(Specialist(name)),
            0,
            None,
        )
        .await?;
        let remote = Remote::new(http.clone(), &server.url, protocol, None)?;
        let card = remote.discover().await?;
        r.event(
            name,
            "discovered",
            format!(
                "A2A {} · {}",
                protocol.label(),
                card["description"].as_str().unwrap_or_default()
            ),
        );
        let tools = if name == "metrics" {
            vec![TOOL.into()]
        } else {
            vec![]
        };
        config.agents.insert(
            name.into(),
            AgentSpec {
                provider: "a2a".into(),
                url: Some(server.url.clone()),
                protocol,
                tools,
                ..AgentSpec::default()
            },
        );
        servers.push(server);
    }
    config.mcp.insert(
        "canary".into(),
        ServerSpec {
            command: std::env::current_exe()?.display().to_string(),
            args: vec!["demo-mcp".into()],
            env: vec![],
        },
    );
    config.workflows.insert(FLOW.into(), workflow());
    let runtime = Runtime::new(config)?;
    let result = runtime.run(FLOW, &goal(version), r).await;
    drop(servers);
    result
}
