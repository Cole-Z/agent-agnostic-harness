mod editor;
mod view;
use crate::{
    cli::Cli,
    plain::is_allowed,
    shell::{parse_workflow, Action, Shell},
};
use agent_agnostic_harness::{
    agent::Role,
    config::BUILTINS,
    demo, printable,
    runtime::{Event, Outcome, Reporter, Update, Updates},
};
use anyhow::{ensure, Context, Result};
use crossterm::{
    event::{
        DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event as Input, EventStream, KeyCode as Key, KeyEvent, KeyEventKind, KeyModifiers as Mod,
        MouseEventKind,
    },
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use editor::Editor;
use futures_util::StreamExt;
use ratatui::{backend::CrosstermBackend, Terminal};
use std::{
    collections::VecDeque,
    io,
    time::{Duration, Instant},
};
use tokio::{sync::oneshot, task::JoinHandle};

struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = execute!(
            io::stdout(),
            DisableMouseCapture,
            DisableBracketedPaste,
            LeaveAlternateScreen,
            crossterm::cursor::Show
        );
        let _ = disable_raw_mode();
    }
}

pub async fn run(shell: &mut Shell, cli: &Cli, initial: Option<Action>) -> Result<()> {
    enable_raw_mode()?;
    let _guard = Guard;
    execute!(
        io::stdout(),
        EnterAlternateScreen,
        EnableBracketedPaste,
        EnableMouseCapture
    )?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    terminal.clear()?;
    let mut app = App::new(shell, cli);
    if let Some(action) = initial {
        app.start(action);
    }
    let mut reader = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_millis(70));
    let mut redraw = true;
    while !app.exit {
        if redraw {
            terminal.draw(|frame| view::draw(frame, &mut app))?;
        }
        tokio::select! {
            item=reader.next()=>{
                let Some(input)=item else{break;};
                if let Err(err)=app.input(input?){app.error(&format!("{err:#}"));}
                redraw=true;
            },
            _=tick.tick()=>{
                redraw=app.job.is_some();
                app.update().await;
            },
            _=tokio::signal::ctrl_c()=>break,
        }
    }
    Ok(())
}

const COMMANDS: &[(&str, &str)] = &[
    ("/agents", "Choose a provider or named agent"),
    ("/demo", "Run a local A2A release review"),
    ("/use", "Switch agent and optional model"),
    ("/run", "Start a configured workflow"),
    ("/workflows", "Show configured stages"),
    ("/tools", "Show this agent’s allowed MCP tools"),
    ("/session", "Save or resume a named session"),
    ("/trace", "Inspect the last run’s events"),
    ("/clear", "Start fresh without deleting saved history"),
    ("/help", "Show commands and keyboard shortcuts"),
    ("/quit", "Close the workspace"),
];

struct Approval {
    agent: String,
    tool: String,
    args: String,
    answer: oneshot::Sender<bool>,
}
struct Job {
    handle: JoinHandle<Result<Outcome>>,
    updates: Updates,
    action: Action,
    start: Instant,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    User,
    Agent,
    Note,
    Error,
    Trace,
    Decision,
}
struct Entry {
    kind: Kind,
    title: String,
    text: String,
}

struct App<'a> {
    shell: &'a mut Shell,
    cli: &'a Cli,
    entries: VecDeque<Entry>,
    rendered: Vec<ratatui::text::Line<'static>>,
    render_width: usize,
    events: Vec<Event>,
    approvals: VecDeque<Approval>,
    job: Option<Job>,
    editor: Editor,
    exit: bool,
    selected: usize,
    hide_menu: bool,
    scroll: usize,
    max_scroll: usize,
    approval_scroll: usize,
    elapsed: Option<Duration>,
    show_trace: bool,
    banner: Option<String>,
}

