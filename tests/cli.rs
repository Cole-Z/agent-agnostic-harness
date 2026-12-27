use serde_json::{json, Value};
use std::{
    io::Write,
    process::{Command, Output, Stdio},
};

const BIN: &str = env!("CARGO_BIN_EXE_agent-agnostic-harness");

fn command(args: &[&str]) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .env_remove("HARNESS_CONFIG")
        .env_remove("HARNESS_DB")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}
fn input(args: &[&str], text: &str) -> Output {
    let mut child = command(args).stdin(Stdio::piped()).spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}
fn stdout(output: &Output) -> String {
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout.clone()).unwrap()
}
fn json_output(args: &[&str]) -> Value {
    let output = command(args).output().unwrap();
    serde_json::from_str(&stdout(&output)).unwrap()
}

#[test]
fn line_chat_and_pipes() {
    let out = input(
        &["chat", "echo"],
        "apple\n/clear\npineapple\n/quit\nnever\n",
    );
    let text = stdout(&out);
    assert!(text.contains("agent> apple\n") && text.contains("agent> pineapple\n"));
    assert!(!text.contains("never") && !text.contains('\x1b'));
    assert_eq!(
        stdout(&command(&["run", "hello", "world"]).output().unwrap()),
        "hello world\n"
    );
    let turn = json_output(&["--json", "run", "-a", "echo", "hello"]);
    assert_eq!(turn["reply"]["text"], "hello");
    assert_eq!(turn["events"][1]["kind"], "finished");
}

#[test]
fn bad_invocations_fail_before_any_prompt() {
    for args in [
        vec!["chat", "typo"],
        vec!["chat", "openai"],
        vec!["chat", "ollama"],
        vec!["a2a", "http://example.org", "hello"],
        vec!["serve", "grok"],
        vec!["demo", "--release", "other"],
    ] {
        let result = command(&args).output().unwrap();
        assert!(!result.status.success(), "{args:?}");
        assert!(!result.stderr.is_empty());
    }
}

#[test]
fn session_binds_agent_and_persists_across_processes() {
    let dir = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        command(args)
            .env("HARNESS_DB", dir.path().join("store.db"))
            .output()
            .unwrap()
    };
    for prompt in ["first", "second"] {
        let output = run(&["run", "--session", "check", prompt]);
        assert_eq!(stdout(&output).trim(), prompt);
    }
    let sessions = run(&["sessions", "list", "--json"]);
    assert_eq!(
        serde_json::from_slice::<Value>(&sessions.stdout).unwrap()[0]["turns"],
        2
    );
    assert!(!run(&["chat", "grok", "--session", "check"])
        .status
        .success());
    assert!(stdout(&run(&["sessions", "show", "check"])).contains("second"));
    assert!(!run(&["sessions", "delete", "check"]).status.success());
    stdout(&run(&["sessions", "delete", "check", "--yes"]));
    assert_eq!(stdout(&run(&["sessions", "--json"])).trim(), "[]");
}

#[test]
fn deterministic_release_outcomes_and_permissions() {
    for (release, grant, decision, called) in [
        ("2.4.1", "metrics:canary.release_stats", "SHIP", true),
        ("2.4.0", "metrics:canary.release_stats", "HOLD", true),
        ("2.4.1", "other:canary.release_stats", "HOLD", false),
        ("2.4.1", "metrics:canary.*", "HOLD", false),
    ] {
        let result = json_output(&[
            "demo",
            "--json",
            "--release",
            release,
            "--allow-tool",
            grant,
        ]);
        let answer = result["reply"]["text"].as_str().unwrap();
        assert!(answer.starts_with(&format!("{decision} v{release}")));
        let events = result["events"].as_array().unwrap();
        let count = |kind: &str| events.iter().filter(|e| e["kind"] == kind).count();
        assert_eq!(count("discovered"), 3);
        assert_eq!(count("stage"), 2);
        assert_eq!(count("tool_result"), called as usize);
        assert_eq!(count("denied"), (!called) as usize);
        assert_eq!(answer.contains("UNKNOWN"), !called);
    }
}

#[test]
fn mcp_invokes_only_discovered_tools() {
    let out = input(
        &["--json", "mcp", BIN, "demo-mcp"],
        "release_stats\n{\"release\":\"2.4.1\"}\n/quit\n",
    );
    let data = stdout(&out)
        .lines()
        .map(|s| serde_json::from_str::<Value>(s).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(data[0]["tools"][0]["name"], "release_stats");
    assert_eq!(data[1]["structuredContent"]["p95_ms"], 184);
    let invalid = input(
        &["mcp", BIN, "demo-mcp"],
        "unknown\n{}\nrelease_stats\n[]\n/quit\n",
    );
    assert!(!invalid.status.success());
    let errors = String::from_utf8(invalid.stderr).unwrap();
    assert!(errors.contains("Unknown MCP tool") && errors.contains("JSON object"));
}

#[test]
fn registry_and_mixed_versions_work_without_accounts() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("test.toml");
    std::fs::write(
        &config,
        r#"
[agents.first]
provider="echo"
protocol="1.0"
[agents.second]
provider="echo"
protocol="0.3"
[workflows.pair]
via_a2a=true
stages=[["first","second"],["echo"]]
"#,
    )
    .unwrap();
    let result = json_output(&[
        "--config",
        config.to_str().unwrap(),
        "run",
        "--json",
        "-w",
        "pair",
        "hello",
    ]);
    let text = result["reply"]["text"].as_str().unwrap();
    assert!(text.contains("first") && text.contains("second") && text.contains("hello"));
    assert_eq!(
        result["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "discovered")
            .count(),
        3
    );
    let registry = json_output(&["--config", "examples/team.toml", "agents", "list", "--json"]);
    assert_eq!(
        registry["workflows"]["review"]["stages"][0],
        json!(["planner", "reviewer"])
    );
}

#[test]
fn configuration_rejects_mistakes_and_excessive_fanout() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.toml");
    for bad in [
        "[agents.typo]\nprovider='doesnotexist'",
        "[agents.oops]\nprovider='echo'\ntools=['unknown.method']",
        "[workflows.bad]\nstages=[['echo','echo','echo','echo','echo']]",
        "[agents.remote]\nprovider='a2a'\nurl='http://example.org'",
        "[workflows.empty]\nstages=[]",
        "misspelled=true",
    ] {
        std::fs::write(&path, bad).unwrap();
        assert!(!command(&["--config", path.to_str().unwrap(), "agents"])
            .status()
            .unwrap()
            .success());
    }
}

