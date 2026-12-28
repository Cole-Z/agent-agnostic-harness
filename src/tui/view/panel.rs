use super::*;
use crate::tui::{menu, Input, Key, KeyEventKind, MouseEventKind};

#[derive(Clone, Copy, PartialEq)]
pub(in crate::tui) enum Page {
    Help,
    Trace,
    Tools,
    Workflows,
}

/// Reference material is temporary. Looking something up neither changes the
/// transcript nor displaces older messages from its bounded scrollback.
pub(in crate::tui) struct Panel {
    page: Page,
    // Preserve both the selection and the end of the timeline while an
    // event is open. Navigation keys can be batched between two draws.
    selection: Option<(usize, usize)>,
    position: usize,
    limit: usize,
    height: usize,
    body: Transcript,
}

impl Panel {
    pub(in crate::tui) fn new(page: Page) -> Self {
        Self {
            page,
            selection: None,
            position: 0,
            limit: 0,
            height: 1,
            body: Transcript::default(),
        }
    }

    fn timeline(&self) -> bool {
        self.page == Page::Trace && self.selection.is_none()
    }

    /// Return false to dismiss. Typing can go straight back to the composer.
    pub(in crate::tui) fn handle(&mut self, input: &Input) -> bool {
        let step = self.height.saturating_sub(1).max(1);
        self.position = match input {
            Input::Mouse(m) if m.kind == MouseEventKind::ScrollUp => {
                self.position.saturating_sub(3)
            }
            Input::Mouse(m) if m.kind == MouseEventKind::ScrollDown => self.position + 3,
            Input::Key(k) if k.kind != KeyEventKind::Release => match k.code {
                Key::Up => self.position.saturating_sub(1),
                Key::Down => self.position + 1,
                Key::PageUp => self.position.saturating_sub(step),
                Key::PageDown => self.position + step,
                Key::Home => 0,
                Key::End => self.limit,
                Key::Enter if self.timeline() => {
                    self.selection = Some((self.position, self.limit));
                    self.limit = 0;
                    0
                }
                Key::Enter | Key::Esc => {
                    let Some((position, limit)) = self.selection.take() else {
                        return false;
                    };
                    self.position = position;
                    self.limit = limit;
                    self.body = Transcript::default();
                    return true;
                }
                _ => return false,
            },
            Input::Paste(_) => return false,
            _ => return true,
        }
        .min(self.limit);
        true
    }
}

const SHORTCUTS: &[(&str, &str)] = &[
    ("Ctrl+G", "Pick an agent and keep the draft"),
    ("Ctrl+J", "New line (also Alt+Enter)"),
    ("Ctrl+P/N", "Previous or next prompt"),
    ("Ctrl+←/→", "Move by word (also Alt+B/F)"),
    ("Ctrl+A/E", "Start or end of line"),
    ("Ctrl+W/U", "Delete word or clear draft"),
    ("PgUp/PgDn", "Scroll · Esc returns to latest"),
    ("Esc", "Close a menu or stop a run"),
    ("//", "Send a literal slash"),
];

fn reference(page: Page, shell: &crate::shell::Shell, width: usize) -> Vec<Row> {
    let mut rows = vec![];
    let mut item = |label: &str, text: &str| {
        let col = if width >= 45 { 15 } else { 12 };
        let mut key = label;
        if label.width() >= col {
            rows.extend(wrap(label, width).into_iter().map(|s| line(s, BLUE)));
            key = "";
        }
        for part in wrap(text, width - col) {
            rows.push(Line::from(vec![
                bold(format!("{key:<col$}"), BLUE),
                span(part, TEXT),
            ]));
            key = "";
        }
    };
    match page {
        Page::Help => {
            for &(key, text) in menu::COMMANDS {
                item(key, text);
            }
            item("", "");
            for &(key, text) in SHORTCUTS {
                item(key, text);
            }
        }
        Page::Tools => {
            rows.extend(
                shell
                    .spec
                    .tools
                    .iter()
                    .flat_map(|tool| wrap(tool, width))
                    .map(|s| line(s, TEXT)),
            );
            if rows.is_empty() {
                rows.push(line("No tools for this agent.", MUTED));
            }
        }
        Page::Workflows => {
            let workflows = &shell.runtime.config.workflows;
            for (name, flow) in workflows {
                item(name, &menu::route(&flow.stages));
            }
            if workflows.is_empty() {
                rows.extend(
                    wrap("Load workflows with --config FILE.", width)
                        .into_iter()
                        .map(|s| line(s, MUTED)),
                );
            }
        }
        Page::Trace => unreachable!(),
    }
    rows
}

