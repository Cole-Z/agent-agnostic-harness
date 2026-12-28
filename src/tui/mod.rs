mod editor;
mod menu;
mod view;
use crate::{
    cli::Cli,
    plain::{approval_args, is_allowed},
    shell::{parse_workflow, Action, Shell},
};
use agent_agnostic_harness::{
    agent::Role,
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
use futures_util::{poll, StreamExt};
use menu::Menu;
use ratatui::{backend::CrosstermBackend, Terminal};
use std::{
    collections::VecDeque,
    io,
    task::Poll,
    time::{Duration, Instant},
};
use tokio::{
    sync::{mpsc::error::TryRecvError, oneshot},
    task::JoinHandle,
};
use view::{Page, Panel};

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
    let mut reader = EventStream::new().filter(|event| {
        std::future::ready(match event {
            Ok(Input::Mouse(m)) => matches!(
                m.kind,
                MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
            ),
            Ok(Input::Key(k)) => k.kind != KeyEventKind::Release,
            _ => true,
        })
    });
    let interrupt = tokio::signal::ctrl_c();
    tokio::pin!(interrupt);
    while !app.exit {
        terminal.draw(|frame| view::draw(frame, &mut app))?;
        let animate = app.job.is_some() && app.approvals.is_empty() && !app.too_small;
        tokio::select! {
            biased;
            _ = &mut interrupt => break,
            input = reader.next() => {
                let Some(input) = input else { break };
                app.handle(input?);
                // Finish the buffered burst before showing another permission.
                // A fixed batch size could turn held keys into fresh decisions.
                while !app.exit {
                    let Poll::Ready(Some(input)) = poll!(reader.next()) else { break };
                    let input = input?;
                    if !app.approvals.is_empty() && matches!(input, Input::Key(KeyEvent {
                        code: Key::Char('y' | 'Y' | 'n' | 'N') | Key::Enter | Key::Esc, ..
                    })) { continue; }
                    app.handle(input);
                }
            },
            update = Job::next(&mut app.job) => app.update(update).await,
            _ = tokio::time::sleep(Duration::from_millis(100)), if animate => {},
        }
    }
    Ok(())
}

struct Approval {
    agent: String,
    tool: String,
    args: String,
    answer: oneshot::Sender<bool>,
    review: view::Review,
}
struct Job {
    handle: JoinHandle<Result<Outcome>>,
    updates: Updates,
    action: Action,
    stages: Vec<Vec<String>>,
    start: Instant,
}
impl Job {
    async fn next(job: &mut Option<Self>) -> Option<Update> {
        match job {
            Some(job) => job.updates.recv().await,
            None => std::future::pending().await,
        }
    }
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
    transcript: view::Transcript,
    events: Vec<Event>,
    approvals: VecDeque<Approval>,
    job: Option<Job>,
    editor: Editor,
    exit: bool,
    menu: Menu,
    warning: Option<String>,
    scroll: usize,
    max_scroll: usize,
    page: usize,
    tokens: u64,
    too_small: bool,
    elapsed: Option<Duration>,
    panel: Option<Panel>,
    banner: Option<String>,
}

