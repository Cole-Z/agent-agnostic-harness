use super::*;
use agent_agnostic_harness::{config::Config, runtime::Runtime};
use clap::Parser;
use ratatui::backend::TestBackend;

fn shell() -> Shell {
    let runtime = Runtime::new(Config::default()).unwrap();
    let spec = runtime.config.resolve("echo", None).unwrap();
    Shell::new(runtime, "echo".into(), spec, None).unwrap()
}
fn render(app: &mut App<'_>, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|f| view::draw(f, app)).unwrap();
    terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect()
}
#[test]
fn handles_resizes_and_slash_menu() {
    let mut shell = shell();
    let cli = Cli::parse_from(["harness"]);
    let mut app = App::new(&mut shell, &cli);
    assert!(render(&mut app, 88, 27).contains("/agents"));
    app.set("/use ");
    assert!(render(&mut app, 80, 24).contains("opencode"));
    app.set("Hello 界");
    app.add(Kind::Agent, "agent", "Test\n# Header\n**bold**".repeat(6));
    for (width, height) in [(120, 38), (88, 26), (40, 14), (29, 10), (18, 5)] {
        let display = render(&mut app, width, height);
        assert!(display.contains("Hello") || display.contains("Enlarge"));
    }
}
#[test]
fn approvals_never_accept_paste_or_enter() {
    let mut shell = shell();
    let cli = Cli::parse_from(["harness"]);
    let mut app = App::new(&mut shell, &cli);
    let (tx, mut rx) = oneshot::channel();
    app.approvals.push_back(Approval {
        agent: "agent".into(),
        tool: "one.read".into(),
        args: "{}".into(),
        answer: tx,
        review: view::Review::default(),
    });
    assert!(render(&mut app, 44, 16).contains("one.read"));
    app.input(Input::Paste("y".into())).unwrap();
    assert!(rx.try_recv().is_err());
    app.input(Input::Key(KeyEvent::new(Key::Enter, Mod::NONE)))
        .unwrap();
    assert!(!rx.try_recv().unwrap());
}
fn key(app: &mut App<'_>, code: Key, modifiers: Mod) {
    app.input(Input::Key(KeyEvent::new(code, modifiers)))
        .unwrap();
}

fn request(app: &mut App<'_>, agent: &str, args: serde_json::Value) -> oneshot::Receiver<bool> {
    let (answer, receiver) = oneshot::channel();
    app.receive(Update::Approval {
        agent: agent.into(),
        tool: "server.read".into(),
        args,
        answer,
    });
    receiver
}

#[test]
fn approvals_are_per_request_and_require_a_visible_decision() {
    let mut shell = shell();
    let cli = Cli::parse_from(["harness"]);
    let mut app = App::new(&mut shell, &cli);
    let mut first = request(
        &mut app,
        "first",
        serde_json::json!({"data": "abc  ".repeat(150)}),
    );
    let mut second = request(&mut app, "second", serde_json::json!({"value": 2}));
    let yes = Key::Char('y');
    key(&mut app, yes, Mod::NONE);
    assert!(first.try_recv().is_err());
    let display = render(&mut app, 38, 14);
    assert!(display.contains("first") && display.contains("Review"));
    assert!(!display.contains("Allow once"));
    key(&mut app, yes, Mod::NONE);
    assert!(first.try_recv().is_err());
    key(&mut app, Key::End, Mod::NONE);
    assert!(render(&mut app, 38, 14).contains("Allow once"));
    key(&mut app, yes, Mod::NONE);
    assert!(first.try_recv().unwrap());
    key(&mut app, yes, Mod::NONE);
    assert!(second.try_recv().is_err());
    assert!(render(&mut app, 60, 16).contains("second"));
    assert!(render(&mut app, 26, 9).contains("Enlarge"));
    key(&mut app, yes, Mod::NONE);
    assert!(second.try_recv().is_err());
    assert!(render(&mut app, 60, 16).contains("second"));
    app.input(Input::Key(KeyEvent::new_with_kind(
        yes,
        Mod::NONE,
        KeyEventKind::Repeat,
    )))
    .unwrap();
    key(&mut app, yes, Mod::ALT);
    assert!(second.try_recv().is_err());
    key(&mut app, Key::Esc, Mod::NONE);
    assert!(!second.try_recv().unwrap());
}

