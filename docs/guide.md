# Runtime guide

## Choose a target

`./harness` opens an in-memory echo chat. `./harness chat AGENT [MODEL]` changes the target. `./harness run --agent AGENT --model MODEL "goal"` sends a single turn. Omit `--model` for providers with a default. In the terminal, `/use AGENT [MODEL]` resets context and detaches any named session.

| Provider | Setup and behavior |
| --- | --- |
| `echo` | Returns the last input locally. |
| `grok` | Sign in with Grok Build. Uses single-turn mode, an empty built-in tool list, no subagents, no cross-session memory and disabled web search. |
| `agy` | Sign in with Antigravity. Uses [streaming JSON over stdin](https://antigravity.google/docs/cli/headless/), sandbox mode and disabled slash-command expansion. Reads the final public response. |
| `opencode` | Configure a provider in OpenCode. Uses a standalone, archived plan session with a deny-all permission setting. Model overrides use the CLI's `provider/model` syntax. |
| `codex` | Sign in with Codex. Runs `codex exec` with an ephemeral, read-only sandbox. |
| `claude` | Sign in with Claude Code. Uses print mode with an empty tool list and session persistence disabled. |
| `openai` | Supply a model and set `OPENAI_API_KEY` for Chat Completions. |
| `anthropic` | Supply a model and set `ANTHROPIC_API_KEY` for Messages. Each answer allows up to 2,048 output tokens. |
| `ollama` | Supply an installed model. Defaults to `http://127.0.0.1:11434/api/chat`. A registry entry can override the full API URL. |
| `a2a` | Register an endpoint or use `a2a chat URL` directly. |
| `command` | Register a trusted executable that reads a UTF-8 transcript from stdin and writes the reply to stdout. |

Vendor CLI adapters start in a fresh temporary directory unless a registry entry specifies `workspace`. Each turn sends a transcript, including earlier answers. Vendor CLIs inherit your shell environment and may have their own logs, permissions, integrations, caches and billing. An empty directory is not an OS security boundary. Use only accounts and workspaces you intend to expose.

## Register agents and workflows

Pass `--config FILE` or export `HARNESS_CONFIG`. No project configuration file is executed implicitly. Start with [team.toml](../examples/team.toml), [local.toml](../examples/local.toml), [remote.toml](../examples/remote.toml) or [tools.toml](../examples/tools.toml).

```toml
default_agent = "planner"

[agents.planner]
provider = "grok"
instructions = "Propose a plan in three steps."
description = "Planning"
protocol = "1.0"

[agents.peer]
provider = "a2a"
url = "http://127.0.0.1:8001/"
protocol = "0.3"

[workflows.plan]
stages = [["planner", "peer"], ["agy"]]
via_a2a = true
```

Each stage runs its agents concurrently. Every agent gets the goal and the immediately preceding stage's outputs as labeled JSON. A multi-agent final stage prints all answers in configured order. Workflows use fresh conversations and do not forward your open chat. An interrupted task that still needs input after tool handling stops the workflow. Use direct A2A chat for interactive follow-ups.

`via_a2a = true` starts a separate temporary, bearer-protected server for each local step, discovers its card, then submits work through the selected A2A version. A registered remote already uses its specified endpoint. Without this flag, local steps call their adapters directly.

Workflow limits are eight stages, four agents per stage, sixteen total invocations and ten minutes. A provider CLI is limited to 180 seconds. The workflow stops on a failed step. Remote work may continue after a local cancellation. The harness never retries a tool on its own.

### Add a command without writing Rust

```toml
[agents.upper]
provider = "command"
command = { command = "tr", args = ["a-z", "A-Z"] }
```

Use a name in `PATH` or an absolute executable path. Arguments are passed separately. The harness writes the transcript to stdin without shell interpolation. Use a fresh chat for filters that should see only the current input. Custom commands and MCP processes receive `PATH`, `HOME`, `USER`, `TMPDIR`, `LANG`, `SystemRoot` and `TEMP` when set. Add only necessary variable names through `env = ["NAME"]` in their process specification.

## Agent-to-agent communication

`serve` binds only to `127.0.0.1`. Use the printed address exactly. Set `--port 0` to let the OS pick an available port. The server rejects requests with a browser Origin or a mismatching Host. It accepts JSON-RPC at `/` and exposes `/.well-known/agent-card.json` publicly. Do not put secrets in names or descriptions.

Every provider except echo requires a bearer token when served. Generate a fresh token in the shell, start the server in the background, then use the same variable for the client.

```sh
export HARNESS_TOKEN="$(openssl rand -hex 32)"
cargo build --locked
target/debug/agent-agnostic-harness serve grok --port 8001 --token-env HARNESS_TOKEN &
server_pid=$!
# Wait for the listening address before sending.
./harness a2a send http://127.0.0.1:8001/ "Reply with one word" \
  --protocol 1.0 --token-env HARNESS_TOKEN
kill "$server_pid"
wait "$server_pid"
unset HARNESS_TOKEN
```

A token grants access to the provider and this process's tasks. Use a dedicated token and trusted local clients. The built-in server is for local use. It does not provide tenant isolation, OAuth or a public deployment configuration. Remote and tool-enabled registry entries cannot be re-exported with `serve`.

### Client examples

```sh
url=http://127.0.0.1:8001/
./harness a2a discover "$url"
./harness a2a "$url" "Legacy one-shot message"
./harness a2a send "$url" "Start a job" --no-wait
./harness a2a status "$url" TASK_ID --wait
./harness a2a send "$url" "Follow-up" --task TASK_ID --context CONTEXT_ID
./harness a2a cancel "$url" TASK_ID
./harness a2a list "$url" --protocol 1.0
./harness a2a stream "$url" "Show progress" --protocol 1.0
```

The default protocol is [A2A 0.3](https://a2a-protocol.org/v0.3.0/specification/). Pass `--protocol 1.0` for [A2A 1.0](https://a2a-protocol.org/latest/specification/) on every request to a 1.0 task. Discovery prints the card. Check the advertised JSON-RPC URL before sending. The harness accepts HTTPS and loopback HTTP, disables redirects and never silently switches to another card address.

`a2a chat` keeps the server-issued context ID and sends the task ID only when continuing a pending input request. A new turn after completion starts a new task. `send` and `status` preserve the underlying result, including artifacts. `stream` prints newline-delimited JSON events. A hosted provider currently emits task progress, a final text artifact and status. Individual model tokens are not streamed.

Hosted tasks live in memory. Each server allows eight concurrent jobs and retains up to 64 recent records, evicting completed work before open tasks. It does not implement push notifications, extended cards, file uploads or all optional protocol features. Request bodies are capped at 128 KiB. Client HTTP responses and event streams are capped at 2 MiB. Conversation input is capped at 256 messages and 512 KiB.

## MCP tools and approvals

To explore the bundled read-only [MCP stdio](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle) server manually, build the binary and run the following from the project root.

```sh
cargo build --locked
./harness mcp target/debug/agent-agnostic-harness demo-mcp
```

Enter `release_stats` and then `{"release":"2.4.1"}`. Enter `/quit` to disconnect. With a different trusted server use `./harness mcp SERVER_COMMAND [ARGS...]`. Put any harness options such as `--json` or `--env NAME` before the server command. Manual invocation is itself an explicit request to run the tool.

For model-directed calls, try `./harness --config examples/tools.toml` and ask `What was the p95 for release 2.4.1?` This uses your Grok account and a fictional local dataset.

1. Listing `tools = ["canary.release_stats"]` allows the harness to launch that server, initialize it and read the tool schema. Starting a server can itself have side effects.
2. The agent sees only its configured schemas. The tool protocol inside a text answer is a single JSON object such as `{"tool":"canary.release_stats","arguments":{"release":"2.4.1"}}`. It is a harness convention, independent of provider-native function calling.
3. The harness requires an exact allowlist match and object arguments. Review the tool and arguments before pressing Y. The result goes back to the selected agent. Declining prevents further tool calls in that turn.
4. Noninteractive and JSON runs decline by default. `--allow-tool analyst:canary.release_stats` pre-approves that exact agent and tool for the invocation. It does not limit argument values. `demo --approve` is scoped to the bundled fixture.

The harness allows at most three tool calls per turn. The MCP server validates its own argument schema. Client-side checks do not enforce arbitrary JSON Schema constraints. The harness approval mechanism applies only to MCP calls it dispatches. Configure native tools in each vendor's CLI separately.

## Persistence and logs

```sh
./harness chat grok --session notes
./harness sessions list
./harness sessions show notes
./harness sessions replay notes
./harness sessions delete notes --yes
```

Repeat the same chat command to resume. Session names are tied to the agent, provider, selected model and configured destination. `/session NAME` opens that saved session or starts a new one for subsequent turns. `/clear` and `/use` detach it. Run history remains on disk until explicitly removed. Reopening a remote session requires a server that still recognizes its context.

Storage defaults to `~/.local/share/agent-agnostic-harness/history.db`. Override it with `HARNESS_DB`. New database files use mode 0600 on Unix. The contents are unencrypted. Saved runs include successful prompts, replies and events, including tool results and any usage or cost reported by providers. `sessions replay` displays the timeline without making requests. Do not share traces or a database without reviewing their contents.

`--plain`, `NO_COLOR`, `TERM=dumb` or redirected input/output selects the line interface. `--json` emits structured results, with a separate JSON object for each chat turn or stream event. `--trace` sends plain-mode timelines to stderr. Raw A2A operations return protocol data. Check the returned task status for failure, cancellation or a request for input.