impl<'a> App<'a> {
    fn new(shell: &'a mut Shell, cli: &'a Cli) -> Self {
        let mut app = Self {
            shell,
            cli,
            entries: VecDeque::new(),
            rendered: vec![],
            render_width: 0,
            events: vec![],
            approvals: VecDeque::new(),
            job: None,
            editor: Editor::default(),
            exit: false,
            selected: 0,
            hide_menu: false,
            scroll: 0,
            max_scroll: 0,
            approval_scroll: 0,
            elapsed: None,
            show_trace: cli.trace,
            banner: None,
        };
        app.restore();
        app
    }
    fn restore(&mut self) {
        self.entries.clear();
        self.render_width = 0;
        for message in &self.shell.conversation.messages {
            let (kind, title) = if message.role == Role::User {
                (Kind::User, "You")
            } else {
                (Kind::Agent, self.shell.name.as_str())
            };
            self.entries.push_back(Entry {
                kind,
                title: title.into(),
                text: printable(&message.content),
            });
        }
        self.scroll = 0;
        self.events.clear();
        self.elapsed = None;
    }
    fn add(&mut self, kind: Kind, title: impl Into<String>, text: impl Into<String>) {
        self.render_width = 0;
        if self.entries.len() >= 256 {
            self.entries.pop_front();
        }
        self.entries.push_back(Entry {
            kind,
            title: printable(&title.into()),
            text: printable(&text.into()),
        });
        self.scroll = 0;
    }
    fn error(&mut self, text: &str) {
        self.add(Kind::Error, "Error", text);
    }
    fn start(&mut self, action: Action) {
        self.banner = None;
        self.elapsed = None;
        self.events.clear();
        let title = match &action {
            Action::Demo(_) => "Release review · local fixtures".into(),
            Action::Workflow { flow, .. } => format!("Workflow · {flow}"),
            _ => "You".to_owned(),
        };
        self.add(Kind::User, title, action.label());
        let (reporter, updates) = Reporter::channel();
        let handle = tokio::spawn(self.shell.execute(action.clone(), reporter));
        self.job = Some(Job {
            handle,
            updates,
            action,
            start: Instant::now(),
        });
    }
    fn approve(&mut self, accepted: bool) {
        if let Some(request) = self.approvals.pop_front() {
            let _ = request.answer.send(accepted);
        }
        self.approval_scroll = 0;
    }
    fn cancel(&mut self) {
        self.job = None;
        self.approvals.clear();
        self.approval_scroll = 0;
        self.add(
            Kind::Note,
            "Stopped",
            "Stopped waiting locally. Remote tasks may continue.",
        );
    }

    async fn update(&mut self) {
        let Some(job) = self.job.as_mut() else {
            return;
        };
        let done = job.handle.is_finished();
        let mut pending = vec![];
        while let Ok(update) = job.updates.try_recv() {
            pending.push(update);
        }
        for update in pending {
            match update {
                Update::Event(event) => {
                    self.events.push(event);
                }
                Update::Approval {
                    agent,
                    tool,
                    args,
                    answer,
                } => {
                    if is_allowed(&self.cli.allow_tool, &agent, &tool) {
                        let _ = answer.send(true);
                    } else {
                        self.approvals.push_back(Approval {
                            agent,
                            tool,
                            args: args.to_string(),
                            answer,
                        });
                        self.scroll = 0;
                    }
                }
            }
        }
        if !done {
            return;
        }
        let mut job = self.job.take().unwrap();
        self.approvals.clear();
        self.elapsed = Some(job.start.elapsed());
        let result = (&mut job.handle)
            .await
            .context("Agent stopped unexpectedly")
            .and_then(|v| v);
        match result {
            Err(err) => self.error(&format!("{err:#}")),
            Ok(outcome) => {
                if !job.action.is_chat() {
                    self.add(Kind::Trace, "Route", view::route(&self.events));
                }
                let (kind, title) = match &job.action {
                    Action::Demo(_) => (Kind::Decision, "Lead · release decision".to_owned()),
                    Action::Workflow { flow, .. } => (Kind::Agent, flow.clone()),
                    _ if outcome.reply.needs_input => {
                        (Kind::Note, format!("{} · input required", self.shell.name))
                    }
                    _ => (Kind::Agent, self.shell.name.clone()),
                };
                self.add(kind, title, &outcome.reply.text);
                if let Err(err) = self.shell.apply(&job.action, outcome, &self.events) {
                    self.error(&format!("Saving history failed. {err:#}"));
                }
                if matches!(job.action, Action::Demo(_)) {
                    let other = if matches!(&job.action, Action::Demo(v) if v==demo::REGRESSION) {
                        demo::CLEAN
                    } else {
                        demo::REGRESSION
                    };
                    self.banner = Some(format!(
                        "Try /demo {other} for the other release, or /trace for event details."
                    ));
                }
            }
        }
        if self.show_trace {
            self.trace();
        }
    }