#[test]
fn picker_preserves_cursor_and_forgets_history_only_on_switch() {
    let mut shell = shell();
    shell
        .runtime
        .config
        .agents
        .insert("local".into(), shell.spec.clone());
    let cli = Cli::parse_from(["harness"]);
    let mut app = App::new(&mut shell, &cli);
    app.editor.remember("private");
    app.set("drft");
    key(&mut app, Key::Left, Mod::NONE);
    key(&mut app, Key::Left, Mod::NONE);
    key(&mut app, Key::Char('g'), Mod::CONTROL);
    app.insert("antigravity");
    assert_eq!(app.choices()[0].0, "agy");
    key(&mut app, Key::Esc, Mod::NONE);
    key(&mut app, Key::Char('a'), Mod::NONE);
    assert_eq!(app.editor.text, "draft");
    app.editor.recall(true);
    assert_eq!(app.editor.text, "private");
    app.editor.recall(false);
    key(&mut app, Key::Char('g'), Mod::CONTROL);
    app.insert("local");
    key(&mut app, Key::Enter, Mod::NONE);
    assert_eq!(app.shell.name, "local");
    assert!(app.job.is_none());
    app.editor.recall(true);
    assert_eq!(app.editor.text, "draft");
    app.insert("!");
    assert_eq!(app.editor.text, "dra!ft");
}

#[test]
fn agent_order_and_explicit_model_entry_do_not_start_a_run() {
    let mut shell = shell();
    let cli = Cli::parse_from(["harness"]);
    let mut app = App::new(&mut shell, &cli);
    app.set("/agents");
    app.submit().unwrap();
    let choices = app.choices();
    let first: Vec<&str> = choices
        .iter()
        .take(3)
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(first, ["grok", "agy", "codex"]);
    app.insert("echo");
    assert!(!render(&mut app, 80, 20).contains("Tab model"));
    key(&mut app, Key::Tab, Mod::NONE);
    assert_eq!(app.editor.text, "echo");
    key(&mut app, Key::Char('u'), Mod::CONTROL);
    app.insert("ollama");
    app.submit().unwrap();
    assert!(render(&mut app, 80, 20).contains("Enter a model name"));
    assert_eq!(app.shell.name, "echo");
    app.insert("sample:local");
    app.submit().unwrap();
    assert_eq!(app.shell.spec.model.as_deref(), Some("sample:local"));
    assert!(app.editor.text.is_empty());
    assert!(app.job.is_none());
}

#[test]
fn restored_prompts_cannot_become_commands_or_follow_clear() {
    let mut shell = shell();
    shell.conversation.push(Role::User, "/quit".into());
    shell.conversation.push(Role::Assistant, "literal".into());
    shell.conversation.push(Role::User, "  /clear".into());
    shell.conversation.push(Role::Assistant, "indented".into());
    let cli = Cli::parse_from(["harness"]);
    let mut app = App::new(&mut shell, &cli);
    app.editor.recall(true);
    assert_eq!(app.editor.text, "  //clear");
    app.editor.recall(true);
    assert_eq!(app.editor.text, "//quit");
    app.set("  /tools");
    app.submit().unwrap();
    assert!(render(&mut app, 80, 20).contains("MCP tools"));
    assert!(app.job.is_none());
    key(&mut app, Key::Esc, Mod::NONE);
    app.set("/c");
    app.submit().unwrap();
    assert_eq!(app.editor.text, "/clear");
    assert_eq!(app.entries.len(), 4);
    app.submit().unwrap();
    assert!(app.entries.is_empty());
    app.editor.recall(true);
    assert!(app.editor.text.is_empty());
    assert!(app.shell.conversation.messages.is_empty());
}

#[test]
fn failed_commands_remain_editable_and_paste_is_atomic() {
    let mut shell = shell();
    let cli = Cli::parse_from(["harness"]);
    let mut app = App::new(&mut shell, &cli);
    app.set("/demo typo");
    assert!(app.submit().is_err());
    assert_eq!(app.editor.text, "/demo typo");
    app.set("draft");
    app.input(Input::Paste("界".repeat(30000))).unwrap();
    assert_eq!(app.editor.text, "draft");
    assert!(render(&mut app, 38, 14).contains("64 KiB"));
    assert!(app.job.is_none());
}

