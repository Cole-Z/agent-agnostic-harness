# Agent-agnostic harness

A small Rust CLI with separate chat, A2A and MCP clients. No secrets are stored by the harness. Chat history lives in memory for the session.

## Build and test

Requires Rust and Cargo. From this folder:

```sh
cargo test
cargo run -- help
cargo run -- chat echo
```

Type a message, then `/quit` to exit or `/clear` to reset history. The echo provider works without an account.

## Chat providers

`cargo run -- chat openai MODEL` uses the OpenAI Chat Completions API and `OPENAI_API_KEY`. `cargo run -- chat anthropic MODEL` uses the Anthropic Messages API and `ANTHROPIC_API_KEY`. Set the appropriate variable in your own shell; do not commit keys. Choose an available model for your account. Each turn sends the in-memory conversation to the selected provider.

`cargo run -- chat codex` and `cargo run -- chat claude` are optional bridges to the installed official CLIs. Sign in through each vendor's own CLI first, following its documentation. The harness invokes Codex in read-only sandbox mode and Claude with tools disabled; it does not implement OAuth, read token files, or transfer credentials between providers. CLI flags and account availability may change. These bridges are separate from API keys and were not exercised with an account.

## Agent-to-agent

`cargo run -- a2a https://agent.example/rpc "Hello"` sends one A2A 0.3 JSON-RPC `message/send` text message to the specified endpoint and prints the raw result. Use the agent's advertised JSON-RPC URL. The client accepts HTTPS or loopback HTTP only and does not follow redirects. It does not discover cards, authenticate, stream, poll tasks, or resume contexts. A task result is not necessarily a completed answer.

## MCP

`cargo run -- mcp SERVER_COMMAND ARG...` launches a local stdio MCP server, initializes it, lists tools (including pages), and lets you explicitly call a tool with JSON object arguments. `/quit` exits. Only start servers you trust: they inherit your environment and run as your user. Server-initiated client requests are not supported. This is a manual tool client, not automatic tool use by the chat model. Remote HTTP/SSE transports and OAuth are not implemented.

## Scope

This is a starter, not a complete A2A or MCP implementation. It has no persistence, retries, streaming, provider-agnostic tool orchestration or built-in credential management. API and CLI integrations require the user's own access and network connection. Review the target and content before sending; tool calls can have side effects.

Protocol references: https://a2a-protocol.org/ and https://modelcontextprotocol.io/
