# Verification

## Rust checks

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo test --locked --release
```

After Cargo caches the dependencies, add `--offline`. Tests use temporary directories, local child processes and loopback sockets. On Unix, temporary executables check the Grok, AGY and Codex arguments, stdin and reply handling without starting real providers. Rust tests also cover conversation isolation, Unicode editing, terminal layout, request IDs, duplicate delivery, task continuation, streaming, cancellation, access checks, MCP negotiation, pagination, permission denial, workflow ordering and SQLite history.

## Optional SDK and terminal checks

These tests were run with Python 3.12 on macOS. They are separate from `cargo test`. Build the binary first. Each script accepts a path to another build as its last argument. The examples below use the debug executable.

```sh
cargo build --locked
uv venv --python 3.12 target/interop
uv pip install --python target/interop/bin/python \
  'a2a-sdk==1.4.1' 'mcp==1.30.0' 'uvicorn==0.58.0' 'pyte==0.8.2'
target/interop/bin/python tests/interop/sdk.py
target/interop/bin/python tests/interop/servers.py
target/interop/bin/python tests/interop/terminal.py
```

- `sdk.py` uses the Python SDKs to discover the Rust echo agent, exercise blocking and streaming calls, retrieve and list tasks, and run the bundled stdio tool.
- `servers.py` points Rust at an independent A2A JSON-RPC echo server and a FastMCP addition tool.
- `terminal.py` drives a real POSIX pseudo-terminal, including resizes below the 29×10 minimum. It checks draft and history isolation, multiline paste, missing executables, session conflicts, release decisions, event navigation, workflow cancellation and terminal recovery. Two local agents request permission together to verify that a burst of `y` keys cannot grant both calls.

### A2A 0.3 compatibility

Use a separate Python environment for the earlier SDK. The sample comes from the [official Hello World example at the tested revision](https://github.com/a2aproject/a2a-samples/tree/1cce9a59dc31945da9421155bb862549665b0125/samples/python/agents/helloworld). The test overrides the sample's default listener with an ephemeral loopback socket.

```sh
uv venv --python 3.12 target/interop03
uv pip install --python target/interop03/bin/python 'a2a-sdk==0.3.0' 'uvicorn==0.34.2'
git clone --filter=blob:none --no-checkout https://github.com/a2aproject/a2a-samples.git target/a2a-samples
git -C target/a2a-samples sparse-checkout set samples/python/agents/helloworld
git -C target/a2a-samples checkout --detach 1cce9a59dc31945da9421155bb862549665b0125
target/interop03/bin/python tests/interop/legacy.py target/a2a-samples/samples/python/agents/helloworld
```

This checks the SDK 0.3 client against Rust, then runs both Rust message forms against the official sample. The old Python client and Starlette integration may emit deprecation warnings.

## Live checks and limits

The following checks use real vendor accounts and may incur charges. They are deliberately excluded from the default test suite.

| Path | Previously observed with live accounts |
| --- | --- |
| Grok, AGY, OpenCode and Codex | Each returned text through its installed CLI. |
| `examples/team.toml` | Grok and OpenCode answered concurrently. AGY synthesized their outputs. Both direct and mixed-version A2A routes ran successfully. |
| `examples/tools.toml` | Grok requested the canary fixture. The approved result yielded the correct 184 ms p95 for 2.4.1. |
| Claude, OpenAI API, Anthropic API and Ollama | No live account or model verification. API decoding has offline coverage. |

The 25-second [walkthrough](demo.mp4) is a silent rendering of a 96×28 pseudo-terminal session with the release binary. It uses the deterministic local agents and fictional data. No provider credentials or private conversations appear in the recording.