    fn trace(&mut self) {
        if self.events.is_empty() {
            self.add(Kind::Note, "Trace", "No run yet.");
            return;
        }
        self.add(
            Kind::Trace,
            "Last run",
            self.events
                .iter()
                .map(|e| {
                    format!(
                        "{:>5} ms   {:<10} {:<14}  {}",
                        e.ms, e.agent, e.kind, e.detail
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }
    fn choices(&self) -> Vec<(String, String)> {
        if self.hide_menu || self.job.is_some() {
            return vec![];
        }
        let text = &self.editor.text;
        let mut list = Vec::new();
        if let Some(prefix) = text.strip_prefix("/use ") {
            for (name, spec) in &self.shell.runtime.config.agents {
                if name.starts_with(prefix) {
                    list.push((
                        format!("/use {name}"),
                        format!("{} · {}", spec.provider, printable(&spec.description)),
                    ));
                }
            }
            for &name in BUILTINS.iter().filter(|n| n.starts_with(prefix)) {
                let description = match name {
                    "echo" => "Offline · returns your input",
                    "openai" | "anthropic" => "API · add a model",
                    "ollama" => "Local API · add a model",
                    _ if crate::installed(name) => "CLI · installed",
                    _ => "CLI · missing",
                };
                list.push((format!("/use {name}"), description.into()));
            }
        } else if let Some(prefix) = text.strip_prefix("/run ") {
            for (name, flow) in &self.shell.runtime.config.workflows {
                if name.starts_with(prefix) {
                    list.push((format!("/run {name}"), printable(&flow.description)));
                }
            }
        } else if text.starts_with('/') && !text.contains(' ') {
            for &(name, description) in COMMANDS.iter().filter(|(n, _)| n.starts_with(text)) {
                list.push((name.into(), description.into()));
            }
        }
        list
    }
    fn set(&mut self, value: &str) {
        self.editor.replace(value.to_owned());
        self.selected = 0;
        self.hide_menu = false;
    }
    fn submit(&mut self) -> Result<()> {
        let choices = self.choices();
        if let Some((command, _)) = choices.get(self.selected) {
            if command != &self.editor.text {
                self.editor.replace(command.clone());
            }
            if command.starts_with("/run ")
                || matches!(
                    command.as_str(),
                    "/use openai" | "/use anthropic" | "/use ollama"
                )
            {
                self.set(&format!("{command} "));
                return Ok(());
            }
        }
        let text = self.editor.submit();
        self.selected = 0;
        self.hide_menu = false;
        self.banner = None;
        if text.is_empty() {
            return Ok(());
        }
        if !text.starts_with('/') || text.starts_with("//") {
            self.start(Action::Chat(if text.starts_with("//") {
                text[1..].into()
            } else {
                text
            }));
            return Ok(());
        }
        let (cmd, rest) = text.split_once(char::is_whitespace).unwrap_or((&text, ""));
        let rest = rest.trim();
        match cmd {
            "/quit" | "/exit" => self.exit = true,
            "/help" => {
                let mut table = COMMANDS
                    .iter()
                    .map(|(c, d)| format!("{c:<14}{d}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                table.push_str("\n\nCtrl+G  agents    Ctrl+J  newline    Tab  complete\nPgUp/PgDn  scroll    Esc  cancel    //  literal slash");
                self.add(Kind::Note, "Keyboard & commands", table);
            }
            "/clear" => {
                self.shell.clear();
                self.restore();
            }
            "/agents" | "/use" if rest.is_empty() => self.set("/use "),
            "/use" => {
                let mut fields = rest.split_whitespace();
                let name = fields.next().context("Supply an agent name")?;
                let model = fields.next();
                ensure!(fields.next().is_none(), "Usage  /use AGENT [MODEL]");
                if matches!(name, "grok" | "agy" | "opencode" | "codex" | "claude") {
                    ensure!(crate::installed(name), "{name} was not found in PATH");
                }
                self.shell.switch(name, model)?;
                self.restore();
                self.banner = Some(format!("Switched to {name} · fresh context"));
            }
            "/run" if rest.is_empty() && !self.shell.runtime.config.workflows.is_empty() => {
                self.set("/run ")
            }
            "/run" => self.start(parse_workflow(rest)?),
            "/session" if rest.is_empty() => self.set("/session "),
            "/session" => {
                self.shell.resume(rest)?;
                self.restore();
                self.banner = Some(format!("Saving new turns to {rest}"));
            }
            "/trace" => self.trace(),
            "/workflows" => {
                let flows = self
                    .shell
                    .runtime
                    .config
                    .workflows
                    .iter()
                    .map(|(name, flow)| {
                        format!(
                            "{name}  {}",
                            flow.stages
                                .iter()
                                .map(|s| s.join(" + "))
                                .collect::<Vec<_>>()
                                .join(" → ")
                        )
                    })
                    .collect::<Vec<_>>();
                self.add(
                    Kind::Note,
                    "Workflows",
                    if flows.is_empty() {
                        "Load a registry with --config FILE.".into()
                    } else {
                        flows.join("\n")
                    },
                );
            }
            "/tools" => {
                let tools = &self.shell.spec.tools;
                self.add(
                    Kind::Note,
                    "MCP tools",
                    if tools.is_empty() {
                        "No tools allowed for this agent.".into()
                    } else {
                        tools.join("\n")
                    },
                );
            }
            "/demo" => {
                let version = if rest.is_empty() { demo::CLEAN } else { rest };
                ensure!(
                    matches!(version, demo::CLEAN | demo::REGRESSION),
                    "Choose 2.4.0 or 2.4.1"
                );
                self.start(Action::Demo(version.into()));
            }
            _ => anyhow::bail!("Unknown command. Type /help or use // to send a literal slash."),
        }
        Ok(())
    }
    fn input(&mut self, input: Input) -> Result<()> {
        if let Input::Paste(text) = input {
            if self.job.is_none() {
                self.editor.insert(&text);
                self.hide_menu = true;
            }
            return Ok(());
        }
        if let Input::Mouse(mouse) = input {
            match mouse.kind {
                MouseEventKind::ScrollUp => self.scroll = (self.scroll + 3).min(self.max_scroll),
                MouseEventKind::ScrollDown => self.scroll = self.scroll.saturating_sub(3),
                _ => {}
            }
        }
        let Input::Key(KeyEvent {
            code,
            modifiers,
            kind,
            ..
        }) = input
        else {
            return Ok(());
        };
        if kind == KeyEventKind::Release {
            return Ok(());
        }
        let ctrl = modifiers.contains(Mod::CONTROL);
        if ctrl && code == Key::Char('c') {
            if self.job.is_some() {
                self.cancel();
            } else if self.editor.text.is_empty() {
                self.exit = true;
            } else {
                self.set("");
            }
            return Ok(());
        }
        if !self.approvals.is_empty() {
            match code {
                Key::Char('y' | 'Y') if modifiers.is_empty() || modifiers == Mod::SHIFT => {
                    self.approve(true)
                }
                Key::Enter | Key::Esc | Key::Char('n' | 'N') => self.approve(false),
                Key::PageDown | Key::Down => self.approval_scroll += 1,
                Key::PageUp | Key::Up => {
                    self.approval_scroll = self.approval_scroll.saturating_sub(1)
                }
                _ => {}
            }
            return Ok(());
        }
        match code {
            Key::PageUp => self.scroll = (self.scroll + 8).min(self.max_scroll),
            Key::PageDown => self.scroll = self.scroll.saturating_sub(8),
            Key::Esc if self.job.is_some() => self.cancel(),
            _ if self.job.is_some() => {}
            Key::Esc => {
                if !self.choices().is_empty() {
                    self.hide_menu = true;
                } else {
                    self.set("");
                }
            }
            Key::Char('d') if ctrl && self.editor.text.is_empty() => self.exit = true,
            Key::Char('g') if ctrl => self.set("/use "),
            Key::Char('u') if ctrl => self.set(""),
            Key::Char('w') if ctrl => self.editor.erase_word(),
            Key::Home => self.editor.home(),
            Key::End => self.editor.end(),
            Key::Char('a') if ctrl => self.editor.home(),
            Key::Char('e') if ctrl => self.editor.end(),
            Key::Left => self.editor.left(),
            Key::Right => self.editor.right(),
            Key::Backspace => {
                self.editor.backspace();
                self.hide_menu = false;
                self.selected = 0;
            }
            Key::Delete => self.editor.delete(),
            Key::Up | Key::Down => {
                let n = self.choices().len();
                if n == 0 {
                    self.editor.recall(code == Key::Up);
                    self.hide_menu = true;
                } else if code == Key::Up {
                    self.selected = (self.selected + n - 1) % n;
                } else {
                    self.selected = (self.selected + 1) % n;
                }
            }
            Key::Tab => {
                if let Some((command, _)) = self.choices().get(self.selected) {
                    let add_space =
                        matches!(command.as_str(), "/use" | "/run" | "/session" | "/demo")
                            || command.contains(' ');
                    self.set(&format!("{command}{}", if add_space { " " } else { "" }));
                }
            }
            Key::Enter if modifiers.intersects(Mod::ALT | Mod::SHIFT) => self.editor.insert("\n"),
            Key::Char('j') if ctrl => self.editor.insert("\n"),
            Key::Enter => self.submit()?,
            Key::Char(c) if !ctrl => {
                self.editor.insert(&c.to_string());
                self.selected = 0;
                self.hide_menu = false;
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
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
        });
        assert!(render(&mut app, 44, 16).contains("one.read"));
        app.input(Input::Paste("y".into())).unwrap();
        assert!(rx.try_recv().is_err());
        app.input(Input::Key(KeyEvent::new(Key::Enter, Mod::NONE)))
            .unwrap();
        assert!(!rx.try_recv().unwrap());
    }
}