impl<'a> App<'a> {
    fn new(shell: &'a mut Shell, cli: &'a Cli) -> Self {
        let mut app = Self {
            shell,
            cli,
            entries: VecDeque::new(),
            transcript: view::Transcript::default(),
            events: vec![],
            approvals: VecDeque::new(),
            job: None,
            editor: Editor::default(),
            exit: false,
            menu: Menu::default(),
            warning: None,
            scroll: 0,
            max_scroll: 0,
            page: 1,
            tokens: 0,
            too_small: false,
            elapsed: None,
            panel: None,
            banner: None,
        };
        app.restore();
        let provider = &app.shell.spec.provider;
        if crate::is_cli(provider) && !crate::installed(provider) {
            app.warning = Some(format!("{provider} missing from PATH · Ctrl+G to switch"));
        }
        app
    }
    fn restore(&mut self) {
        self.entries.clear();
        self.editor = Editor::default();
        self.transcript = view::Transcript::default();
        for message in &self.shell.conversation.messages {
            let (kind, title) = if message.role == Role::User {
                let mut prompt = printable(&message.content);
                let trimmed = prompt.trim_start();
                if trimmed.starts_with('/') {
                    prompt.insert(prompt.len() - trimmed.len(), '/');
                }
                self.editor.remember(&prompt);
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
        self.max_scroll = 0;
        self.events.clear();
        self.elapsed = None;
    }
    fn add(&mut self, kind: Kind, title: impl Into<String>, text: impl Into<String>) {
        if self.entries.len() >= 256 {
            self.transcript = view::Transcript::default();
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
        let (title, stages) = match &action {
            Action::Demo(_) => (
                "Release review · local fixtures".into(),
                demo::workflow().stages,
            ),
            Action::Workflow { flow, .. } => (
                format!("Workflow · {flow}"),
                self.shell.runtime.config.workflows[flow].stages.clone(),
            ),
            Action::Chat(_) => ("You".to_owned(), vec![]),
        };
        self.add(Kind::User, title, action.label());
        let (reporter, updates) = Reporter::channel();
        let handle = tokio::spawn(self.shell.execute(action.clone(), reporter));
        self.job = Some(Job {
            handle,
            updates,
            action,
            stages,
            start: Instant::now(),
        });
    }
    fn approve(&mut self, accepted: bool) {
        if let Some(request) = self.approvals.pop_front() {
            let _ = request.answer.send(accepted);
        }
    }
    fn cancel(&mut self) {
        self.job = None;
        self.approvals.clear();
        self.add(
            Kind::Note,
            "Stopped",
            "Local run canceled. Remote tasks may continue.",
        );
        self.banner = Some("Ctrl+P edit prompt".into());
    }

    // Drain a burst in one frame. The last reporter drops when the run ends,
    // so a closed channel also signals that the final result can be collected.
    async fn update(&mut self, mut next: Option<Update>) {
        while let Some(update) = next {
            self.receive(update);
            next = match self.job.as_mut().unwrap().updates.try_recv() {
                Ok(event) => Some(event),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => None,
            };
        }
        self.finish().await;
    }

    fn receive(&mut self, update: Update) {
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
                        args: approval_args(&args),
                        answer,
                        review: view::Review::default(),
                    });
                    self.scroll = 0;
                }
            }
        }
    }

    async fn finish(&mut self) {
        let mut job = self.job.take().unwrap();
        self.approvals.clear();
        self.elapsed = Some(job.start.elapsed());
        self.tokens = self
            .events
            .iter()
            .filter(|e| e.kind == "usage")
            .filter_map(|e| serde_json::from_str::<serde_json::Value>(&e.detail).ok())
            .map(|u| {
                u["total_tokens"].as_u64().unwrap_or_else(|| {
                    let counts = u.get("tokens").unwrap_or(&u);
                    ["input_tokens", "output_tokens", "input", "output"]
                        .iter()
                        .filter_map(|k| counts[*k].as_u64())
                        .fold(0u64, u64::saturating_add)
                })
            })
            .fold(0u64, u64::saturating_add);
        let result = (&mut job.handle)
            .await
            .context("Agent stopped unexpectedly")
            .and_then(|v| v);
        let route = view::route(&self.events);
        if !route.is_empty() {
            let label = if job.action.is_chat() { "MCP" } else { "Route" };
            self.add(Kind::Trace, label, route);
        }
        match result {
            Err(err) => {
                self.error(&format!("{err:#}"));
                self.banner = Some(if self.events.is_empty() {
                    "Ctrl+P edit prompt".into()
                } else {
                    "Ctrl+P edit prompt  ·  /trace".into()
                });
            }
            Ok(outcome) => {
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
                    // Keep the successful turn in memory. A stale session version
                    // cannot be safely reused or retried on the operator's behalf.
                    self.shell.session = None;
                    self.error(&format!("History not saved. {err:#}"));
                    self.banner = Some("In memory · /session NAME to reopen".into());
                    return;
                }
                if matches!(job.action, Action::Demo(_)) {
                    let other = if matches!(&job.action, Action::Demo(v) if v==demo::REGRESSION) {
                        demo::CLEAN
                    } else {
                        demo::REGRESSION
                    };
                    self.banner = Some(format!("/demo {other}  ·  /trace for details"));
                }
                if self.cli.trace && kind != Kind::Note {
                    self.trace();
                }
            }
        }
    }

    fn trace(&mut self) {
        if self.events.is_empty() {
            self.banner = Some("No run yet.".into());
            return;
        }
        self.panel = Some(Panel::new(Page::Trace));
    }
    fn set(&mut self, value: &str) {
        self.editor.replace(value.to_owned());
        self.menu.reset();
    }
    fn insert(&mut self, value: &str) {
        if !self.menu.picking() {
            self.banner = None;
        }
        if !self.editor.insert(value) {
            self.warning = Some("64 KiB limit. Nothing inserted.".into());
        }
        self.menu.reset();
    }
    fn submit(&mut self) -> Result<()> {
        let mut input = self.editor.text.clone();
        if let Some((command, _)) = self.choices().get(self.menu.selected) {
            if command.starts_with("/run ") {
                self.set(&format!("{command} "));
                return Ok(());
            }
            if matches!(command.as_str(), "/clear" | "/quit") && input != *command {
                self.set(command);
                return Ok(());
            }
            input.clone_from(command);
        }
        if self.menu.picking() {
            return self.switch(&input);
        }
        self.menu.reset();
        self.banner = None;
        let trimmed = input.trim_start();
        if trimmed.is_empty() {
            self.set("");
            return Ok(());
        }
        // Leading spaces are meaningful in code, but must not turn a local
        // slash command into a message sent to the selected provider.
        if !trimmed.starts_with('/') || trimmed.starts_with("//") {
            self.editor.remember(&input);
            self.set("");
            if trimmed.starts_with("//") {
                input.remove(input.len() - trimmed.len());
            }
            self.start(Action::Chat(input));
            return Ok(());
        }
        let text = trimmed.trim_end();
        let (cmd, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let rest = rest.trim();
        if matches!(cmd, "/quit" | "/exit" | "/clear") {
            ensure!(
                rest.is_empty(),
                "Use {cmd} alone, or // for a literal slash"
            );
        }
        match cmd {
            "/quit" | "/exit" => self.exit = true,
            "/help" => self.panel = Some(Panel::new(Page::Help)),
            "/clear" => {
                self.shell.clear();
                self.restore();
            }
            "/agents" | "/use" if rest.is_empty() => {
                self.set("");
                self.toggle_picker();
                return Ok(());
            }
            "/use" => return self.switch(rest),
            "/run" => {
                let workflows = &self.shell.runtime.config.workflows;
                ensure!(
                    !workflows.is_empty(),
                    "No workflows loaded. Use --config FILE or try /demo."
                );
                if rest.is_empty() {
                    self.set("/run ");
                    return Ok(());
                }
                let name = rest.split_whitespace().next().unwrap();
                ensure!(
                    workflows.contains_key(name),
                    "Unknown workflow '{name}'. See /workflows."
                );
                let action = parse_workflow(rest)?;
                self.editor.remember(text);
                self.start(action);
            }
            "/session" if rest.is_empty() => {
                self.set("/session ");
                return Ok(());
            }
            "/session" => {
                self.shell.resume(rest)?;
                self.restore();
                self.banner = Some(format!("Saving new turns to {rest}"));
            }
            "/trace" => self.trace(),
            "/workflows" => self.panel = Some(Panel::new(Page::Workflows)),
            "/tools" => self.panel = Some(Panel::new(Page::Tools)),
            "/demo" => {
                let version = if rest.is_empty() { demo::CLEAN } else { rest };
                ensure!(
                    matches!(version, demo::CLEAN | demo::REGRESSION),
                    "Choose 2.4.0 or 2.4.1"
                );
                self.editor.remember(text);
                self.start(Action::Demo(version.into()));
            }
            _ => anyhow::bail!("Unknown command. Type /help or use // to send a literal slash."),
        }
        self.set("");
        Ok(())
    }
    fn handle(&mut self, input: Input) {
        if let Err(err) = self.input(input) {
            self.warning = Some(printable(&format!("{err:#}")));
        }
    }
    fn input(&mut self, input: Input) -> Result<()> {
        // Don't submit hidden drafts or grant an unseen request after a resize.
        if let Input::Resize(w, h) = input {
            self.too_small |= !view::fits(w, h);
            return Ok(());
        }
        if self.too_small {
            if let Input::Key(key) = input {
                if key.kind == KeyEventKind::Press
                    && key.code == Key::Char('c')
                    && key.modifiers.contains(Mod::CONTROL)
                {
                    self.exit = true;
                } else if matches!(key.code, Key::Enter | Key::Esc | Key::Char('n' | 'N')) {
                    self.approve(false);
                }
            }
            return Ok(());
        }
        if let Some(panel) = &mut self.panel {
            if panel.handle(&input) {
                return Ok(());
            }
            self.panel = None;
            if matches!(
                input,
                Input::Key(KeyEvent {
                    code: Key::Esc | Key::Enter,
                    ..
                })
            ) {
                return Ok(());
            }
        }
        if let Input::Paste(text) = input {
            if self.job.is_none() && self.approvals.is_empty() {
                self.warning = None;
                self.insert(&text);
                self.menu.hidden = !self.menu.picking();
            }
            return Ok(());
        }
        if let Input::Mouse(mouse) = input {
            if let Some(request) = self.approvals.front_mut() {
                request.review.wheel(mouse.kind);
                return Ok(());
            }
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
        self.warning = None;
        if self.menu.picking()
            && (code == Key::Esc || (ctrl && matches!(code, Key::Char('c' | 'g' | 'd'))))
        {
            self.toggle_picker();
            return Ok(());
        }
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
        if let Some(request) = self.approvals.front_mut() {
            match code {
                Key::Char('y' | 'Y')
                    if kind == KeyEventKind::Press
                        && (modifiers.is_empty() || modifiers == Mod::SHIFT)
                        && request.review.ready() =>
                {
                    self.approve(true)
                }
                Key::Enter | Key::Esc | Key::Char('n' | 'N') if kind == KeyEventKind::Press => {
                    self.approve(false)
                }
                _ => request.review.navigate(code),
            }
            return Ok(());
        }
        match code {
            Key::PageUp => self.scroll = (self.scroll + self.page).min(self.max_scroll),
            Key::PageDown => self.scroll = self.scroll.saturating_sub(self.page),
            Key::Home if ctrl => self.scroll = self.max_scroll,
            Key::End if ctrl => self.scroll = 0,
            Key::Esc if self.job.is_some() => self.cancel(),
            Key::Esc if self.scroll > 0 => self.scroll = 0,
            _ if self.job.is_some() => {}
            Key::Esc => {
                if !self.choices().is_empty() {
                    self.menu.hidden = true;
                } else {
                    self.set("");
                }
            }
            Key::Char('d') if ctrl && self.editor.text.is_empty() => self.exit = true,
            Key::Char('g') if ctrl => self.toggle_picker(),
            Key::Char('u') if ctrl && self.menu.picking() && self.editor.text.is_empty() => {
                self.toggle_picker()
            }
            Key::Char('u') if ctrl => self.set(""),
            Key::Char('w') if ctrl => {
                self.editor.erase_word();
                self.menu.reset();
            }
            Key::Char(c @ ('p' | 'n')) if ctrl && !self.menu.picking() => {
                self.banner = None;
                self.editor.recall(c == 'p');
                self.menu.hidden = true;
            }
            Key::Home => self.editor.home(),
            Key::End => self.editor.end(),
            Key::Char('a') if ctrl => self.editor.home(),
            Key::Char('e') if ctrl => self.editor.end(),
            Key::Left | Key::Right if modifiers.intersects(Mod::ALT | Mod::CONTROL) => {
                self.editor.word(code == Key::Right);
            }
            Key::Char(c @ ('b' | 'f')) if modifiers == Mod::ALT => self.editor.word(c == 'f'),
            Key::Left => self.editor.left(),
            Key::Right => self.editor.right(),
            Key::Backspace => {
                self.editor.backspace();
                self.menu.hidden = false;
                self.menu.selected = 0;
            }
            Key::Delete => {
                self.editor.delete();
                self.menu.reset();
            }
            Key::Up | Key::Down => {
                let n = self.choices().len();
                if n == 0 {
                    self.editor.vertical(code == Key::Up);
                    self.menu.hidden = !self.menu.picking();
                } else if code == Key::Up {
                    self.menu.selected = (self.menu.selected + n - 1) % n;
                } else {
                    self.menu.selected = (self.menu.selected + 1) % n;
                }
            }
            Key::Tab => self.complete(),
            Key::Enter if self.menu.picking() => self.submit()?,
            Key::Enter if modifiers.intersects(Mod::ALT | Mod::SHIFT) => self.insert("\n"),
            Key::Char('j') if ctrl => self.insert("\n"),
            Key::Enter => self.submit()?,
            Key::Char(c) if !ctrl => self.insert(c.encode_utf8(&mut [0; 4])),
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
