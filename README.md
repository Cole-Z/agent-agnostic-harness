# Agent-Agnostic Harness

Chat with one agent or run a team from a single Rust terminal. Connect providers over A2A and review each MCP tool call before it runs.

Run `./harness` to try offline Echo. Press **Ctrl+G**, type part of an agent name and press **Enter** to select it. Your draft stays editable until you send it. [Quick start](#quick-start) · [Keyboard controls](#terminal-controls)

![The release review waiting for permission to read a fictional canary report](docs/terminal.png)

[Watch the 25-second walkthrough](docs/demo.mp4) · [Runtime & Protocol Guide](docs/guide.md) · [Verification & Interop](docs/testing.md) · [Examples](examples/)

[![Version](https://img.shields.io/badge/version-0.2.0-blue)](Cargo.toml)
[![Rust](https://img.shields.io/badge/rust-stable-orange)](https://www.rust-lang.org/)
[![A2A](https://img.shields.io/badge/A2A-0.3%20%26%201.0-0ea5e9)](https://a2a-protocol.org/)
[![MCP](https://img.shields.io/badge/MCP-stdio-10b981)](https://modelcontextprotocol.io/)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)

---

## Why this exists

Most agent frameworks lock you into one vendor SDK, hide delegation inside opaque prompts, or auto-execute tools without asking. **Agent-agnostic harness** stays small, explicit, and local:

- **Swap providers freely** — talk to signed-in CLI agents, HTTP model APIs, Ollama, arbitrary local executables, or remote A2A servers through one interface.
- **Keep delegation explicit** — only an operator-defined TOML workflow can chain or parallelize agents. There is no hidden autonomous fan-out.
- **Keep tools human-gated** — agents see only allowlisted MCP tool schemas and cannot run a call until you approve that exact invocation (`Y` / `N`).
- **Stay scriptable and auditable** — switch seamlessly between a keyboard-driven terminal workspace, plain text, NDJSON streams, and replayable SQLite timelines.

## Who it's for

| Audience | How it helps |
| --- | --- |
| **Developers using multiple AI CLIs** | Switch between Grok, Google Antigravity (`agy`), Codex and other installed CLIs with the same controls. Each CLI uses its existing sign-in. |
| **Multi-agent workflow builders** | Fan out independent goals across heterogeneous models in parallel, feed labeled JSON outputs to a synthesizer stage, and inspect every handoff with `/trace`. |
| **A2A & MCP protocol engineers** | Test interoperability across **A2A 0.3 and 1.0** (discover, send, stream SSE, continue tasks, cancel, list) and connect to **MCP stdio** servers without writing boilerplate clients. |
| **Security-conscious operators & CI users** | Run default-deny permission checks, loopback-only bearer-protected servers, exact `--allow-tool` grants, strict payload/time bounds, and machine-readable `--json` output. |
| **Anyone evaluating multi-agent patterns** | Run `./harness demo` offline with zero AI accounts or API keys to see A2A 0.3/1.0, MCP stdio, permission approval/denial, and tracing in action. |

---

## Features

- **Interactive terminal UI (TUI)** — built with `ratatui` + `crossterm`: slash-command menu with completion, agent/model picker (`Ctrl+G`), multiline editor with bracketed paste, prompt history, scrollable output, mouse wheel support, live workflow progress, and inline MCP permission prompts.
- **Scriptable CLI & NDJSON mode** — automatic fallback to plain mode when redirected or with `--plain`, `NO_COLOR`, or `TERM=dumb`; structured JSON / NDJSON output with `--json` and plain-mode timelines via `--trace`.
- **11 provider targets out of the box** — vendor CLIs (`grok`, `agy`, `opencode`, `codex`, `claude`), HTTP APIs (`openai`, `anthropic`, `ollama`), remote `a2a` endpoints, trusted stdin/stdout `command` executables, and an offline `echo` target.
- **Explicit staged workflows** — define sequential stages of parallel agents in TOML. Each stage receives the original goal plus the prior stage's outputs as labeled JSON. Set `via_a2a = true` to bridge local providers through temporary, bearer-protected loopback A2A servers using each agent's configured protocol version.
- **A2A 0.3 & 1.0 client and server** — inspect `/.well-known/agent-card.json`, send blocking or non-blocking messages, stream SSE task events, continue `input-required` tasks with server-issued context/task IDs, poll status, cancel jobs, and list tasks on A2A 1.0 servers.
- **MCP stdio client with per-call approval** — launch trusted local MCP servers over stdio, expose only allowlisted `server.tool` schemas, enforce exact allowlist matching and object arguments, and default to **decline** on `N`, `Enter`, `Esc`, or noninteractive runs.
- **Opt-in SQLite session history & offline replay** — conversations stay in memory unless you pass `--session NAME` or run `/session NAME`. Replay saved workflow timelines locally with `sessions replay` without contacting any provider.
- **Built-in zero-account demo** — three deterministic local Rust agents (`metrics`, `tests`, `lead`) run a realistic release-review workflow over real A2A 0.3/1.0 connections and MCP stdio against fictional canary data.
- **Bounded & defensive by default** — strict config validation (`deny_unknown_fields`), no implicit project config execution, loopback-only `serve`, bearer token requirement for non-`echo` hosted agents, disabled HTTP redirects, browser `Origin` and mismatched `Host` rejection, stripped terminal control codes, and hard size/time/concurrency caps.

---

## Supported providers

| Provider | Mode | Setup & notes |
| --- | --- | --- |
| `grok` | Vendor CLI | Existing Grok Build sign-in. Single-turn, empty built-in tool list, no subagents, no cross-session memory, web search disabled. |
| `agy` | Vendor CLI | Existing Google Antigravity sign-in. Uses streaming JSON over stdin in sandbox mode with slash-command expansion disabled. |
| `codex` | Vendor CLI | Existing Codex sign-in. Runs `codex exec` with an ephemeral, read-only sandbox. |
| `echo` | Local built-in | Repeats your input offline. The default without a registry. |
| `opencode` | Vendor CLI | Configured OpenCode provider. Standalone archived plan session with deny-all permissions (`provider/model` overrides). |
| `claude` | Vendor CLI | Existing Claude Code sign-in. Print mode with an empty tool list and session persistence disabled. |
| `openai` | HTTP API | Supply `--model` and set `OPENAI_API_KEY` (Chat Completions). |
| `anthropic` | HTTP API | Supply `--model` and set `ANTHROPIC_API_KEY` (Messages API, max 2,048 output tokens). |
| `ollama` | Local HTTP API | Supply an installed model. Defaults to `http://127.0.0.1:11434/api/chat` (overridable via `url`). |
| `a2a` | Remote protocol | Any configured A2A 0.3 or 1.0 endpoint (HTTPS or loopback HTTP), or direct `a2a chat URL`. |
| `command` | Local executable | Any trusted program reading a UTF-8 transcript from stdin and writing the reply to stdout — no Rust required. |

> Vendor CLI adapters run in a fresh temporary directory unless a registry entry sets `workspace`. See [docs/guide.md](docs/guide.md#choose-a-target) for full behavior and caveats.

---

## Quick start

Prerequisites: a current stable [Rust toolchain](https://rustup.rs/) (Cargo downloads dependencies on the first build). The `./harness` wrapper works on macOS and Linux; anywhere below you can substitute `cargo run --locked --`.

### 1. Try the offline demo (no accounts required)

```sh
./harness demo
```

Press **`Y`** to let the `metrics` agent read the local fictional canary report. The `metrics` and `tests` agents report to `lead` over real A2A 0.3/1.0 connections and MCP stdio. Try `/demo 2.4.0` to inspect a failing release, or press **`N`** to see how the lead handles missing evidence.

| Release | Permission | Expected decision |
| --- | --- | --- |
| `2.4.1` | Allow (`Y`) | **SHIP** — canary within limits and all 128 checks pass. |
| `2.4.0` | Allow (`Y`) | **HOLD** — error rate and latency exceed limits; two checks fail. |
| Either | Decline (`N`) | **HOLD** — lead reports missing canary evidence. |

### 2. Check and chat with real agents

```sh
./harness agents doctor      # checks executables & env vars without sending prompts
./harness chat grok
./harness chat agy
./harness chat codex
./harness chat opencode
```

The agent picker lists configured aliases first, followed by Grok, AGY and Codex. It checks your local `PATH` without running the CLIs. Use **Tab** to supply a model where supported. Switching starts a fresh conversation and detaches saved history. **Esc** returns to your original draft and cursor.

### 3. Run a three-provider review workflow

```sh
./harness --config examples/team.toml
```

In the terminal, run:

```text
/run review How should we handle a tool request that times out?
/trace
```

Or run it as a single scripted command:

```sh
./harness --config examples/team.toml run --workflow review --trace \
  "How should we handle a tool request that times out?"
```

```text
                 ┌─ planner    Grok       A2A 1.0 ─┐
Your goal ───────┤                                 ├─ editor   AGY   A2A 1.0 ── answer
                 └─ reviewer   OpenCode   A2A 0.3 ─┘
```

[examples/team.toml](examples/team.toml) starts temporary, bearer-protected loopback A2A servers for each local step and stops them when the step ends. *(This sends prompts to the configured providers and may use paid quota.)*

For an **offline** multi-agent workflow using ordinary Unix commands (`tr` and `cat`), try:

```sh
./harness --config examples/local.toml run -w compare "Hello"
```

---

## More workflows

### Connect two terminals over A2A

Terminal 1 — start a local echo agent:

```sh
./harness serve echo --port 8001
```

Terminal 2 — discover its Agent Card, chat, or stream events:

```sh
./harness a2a discover http://127.0.0.1:8001/
./harness a2a chat http://127.0.0.1:8001/
./harness a2a stream http://127.0.0.1:8001/ "Hello" --protocol 1.0
```

Other A2A subcommands: `send` (`--no-wait`, `--context`, `--task`), `status` (`--wait`), `cancel`, and `list` (A2A 1.0). Non-`echo` hosted agents require `--token-env VAR`.

### Connect an MCP stdio tool

Explore the bundled read-only canary fixture manually:

```sh
cargo build --locked
./harness mcp target/debug/agent-agnostic-harness demo-mcp
```

Enter `release_stats`, then `{"release":"2.4.1"}`, and `/quit` to exit.

For model-directed calls, run `./harness --config examples/tools.toml`. The `analyst` agent uses Grok. Switch to `codex-analyst` with `Ctrl+G` for Codex, or ask both in the same terminal with this command.

```text
/run compare What was the p95 for release 2.4.1?
```

Both providers receive the question and can use account quota. Each tool request needs its own approval. Check for `canary.release_stats` and `{"release":"2.4.1"}`. The local fixture reports **184 ms**. Use `/trace` to inspect the calls. See [the guide](docs/guide.md#mcp-tools-and-approvals) to connect your own MCP server.

### Scripted runs, JSON output & session replay

```sh
./harness demo --plain --approve
./harness demo --json --approve --session release-check
./harness sessions replay release-check
./harness run -a echo --json "Hello"
printf 'Hello\n/quit\n' | ./harness chat echo
```

Sessions are stored in `~/.local/share/agent-agnostic-harness/history.db` (override with `HARNESS_DB`). Inspect or delete them with `sessions list`, `sessions show NAME`, `sessions replay NAME`, and `sessions delete NAME --yes`.

---

## Terminal controls

| Action | Control |
| --- | --- |
| Choose an agent or model | `Ctrl+G`, `/agents`, or `/use AGENT [MODEL]` |
| Browse commands and shortcuts | `/`, `↑`/`↓`, `Tab` to complete, `Enter` to choose, `/help` for the full list |
| Send a message or add a line | `Enter` to send · `Ctrl+J`, `Alt+Enter`, or bracketed paste for multiple lines |
| Move within a draft | `↑`/`↓` across rows · `Ctrl+←`/`→` or `Alt+B`/`F` by word · `Ctrl+A`/`E` for line boundaries |
| Delete a word or clear the draft | `Ctrl+W` or `Ctrl+U` |
| Recall a prompt or restore the draft | `Ctrl+P`/`N` · `↑`/`↓` also work on a single row |
| Scroll the conversation | `PgUp`/`PgDn` or mouse wheel · `Ctrl+Home`/`End` to jump · `Esc` for latest |
| Inspect workflows, tools, or the last run | `/workflows`, `/tools`, `/trace` · `Enter` opens an event · `Esc` goes back |
| Review a tool call | `PgDn` or `↓` for long arguments · `Y` on the last page allows once · `N`, `Enter`, or `Esc` declines |
| Start or resume saved history | `/session NAME` |
| Clear local context and detach history | `/clear` |
| Stop a run or exit | `Ctrl+C` during a run · `Esc` also stops outside approvals · `/quit` to exit |
| Send a literal leading slash | `//example` |

---

## CLI overview

Global flags: `--config FILE` (or `HARNESS_CONFIG`), `--plain`, `--json`, `--session NAME`, `--allow-tool AGENT:SERVER.TOOL`, `--trace`.

| Command | Purpose |
| --- | --- |
| `chat [AGENT] [MODEL]` | Open the terminal workspace or chat over stdin. |
| `run -a AGENT \| -w WORKFLOW GOAL...` | Execute one turn or a configured multi-stage workflow. |
| `demo [--release 2.4.1\|2.4.0] [--approve]` | Run the offline three-agent release review fixture. |
| `agents [list \| inspect NAME \| doctor]` | Inspect configured agents, workflows, and local CLI availability. |
| `serve AGENT [-m MODEL] [-p PORT] [--token-env VAR]` | Expose a local provider over loopback A2A JSON-RPC. |
| `a2a [--protocol 0.3\|1.0] [--token-env VAR] ...` | `discover`, `send`, `stream`, `chat`, `status`, `cancel`, `list`. |
| `mcp [--env VAR] COMMAND [ARGS...]` | Interactively connect to a trusted local MCP stdio server. |
| `sessions [list \| show \| replay \| delete --yes]` | Manage and replay opt-in SQLite session history. |

---

## Configuration

Load a registry explicitly with `--config FILE` or `HARNESS_CONFIG`. No project config file is loaded implicitly. Ready-to-run templates live in [`examples/`](examples/):

- [`examples/team.toml`](examples/team.toml) — parallel Grok + OpenCode review synthesized by AGY over mixed A2A 0.3/1.0.
- [`examples/local.toml`](examples/local.toml) — offline two-command workflow (`tr` and `cat`) with no AI accounts.
- [`examples/remote.toml`](examples/remote.toml) — remote A2A endpoint paired with local `echo`.
- [`examples/tools.toml`](examples/tools.toml) — Grok or Codex with the read-only `canary.release_stats` fixture and an optional parallel comparison.

```toml
default_agent = "planner"

[agents.planner]
provider = "grok"
protocol = "1.0"
description = "Planning"
instructions = "Propose a plan in three steps."

[agents.peer]
provider = "a2a"
url = "http://127.0.0.1:8001/"
protocol = "0.3"

[workflows.plan]
stages = [["planner", "peer"], ["agy"]]
via_a2a = true
```

---

## Project layout

```text
src/
  main.rs, cli.rs        CLI parsing and command dispatch
  runtime.rs             Explicit workflow orchestration, A2A bridging, MCP tool loop
  config.rs              Strict TOML registry loading and validation
  agent.rs               Shared Agent, Conversation, Reply, and Thread types
  transport.rs           Bounded HTTP client (no redirects, HTTPS/loopback only)
  store.rs               Opt-in SQLite persistence (0600 on Unix)
  mcp.rs                 MCP stdio client and protocol handling
  demo.rs                Deterministic 3-agent release review & bundled demo-mcp server
  plain.rs, shell.rs     Plain/NDJSON interface and interactive loop helpers
  a2a/                   A2A 0.3 & 1.0 JSON-RPC client and Axum loopback server
  providers/             HTTP API providers and vendor CLI/command adapters
  tui/                   Ratatui terminal workspace, Unicode editor, and views
examples/                Sample TOML registries (team, local, remote, tools)
tests/                   Rust integration tests + optional Python SDK/PTY interop tests
docs/                    Runtime guide, verification notes, screenshot, walkthrough video
scripts/                 Native release bundle packager
```

---

## Security & trust model

- **Local-only server** — `serve` binds strictly to `127.0.0.1`, requires a bearer token for every provider except `echo`, rejects browser `Origin` headers and mismatched `Host` headers, and refuses to re-export remote `a2a` or tool-enabled agents.
- **Explicit permissions** — tool approvals apply per call, default to decline, and never auto-retry. `--allow-tool` grants apply only to the exact `AGENT:SERVER.TOOL` pair for one invocation.
- **Minimal child environments** — custom `command` and MCP processes clear the environment and pass only basic OS variables plus explicitly listed `env = ["NAME"]` entries. *(Vendor CLIs inherit your shell environment and manage their own credentials, logs, and billing.)*
- **Plain-text local storage** — saved SQLite history is created with mode `0600` on Unix, but prompts, replies, tool results, and usage metadata are stored **unencrypted**. Review traces and databases before sharing.
- **Trusted inputs only** — only load TOML configs, MCP servers, and executables you trust. The built-in A2A server is for local development, not multi-tenant or public exposure.

---

## Build, verify & package

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```

The release binary is written to `target/release/agent-agnostic-harness`. Default tests use local child processes and loopback sockets — no live model calls.

For optional Python interoperability checks against `a2a-sdk` (both 0.3 and 1.0), `mcp`, and a POSIX pseudo-terminal harness, see [docs/testing.md](docs/testing.md).

To build a native ZIP bundle with the release binary, examples, guide, and walkthrough video:

```sh
./scripts/package.sh   # outputs to target/dist/
```

---

## Current limits

- Workflow limits: 8 stages, 4 agents per stage, 16 total invocations, 10 minutes wall clock (180 s per vendor CLI call).
- MCP tool loop: at most 3 tool calls per turn; arguments are validated as JSON objects and exact allowlist matches (schema validation belongs to the MCP server).
- Hosted A2A server: tasks live in memory (8 concurrent jobs, 64 retained records). Push notifications, extended cards, file uploads, OAuth, and token-level streaming are not implemented.
- Request/response caps: 128 KiB inbound server requests, 2 MiB HTTP/SSE responses, 256 messages / 512 KiB per conversation.
- Live verification status: Grok, AGY, OpenCode, Codex, `examples/team.toml`, and `examples/tools.toml` were verified live; Claude, OpenAI API, Anthropic API, and Ollama currently have offline coverage only (see [docs/testing.md](docs/testing.md#live-checks-and-limits)).

---

## Documentation

- [Runtime & Protocol Guide](docs/guide.md) — provider details, TOML registry schema, A2A 0.3/1.0 usage, MCP approval flow, and persistence.
- [Verification & Interoperability](docs/testing.md) — Rust test suite, Python SDK interop scripts, and live check status.
- [Walkthrough video (25 s)](docs/demo.mp4) — silent recording of the local release-review demo.

---

## License

Licensed under the [MIT License](LICENSE). Third-party crates in `Cargo.lock` and external vendor CLIs remain under their own licenses and terms.
