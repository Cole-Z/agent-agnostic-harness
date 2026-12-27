# Agent-agnostic harness

Run an individual agent, connect providers over A2A, or delegate one goal to a team. The Rust CLI includes an interactive terminal, a scriptable line interface, and an MCP client that asks before calling a tool.

![The release review waiting for permission to read a fictional canary report](docs/terminal.png)

[Watch the 25-second walkthrough](docs/demo.mp4) · [Configuration and protocol guide](docs/guide.md) · [Verification](docs/testing.md)

## Try it locally

Run these commands in the project directory with a current stable Rust toolchain. Cargo downloads dependencies on the first build. The `./harness` launcher works on macOS and Linux. You can replace it with `cargo run --locked --`.

```sh
./harness demo
```

Press **Y** to read the local fixture. The metrics and test agents report to the release lead. Type `/demo 2.4.0` to review a regression, or run `/demo` and press **N** to see the result when evidence is withheld.

| Release | Permission | Expected decision |
| --- | --- | --- |
| 2.4.1 | Allow | SHIP. The canary is within limits and all 128 checks pass. |
| 2.4.0 | Allow | HOLD. Error rate and latency exceed limits, and two checks fail. |
| Either | Decline | HOLD. The lead reports missing canary evidence. |

The three demo agents are deterministic Rust programs. Their release data is fictional. Discovery, A2A 0.3 and 1.0 requests, task continuation, MCP stdio and permission checks all run locally. No AI account is needed.

## Use real agents

```sh
./harness agents doctor
./harness chat grok
./harness chat agy
./harness chat opencode
./harness chat codex
```

Each CLI uses its own sign-in. The doctor checks for executables and environment variables without submitting prompts. Run `./harness` alone for an offline echo session.

### Run a three-provider review

```sh
./harness --config examples/team.toml
```

In the terminal, enter `/run review How should we handle a tool request that times out?` Then use `/trace` to inspect the handoffs. For a single scripted run, use the following command.

```sh
./harness --config examples/team.toml run --workflow review --trace \
  "How should we handle a tool request that times out?"
```

```text
                 ┌─ planner    Grok       A2A 1.0 ─┐
Your goal ───────┤                                 ├─ editor   AGY   A2A 1.0 ── answer
                 └─ reviewer   OpenCode   A2A 0.3 ─┘
```

[The review configuration](examples/team.toml) opens temporary bearer-protected loopback servers. Grok and OpenCode get the goal in parallel. AGY receives the goal and both answers. The harness stops the servers when each step ends. This sends text to the selected providers and may use paid quota.

For an offline workflow using two ordinary executables, try `./harness --config examples/local.toml run -w compare "Hello"`.

## Terminal controls

| Action | Control |
| --- | --- |
| Choose an agent or change models | Ctrl+G, `/agents` or `/use AGENT [MODEL]` |
| Browse and complete commands | `/`, arrows, Tab, Enter |
| Compose multiline input | Ctrl+J, Alt+Enter or bracketed paste |
| Edit the current line | Ctrl+A, Ctrl+E, Ctrl+W, Ctrl+U |
| Recall a prompt or scroll results | Up/Down or Page Up/Page Down and the mouse wheel |
| See workflows, tools or the last timeline | `/workflows`, `/tools`, `/trace` |
| Allow a tool once or decline | Y to allow. N, Enter or Esc to decline. |
| Start or resume saved history | `/session NAME` |
| Clear local context and detach history | `/clear` |
| Stop waiting or exit | Esc during a run, `/quit` to exit |
| Send a literal leading slash | `//example` |

## Connect two terminals

Start an echo agent in the first terminal.

```sh
./harness serve echo --port 8001
```

Use the second terminal to inspect its Agent Card, open a conversation, or stream task events.

```sh
./harness a2a discover http://127.0.0.1:8001/
./harness a2a chat http://127.0.0.1:8001/
./harness a2a stream http://127.0.0.1:8001/ "Hello" --protocol 1.0
```

See [the guide](docs/guide.md) for serving signed-in providers, writing a TOML registry, requesting tools and managing tasks.

## Scripts and history

```sh
./harness demo --plain --approve
./harness demo --json --approve --session release-check
./harness sessions replay release-check
./harness run -a echo --json "Hello"
printf 'Hello\n/quit\n' | ./harness chat echo
```

Sessions stay in memory unless you choose a name. Saved prompts, answers and events are **plain text in SQLite**. Tool arguments and results may be sensitive. Use trusted configuration files and servers. Provider CLIs manage their own storage, permissions and credentials independently.

## Build and verify

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```

The optimized executable is `target/release/agent-agnostic-harness`. Tests use local processes and loopback sockets. None of the default tests contacts a live model.

To build a native ZIP with the executable, examples and walkthrough, run `./scripts/package.sh` on macOS or Linux with `zip` installed. The archive appears in `target/dist/`.
