//! A bounded, sequential MCP stdio transport. Untrusted output stays on the
//! protocol channel and server-initiated requests never get filesystem access.
use crate::{config::ServerSpec, transport::rpc_result, MAX_BYTES};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{collections::HashSet, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout},
    time::timeout,
};

pub struct Client {
    process: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next_id: u64,
    pub info: Value,
    pub tools: Vec<Value>,
}

impl Client {
    pub async fn connect(server: &ServerSpec) -> Result<Self> {
        let mut cmd = server.process();
        let mut process = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("Starting MCP server '{}'", server.command))?;
        let input = process.stdin.take().context("Missing MCP stdin")?;
        let output = BufReader::new(process.stdout.take().context("Missing MCP stdout")?);
        let mut client = Self {
            process,
            input,
            output,
            next_id: 0,
            info: Value::Null,
            tools: Vec::new(),
        };
        timeout(Duration::from_secs(60), client.initialize())
            .await
            .context("MCP initialization timed out")??;
        Ok(client)
    }

    async fn initialize(&mut self) -> Result<()> {
        self.info = self
            .call(
                "initialize",
                json!({
                    "protocolVersion":"2025-11-25","capabilities":{},
                    "clientInfo":{"name":"agent-agnostic-harness","version":crate::VERSION}
                }),
            )
            .await?;
        ensure!(
            matches!(
                self.info["protocolVersion"].as_str(),
                Some("2025-11-25" | "2025-06-18" | "2025-03-26" | "2024-11-05")
            ),
            "Unsupported MCP version {}",
            self.info["protocolVersion"]
        );
        ensure!(
            self.info["capabilities"]["tools"].is_object(),
            "MCP server did not advertise tools"
        );
        self.write(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await?;
        let mut seen = HashSet::new();
        let mut params = json!({});
        loop {
            let page = self.call("tools/list", params).await?;
            for tool in page["tools"]
                .as_array()
                .context("Invalid tools/list response")?
            {
                ensure!(
                    tool["name"].is_string() && tool["inputSchema"].is_object(),
                    "Invalid MCP tool definition"
                );
                ensure!(
                    !self.tools.iter().any(|t| t["name"] == tool["name"]),
                    "Duplicate tool name"
                );
                ensure!(self.tools.len() < 256, "More than 256 MCP tools");
                self.tools.push(tool.clone());
            }
            let Some(cursor) = page["nextCursor"].as_str().filter(|c| !c.is_empty()) else {
                break;
            };
            ensure!(
                seen.len() < 64 && seen.insert(cursor.to_owned()),
                "Repeated or excessive MCP pagination cursor"
            );
            params = json!({"cursor":cursor});
        }
        Ok(())
    }

    async fn write(&mut self, value: Value) -> Result<()> {
        let mut buffer = serde_json::to_vec(&value)?;
        ensure!(buffer.len() <= MAX_BYTES, "Request too large");
        buffer.push(b'\n');
        self.input.write_all(&buffer).await?;
        self.input.flush().await?;
        Ok(())
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.next_id += 1;
        let id = json!(self.next_id);
        timeout(Duration::from_secs(60),async{
            self.write(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})).await?;
            loop{
                let mut buf=Vec::new();
                let count=(&mut self.output).take(MAX_BYTES as u64+1).read_until(b'\n',&mut buf).await?;
                ensure!(count>0,"MCP process closed stdout during {method}");
                ensure!(count<=MAX_BYTES,"MCP message exceeds 2 MiB");
                let event:Value=serde_json::from_slice(&buf).context("Malformed MCP message")?;
                ensure!(event["jsonrpc"]=="2.0","Expected JSON-RPC 2.0");
                if let Some(method)=event["method"].as_str(){
                    if let Some(server_id)=event.get("id"){
                        let reply=if method=="ping"{json!({"jsonrpc":"2.0","id":server_id,"result":{}})}
                            else{json!({"jsonrpc":"2.0","id":server_id,"error":{"code":-32601,"message":"Client method not supported"}})};
                        self.write(reply).await?;
                    }
                    continue;
                }
                return rpc_result(event,&id);
            }
        }).await.with_context(||format!("MCP {method} timed out"))?
    }

    pub async fn invoke(&mut self, name: &str, args: Value) -> Result<Value> {
        ensure!(args.is_object(), "Arguments must be a JSON object");
        ensure!(
            self.tools.iter().any(|tool| tool["name"] == name),
            "Unknown MCP tool '{name}'"
        );
        self.call("tools/call", json!({"name":name,"arguments":args}))
            .await
    }

    pub async fn close(mut self) {
        drop(self.input);
        if timeout(Duration::from_millis(750), self.process.wait())
            .await
            .is_err()
        {
            let _ = self.process.kill().await;
        }
    }
}