fn event_row(event: &Event, width: usize, active: bool) -> Row {
    let tint = match event.kind.as_str() {
        "stage" => BLUE,
        "approved" => MINT,
        "denied" | "requested" => GOLD,
        "tool_error" => RED,
        _ => TEXT,
    };
    let name_col = if width >= 64 { 15 } else { (width / 3).min(12) };
    let mut parts = vec![bold(if active { "› " } else { "  " }, MINT)];
    if width >= 40 {
        parts.push(span(
            format!("{:>7}  ", elapsed(Duration::from_millis(event.ms))),
            MUTED,
        ));
    }
    let name = shorten(&event.agent, name_col - 1);
    parts.push(bold(format!("{name:<name_col$}"), TEXT));
    parts.push(span(format!("{:<16}", event.kind.replace('_', " ")), tint));
    let used = parts.iter().map(Span::width).sum::<usize>();
    if width > used + 4 {
        let detail = if event.kind == "tool_result" || event.kind == "tool_error" {
            event.detail.split(" · ").next().unwrap_or_default()
        } else {
            event.detail.lines().next().unwrap_or_default()
        };
        parts.push(span(shorten(detail, width - used), MUTED));
    }
    Line::from(parts)
}

pub(super) fn draw(frame: &mut Frame<'_>, app: &mut App<'_>, area: Rect) {
    let panel = app.panel.as_mut().unwrap();
    let Rect {
        x,
        y,
        width: w,
        height: h,
    } = area;
    let width = w as usize;
    let height = h.saturating_sub(3) as usize;
    panel.height = height;
    let detail = panel.selection.and_then(|(i, _)| app.events.get(i));
    let timeline = panel.page == Page::Trace && detail.is_none();
    let title = match panel.page {
        Page::Help => "Commands and shortcuts".into(),
        Page::Trace => match detail {
            Some(e) => {
                format!(
                    "{} · {} · {}",
                    shorten(&e.agent, width / 3),
                    e.kind.replace('_', " "),
                    elapsed(Duration::from_millis(e.ms))
                )
            }
            None => format!("Last run · {} events", app.events.len()),
        },
        Page::Tools => format!("MCP tools · {}", app.shell.name),
        Page::Workflows => "Workflows".into(),
    };
    frame.render_widget(bold(shorten(&title, width), TEXT), row(x, y, w));
    if timeline {
        panel.limit = app.events.len().saturating_sub(1);
        let start = panel
            .position
            .saturating_sub(height / 2)
            .min(app.events.len().saturating_sub(height));
        for (i, event) in app.events.iter().enumerate().skip(start).take(height) {
            let active = i == panel.position;
            let data = event_row(event, width, active);
            let style = if active {
                Style::default().bg(SELECT)
            } else {
                Style::default()
            };
            frame.render_widget(
                Paragraph::new(data).style(style),
                row(x, y + 2 + (i - start) as u16, w),
            );
        }
    } else {
        let visible = if let Some(event) = detail {
            if panel.body.width != width {
                panel.body = Transcript::default();
                panel.body.width = width;
                panel.body.append(&printable(&event.detail), Kind::Note);
            }
            panel.limit = panel.body.len().saturating_sub(height);
            panel.position = panel.position.min(panel.limit);
            panel.body.visible(panel.position, height)
        } else {
            let rows = reference(panel.page, app.shell, width);
            panel.limit = rows.len().saturating_sub(height);
            panel.position = panel.position.min(panel.limit);
            rows.into_iter().skip(panel.position).take(height).collect()
        };
        frame.render_widget(
            Paragraph::new(visible),
            Rect::new(x, y + 2, w, height as u16),
        );
    }
    let keys = match (timeline, w >= 44) {
        (true, true) => "↑↓ select   Enter details   Esc back",
        (true, false) => "↑↓ move  ↵ open  Esc back",
        (false, _) if panel.limit > 0 => "↑↓ scroll   Esc back",
        _ => "Esc back",
    };
    frame.render_widget(line(keys, MUTED), row(x, y + h - 1, w));
    if panel.limit > 0 {
        let position = if timeline {
            format!("{}/{}", panel.position + 1, panel.limit + 1)
        } else {
            format!(
                "{}–{}/{}",
                panel.position + 1,
                panel.position + height,
                panel.limit + height
            )
        };
        if width > keys.width() + position.width() {
            frame.render_widget(line(position, MUTED).right_aligned(), row(x, y + h - 1, w));
        }
    }
}