#[test]
fn event_details_are_opt_in_and_panels_do_not_pollute_scrollback() {
    let mut shell = shell();
    let cli = Cli::parse_from(["harness"]);
    let mut app = App::new(&mut shell, &cli);
    app.add(Kind::Agent, "echo", "conversation");
    for (kind, detail) in [
        ("started", "echo"),
        ("tool_result", "canary.read · raw payload"),
    ] {
        app.events.push(Event {
            ms: 1,
            agent: "echo".into(),
            kind: kind.into(),
            detail: detail.into(),
        });
    }
    app.events[1].detail.push_str(&" more".repeat(200));
    app.set("/trace");
    app.submit().unwrap();
    let display = render(&mut app, 80, 24);
    assert!(display.contains("canary.read") && !display.contains("raw payload"));
    key(&mut app, Key::End, Mod::NONE);
    key(&mut app, Key::Enter, Mod::NONE);
    assert!(render(&mut app, 38, 14).contains("raw payload"));
    // All three keys may arrive before another draw. The detail has many
    // more scroll positions than the two events in its parent list.
    key(&mut app, Key::Esc, Mod::NONE);
    key(&mut app, Key::End, Mod::NONE);
    key(&mut app, Key::Enter, Mod::NONE);
    assert!(render(&mut app, 38, 14).contains("raw payload"));
    key(&mut app, Key::Esc, Mod::NONE);
    assert!(render(&mut app, 80, 24).contains("2/2"));
    key(&mut app, Key::Esc, Mod::NONE);
    assert!(render(&mut app, 80, 24).contains("conversation"));
    for cmd in ["/help", "/tools", "/workflows"] {
        app.set(cmd);
        app.submit().unwrap();
        render(&mut app, 29, 10);
        key(&mut app, Key::End, Mod::NONE);
        render(&mut app, 120, 40);
        key(&mut app, Key::Char('x'), Mod::NONE);
        assert!(app.panel.is_none());
        assert_eq!(app.editor.text, "x");
    }
    assert_eq!(app.entries.len(), 1);
}

#[test]
fn resizing_and_scrolling_keep_draft_and_code_intact() {
    let mut shell = shell();
    let cli = Cli::parse_from(["harness"]);
    let mut app = App::new(&mut shell, &cli);
    app.add(Kind::Agent, "echo", "first line\n".repeat(20));
    app.add(
        Kind::Agent,
        "echo",
        "~~~sh\n# comment\n  cmd **/lib.rs\n~~~\n2 ** 3",
    );
    app.set("draft");
    let screen = render(&mut app, 38, 14);
    assert!(screen.contains("# comment"));
    assert!(screen.contains("cmd **/lib.rs") && screen.contains("2 ** 3"));
    key(&mut app, Key::PageUp, Mod::NONE);
    assert!(render(&mut app, 38, 14).contains("Esc latest"));
    key(&mut app, Key::Esc, Mod::NONE);
    assert_eq!(app.scroll, 0);
    assert_eq!(app.editor.text, "draft");
    for (width, height) in [(29, 10), (30, 11), (40, 18), (42, 19), (80, 22), (140, 50)] {
        app.toggle_picker();
        key(&mut app, Key::Up, Mod::NONE);
        assert!(render(&mut app, width, height).contains("ollama"));
        key(&mut app, Key::Esc, Mod::NONE);
        assert!(render(&mut app, width, height).contains("draft"));
    }
}

#[tokio::test]
async fn fast_job_drains_events_and_preserves_indentation() {
    let mut shell = shell();
    let cli = Cli::parse_from(["harness"]);
    let mut app = App::new(&mut shell, &cli);
    app.input(Input::Paste(
        "  fn example() {\r\n    work();\r\n  }".into(),
    ))
    .unwrap();
    app.submit().unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while app.job.is_some() {
            let update = Job::next(&mut app.job).await;
            app.update(update).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        app.events
            .iter()
            .map(|e| e.kind.as_str())
            .collect::<Vec<_>>(),
        ["started", "finished"]
    );
    assert_eq!(
        app.entries.back().unwrap().text,
        "  fn example() {\n    work();\n  }"
    );
    app.set("/clear");
    app.submit().unwrap();
    assert!(app.events.is_empty());
}