#[cfg(unix)]
#[test]
fn cli_adapter_uses_stdin_and_isolates_conversations() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("grok");
    std::fs::write(&exe, "#!/bin/sh\nprintf 'cwd=%s ' \"$PWD\"\n/bin/cat\n").unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut child = command(&["--json", "chat", "grok"])
        .env("PATH", dir.path())
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"hello\nagain\n/clear\nfresh\n/quit\n")
        .unwrap();
    let turns = stdout(&child.wait_with_output().unwrap())
        .lines()
        .map(|s| serde_json::from_str::<Value>(s).unwrap())
        .collect::<Vec<_>>();
    let text = |i: usize| turns[i]["reply"]["text"].as_str().unwrap();
    assert!(text(1).contains("User: hello"));
    assert!(text(1).contains("Assistant: cwd="));
    assert!(!text(2).contains("hello"));
    assert!(!text(0).contains(env!("CARGO_MANIFEST_DIR")));
}

#[cfg(unix)]
#[test]
fn custom_process_and_trace_replay() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("history.db");
    let out = command(&[
        "--config",
        "examples/local.toml",
        "--session",
        "script",
        "run",
        "a | b",
    ])
    .env("HARNESS_DB", &db)
    .output()
    .unwrap();
    assert_eq!(stdout(&out), "A | B\n");
    let replay = command(&["sessions", "replay", "script", "--json"])
        .env("HARNESS_DB", &db)
        .output()
        .unwrap();
    assert!(stdout(&replay).contains("started"));
    assert!(stdout(&replay).contains("finished"));
}

#[cfg(unix)]
#[test]
fn mcp_handles_ping_and_multiple_pages() {
    let script = r#"
set -eu
read -r init
echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}}}}'
read -r notification
read -r first
echo '{"jsonrpc":"2.0","id":33,"method":"ping"}'
read -r pong
case "$pong" in *result*) ;; *) exit 1;; esac
echo '{"jsonrpc":"2.0","id":2,"result":{"tools":[],"nextCursor":"two"}}'
read -r second
case "$second" in *two*) ;; *) exit 1;; esac
echo '{"jsonrpc":"2.0","id":3,"result":{"tools":[{"name":"test","inputSchema":{"type":"object"}}]}}'
read -r request
echo '{"jsonrpc":"2.0","id":4,"result":{"content":[{"type":"text","text":"second page"}]}}'
"#;
    let out = input(&["mcp", "/bin/sh", "-c", script], "test\n{}\n/quit\n");
    assert!(stdout(&out).contains("second page"));
}

#[cfg(unix)]
#[test]
fn mcp_repeated_cursor_fails_promptly() {
    let script = r#"
read -r init
echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}}}}'
read -r notification
read -r first
echo '{"jsonrpc":"2.0","id":2,"result":{"tools":[],"nextCursor":"two"}}'
read -r second
echo '{"jsonrpc":"2.0","id":3,"result":{"tools":[],"nextCursor":"two"}}'
"#;
    let out = input(&["mcp", "/bin/sh", "-c", script], "");
    assert!(!out.status.success());
    assert!(String::from_utf8(out.stderr)
        .unwrap()
        .contains("pagination cursor"));
}

#[cfg(unix)]
#[test]
fn agent_cannot_repeat_a_declined_tool_or_override_its_allowlist() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("agent.toml");
    for (tool, reason) in [
        ("canary.release_stats", "stopped after a declined"),
        ("canary.anything", "not allowed"),
    ] {
        let spec = format!(
            r#"
[agents.requester]
provider="command"
command={{command="printf", args=['%s','{{"tool":"{tool}","arguments":{{"release":"2.4.1"}}}}']}}
tools=["canary.release_stats"]
[mcp.canary]
command='{BIN}'
args=["demo-mcp"]
"#
        );
        std::fs::write(&path, spec).unwrap();
        let out = command(&[
            "--config",
            path.to_str().unwrap(),
            "--json",
            "run",
            "-a",
            "requester",
            "test",
        ])
        .output()
        .unwrap();
        assert!(!out.status.success());
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(error.contains(reason), "{error}");
    }
}
