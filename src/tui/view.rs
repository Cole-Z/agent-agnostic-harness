mod approval;
mod panel;
pub(super) use panel::{Page, Panel};
mod progress;
mod transcript;
use super::{editor::cell_chunks, App, Kind};
use crate::shell::Action;
use agent_agnostic_harness::{printable, runtime::Event};
pub(super) use approval::Review;
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
    Frame,
};
use std::time::Duration;
pub(super) use transcript::Transcript;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const BG: Color = Color::Rgb(16, 20, 25);
const PANEL: Color = Color::Rgb(25, 31, 39);
const SELECT: Color = Color::Rgb(32, 53, 56);
const LINE: Color = Color::Rgb(63, 78, 92);
const TEXT: Color = Color::Rgb(231, 236, 242);
const MUTED: Color = Color::Rgb(154, 170, 187);
const MINT: Color = Color::Rgb(99, 226, 181);
const BLUE: Color = Color::Rgb(125, 193, 255);
const GOLD: Color = Color::Rgb(254, 196, 118);
const RED: Color = Color::Rgb(255, 139, 127);
type Row = Line<'static>;

fn span(text: impl Into<String>, color: Color) -> Span<'static> {
    Span::styled(text.into(), Style::default().fg(color))
}
fn bold(text: impl Into<String>, color: Color) -> Span<'static> {
    span(text, color).patch_style(Style::default().add_modifier(Modifier::BOLD))
}
fn line(text: impl Into<String>, color: Color) -> Row {
    Line::from(span(text, color))
}
fn row(x: u16, y: u16, width: u16) -> Rect {
    Rect::new(x, y, width, 1)
}
fn elapsed(d: Duration) -> String {
    if d.as_millis() < 1000 {
        format!("{} ms", d.as_millis())
    } else {
        format!("{:.1} s", d.as_secs_f32())
    }
}
fn shorten(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    // Long event details can be hundreds of kilobytes. Only inspect enough
    // graphemes for the visible prefix, reserving one cell if we truncate.
    let mut used = 0;
    let mut prefix = 0;
    let mut out = String::with_capacity(text.len().min(width));
    for g in text.graphemes(true) {
        let g = match g {
            "\n" | "\r\n" | "\t" => " ",
            _ if g.starts_with(char::is_control) => continue,
            _ => g,
        };
        used += g.width();
        if used > width {
            out.truncate(prefix);
            out.push('…');
            break;
        }
        out.push_str(g);
        if used < width {
            prefix = out.len();
        }
    }
    out
}
fn wrap(text: &str, width: usize) -> Vec<String> {
    if text.len() <= width {
        return vec![text.to_owned()];
    }
    textwrap::wrap(text, width.max(1))
        .into_iter()
        .map(|s| s.into_owned())
        .collect()
}

pub fn route(events: &[Event]) -> String {
    let stages = events
        .iter()
        .filter(|e| e.kind == "stage")
        .filter_map(|e| e.detail.split_once(" · ").map(|(_, s)| s))
        .collect::<Vec<_>>();
    let mut result = stages.join("  →  ");
    for event in events
        .iter()
        .filter(|e| matches!(e.kind.as_str(), "approved" | "denied"))
    {
        result.push_str(&format!(
            "\n{}  ·  {}  ·  {}",
            event.agent, event.detail, event.kind
        ));
    }
    result.trim_start().to_owned()
}

fn draw_header(frame: &mut Frame<'_>, app: &App<'_>, area: Rect) {
    let Rect { x, y, width: w, .. } = area;
    let shell = &app.shell;
    let status = match app.job.as_ref().map(|job| &job.action) {
        Some(Action::Demo(_)) => "demo · local".to_owned(),
        Some(Action::Workflow { flow, .. }) => format!("{flow} · workflow"),
        _ => {
            let detail = match shell.spec.model.as_deref() {
                Some(model) => Some(model),
                None if shell.spec.provider == "echo" => Some("offline"),
                None if shell.name != shell.spec.provider => Some(shell.spec.provider.as_str()),
                _ => None,
            };
            match detail {
                Some(label) if w >= 40 || shell.name.len() + 3 + label.width() <= 14 => {
                    format!("{} · {label}", shell.name)
                }
                _ => shell.name.clone(),
            }
        }
    };
    let status = shorten(&status, (w as usize / 2).max(14));
    let left_width = w.saturating_sub(status.width() as u16 + 3);
    let mut left = vec![bold("▞ ", MINT)];
    let compact = left_width < 22 && shell.session.is_some();
    if !compact {
        left.push(bold("harness", TEXT));
    }
    if let Some(session) = &shell.session {
        if !compact {
            left.push(span("  /  ", LINE));
        }
        left.push(span(
            shorten(
                &session.name,
                left_width.saturating_sub(if compact { 2 } else { 14 }) as usize,
            ),
            BLUE,
        ));
    }
    frame.render_widget(Line::from(left), row(x, y, left_width));
    let dot = if app.approvals.is_empty() { MINT } else { GOLD };
    frame.render_widget(
        Line::from(vec![span("● ", dot), span(status, TEXT)]).right_aligned(),
        row(x + left_width, y, w - left_width),
    );
    frame.render_widget(line("─".repeat(w as usize), LINE), row(x, y + 1, w));
}

fn welcome(frame: &mut Frame<'_>, app: &App<'_>, area: Rect) {
    let w = area.width as usize;
    let compact = w < 44;
    let shell = &app.shell;
    let offline = shell.spec.provider == "echo";
    let workflows = &shell.runtime.config.workflows;
    let mut rows = Vec::new();
    let greeting = if offline {
        if w < 32 {
            "Echo repeats your input."
        } else {
            "Echo repeats your input locally."
        }
    } else if !shell.spec.description.is_empty() {
        &shell.spec.description
    } else {
        "Send a message to begin."
    };
    if area.height >= 4 {
        rows.push(Line::from(bold(shorten(greeting, w.min(54)), TEXT)));
    }
    if area.height >= 5 {
        rows.push(Line::default());
    }
    let mut option = |key: &str, description: &str| {
        rows.push(Line::from(vec![
            bold(format!("{key:<10}"), BLUE),
            span(shorten(description, w.saturating_sub(10)), MUTED),
        ]));
    };
    option(
        "/agents",
        if compact {
            "Choose an agent"
        } else if offline {
            "Grok · AGY · Codex and more"
        } else {
            "Switch agent or model"
        },
    );
    if workflows.is_empty() {
        option(
            "/demo",
            if compact {
                "Offline review"
            } else {
                "Review a release offline"
            },
        );
    } else if workflows.len() == 1 {
        option("/run", &format!("Run {}", workflows.keys().next().unwrap()));
    } else {
        option("/run", &format!("Browse {} workflows", workflows.len()));
    }
    option(
        "/help",
        if compact {
            "Shortcuts"
        } else {
            "Commands and shortcuts"
        },
    );

    let width = (rows.iter().map(Line::width).max().unwrap_or_default() as u16).min(area.width);
    let height = (rows.len() as u16).min(area.height);
    let rect = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    frame.render_widget(Paragraph::new(rows), rect);
}

fn menu_rows(frame: &mut Frame<'_>, app: &App<'_>, choices: &[(String, String)], area: Rect) {
    let selected = app.menu.selected;
    let count = choices.len();
    let visible = area.height.saturating_sub(1) as usize;
    let skip = selected
        .saturating_sub(visible / 2)
        .min(count.saturating_sub(visible));
    let w = area.width as usize;
    let agents = app.menu.picking() || app.editor.text.starts_with("/use ");
    let label = if agents {
        "Agents"
    } else if app.editor.text.starts_with("/run ") {
        "Workflows"
    } else {
        "Commands"
    };
    let heading = if let Some(warning) = &app.warning {
        line(shorten(&format!(" {warning}"), w), GOLD)
    } else {
        let mut title = vec![
            bold(format!(" {label}"), TEXT),
            span(format!("   {}/{count}", selected + 1), MUTED),
        ];
        if agents && app.shell.session.is_some() && w >= 48 {
            title.push(span("  ·  Switching detaches session", GOLD));
        }
        Line::from(title)
    };
    frame.render_widget(heading, row(area.x, area.y, area.width));
    let col = choices
        .iter()
        .map(|(cmd, _)| cmd.width() + 2)
        .max()
        .unwrap_or(0)
        .clamp(11, (w / 2).min(30));
    for (i, (cmd, detail)) in choices.iter().enumerate().skip(skip).take(visible) {
        let active = selected == i;
        let bg = if active { SELECT } else { PANEL };
        let name = shorten(cmd, col - 1);
        let parts = vec![
            span(if active { " › " } else { "   " }, MINT),
            bold(format!("{name:<col$}"), if active { MINT } else { TEXT }),
            span(
                shorten(detail, w - col - 4),
                if active { TEXT } else { MUTED },
            ),
        ];
        frame.render_widget(
            Paragraph::new(Line::from(parts)).style(Style::default().bg(bg)),
            row(area.x, area.y + 1 + (i - skip) as u16, area.width),
        );
    }
}

fn context_hint(app: &App<'_>, width: u16) -> Option<(String, Color)> {
    let text = &app.editor.text;
    if let Some(warning) = &app.warning {
        return Some((warning.clone(), GOLD));
    }
    if let Some(target) = text
        .strip_prefix("/use ")
        .or_else(|| app.menu.picking().then_some(text.as_str()))
    {
        if let Some((name, _)) = target.split_once(' ') {
            let hint = match name {
                "openai" | "anthropic" | "ollama" => "Enter a model name",
                _ if app.supports_model(name) => "Optional model · Enter to choose",
                "echo" => "Enter to choose echo",
                _ if app.shell.runtime.config.agents.contains_key(name) => {
                    "Enter to choose this agent"
                }
                _ => return Some(("No matching agents".into(), GOLD)),
            };
            return Some((hint.into(), MUTED));
        }
        if !app.menu.hidden {
            return Some(("No matching agents".into(), GOLD));
        }
    }
    if text.starts_with("/session ") {
        return Some(("Session name · saves future turns locally".into(), MUTED));
    }
    if let Some(rest) = text.strip_prefix("/run ") {
        if let Some((name, _)) = rest.split_once(' ') {
            if let Some(flow) = app.shell.runtime.config.workflows.get(name) {
                return Some((
                    format!("Enter a goal · {}", super::menu::route(&flow.stages)),
                    MUTED,
                ));
            }
        }
        if app.shell.runtime.config.workflows.is_empty() {
            return Some(("No workflows loaded · use --config FILE".into(), GOLD));
        }
        if !app.menu.hidden {
            return Some(("No matching workflows · /workflows".into(), GOLD));
        }
    }
    if text.starts_with("/demo ") {
        return Some(("Release 2.4.1 or 2.4.0".into(), MUTED));
    }
    if app.scroll > 0 {
        return Some((
            if width < 50 {
                format!("↑ {} lines · Esc latest", app.scroll)
            } else {
                format!("↑ {} lines above latest  ·  Esc to return", app.scroll)
            },
            BLUE,
        ));
    }
    if !text.is_empty() && app.banner.is_none() {
        return None;
    }
    if let Some(last) = app
        .entries
        .back()
        .filter(|e| e.kind == Kind::Decision && (width < 76 || app.page < 8))
    {
        let status = last.text.lines().next().unwrap_or("Review");
        let tag = if last.text.contains("declined") {
            "MCP declined"
        } else {
            "/trace"
        };
        return Some((
            format!("{status} · {tag}"),
            if status.starts_with("HOLD") {
                GOLD
            } else {
                MINT
            },
        ));
    }
    if let Some(message) = &app.banner {
        return Some((message.clone(), MUTED));
    }
    app.elapsed.map(|time| {
        let usage = if app.tokens > 0 && width >= 50 {
            format!("  ·  {} reported tokens", app.tokens)
        } else {
            String::new()
        };
        (
            format!("Last run  {}{usage}  ·  /trace", elapsed(time)),
            MUTED,
        )
    })
}

fn footer(frame: &mut Frame<'_>, app: &App<'_>, choice: Option<&str>, area: Rect) {
    let width = area.width;
    let menu = choice.is_some();
    let asking = !app.approvals.is_empty();
    let help = if asking {
        if !app.approvals.front().unwrap().review.ready() {
            if width >= 46 {
                "PgDn review   End last   Enter declines"
            } else {
                "PgDn more  End last"
            }
        } else if width >= 46 {
            "Enter or Esc declines"
        } else {
            "Enter declines"
        }
    } else if app.menu.picking() && !menu {
        "Enter choose   Esc back"
    } else if menu && width < 40 {
        "↑↓ move  ↵ pick  Esc back"
    } else if menu && width < 55 {
        "↑↓ move   Tab fill   ↵ pick   Esc back"
    } else if app.menu.picking() && choice.is_some_and(|name| app.supports_model(name)) {
        "↑↓ move   Enter choose   Tab model   Esc back"
    } else if menu {
        "↑↓ move   Enter choose   Tab complete   Esc back"
    } else if app.job.is_some() {
        "Esc stop   PgUp scroll"
    } else if width >= 65 {
        "↵ send   Ctrl+J newline   Ctrl+G agents   / commands"
    } else if width >= 42 {
        "↵ send   Ctrl+G agents   / commands"
    } else {
        "↵ send   / commands"
    };
    let label = if asking {
        format!("{} pending", app.approvals.len())
    } else if app.shell.session.is_some() {
        "saving locally".to_owned()
    } else {
        "in memory".to_owned()
    };
    let left = help.width() as u16 + 2;
    frame.render_widget(line(format!(" {help}"), MUTED), area);
    if width as usize > left as usize + label.width() {
        frame.render_widget(
            line(format!("{label} "), MUTED).right_aligned(),
            row(area.x + left, area.y, width - left),
        );
    }
}

pub(super) fn fits(width: u16, height: u16) -> bool {
    width >= 29 && height >= 10
}

pub fn draw(frame: &mut Frame<'_>, app: &mut App<'_>) {
    let size = frame.area();
    frame.render_widget(
        Block::default().style(Style::default().bg(BG).fg(TEXT)),
        size,
    );
    app.too_small = !fits(size.width, size.height);
    if app.too_small {
        frame.render_widget(
            Paragraph::new("Enlarge terminal\n29 × 10 minimum\nCtrl+C exits").centered(),
            size,
        );
        return;
    }
    let width = size
        .width
        .saturating_sub(if size.width >= 80 { 6 } else { 2 })
        .min(112);
    let x = (size.width - width) / 2;
    let y = if size.height > 18 { 1 } else { 0 };
    draw_header(frame, app, Rect::new(x, y, width, 2));
    if app.panel.is_some() {
        let start = y + 3;
        panel::draw(frame, app, Rect::new(x, start, width, size.height - start));
        return;
    }
    let bottom = size.height - 1;
    let (lines, cy, cx) = app.editor.layout(width as usize - 6);
    let asking = !app.approvals.is_empty();
    let busy = app.job.is_some();
    let progress = progress::rows(app, width as usize - 2);
    let composer_h = if asking {
        approval::height(app, width, size.height)
    } else if busy {
        progress.len() as u16 + 2
    } else {
        lines.min((size.height / 4).min(7) as usize) as u16 + 2
    };
    let composer_y = bottom - composer_h;
    let top = y + 2;
    let choices = app.choices();
    let visible = choices.len().min(7) as u16;
    let menu_height = if visible == 0 {
        0
    } else {
        (visible + 1).min(composer_y.saturating_sub(top))
    };
    let progress_h = if asking {
        (progress.len() as u16).min(composer_y.saturating_sub(top))
    } else {
        0
    };
    let hint = !asking
        && !busy
        && visible == 0
        && (composer_y > top + 3 || app.warning.is_some() || app.menu.picking());
    let feed_bottom = composer_y.saturating_sub(menu_height + u16::from(hint) + progress_h);
    let pad = u16::from(feed_bottom > top + 5);
    let area = Rect::new(x, top + pad, width, feed_bottom.saturating_sub(top + pad));
    app.page = area.height.saturating_sub(1).max(1) as usize;
    if !app.entries.is_empty() || (visible == 0 && !app.menu.picking()) {
        transcript::feed(frame, app, area);
    }
    if visible > 0 {
        menu_rows(
            frame,
            app,
            &choices,
            Rect::new(x, composer_y - menu_height, width, menu_height),
        );
    } else if hint {
        if let Some((message, color)) = context_hint(app, width) {
            frame.render_widget(
                line(shorten(&format!(" {message}"), width as usize), color),
                row(x, composer_y - 1, width),
            );
        }
    }
    let composer = Rect::new(x, composer_y, width, composer_h);
    if asking {
        if progress_h > 0 {
            let progress_y =
                (area.y as usize + app.transcript.len() + 1).min(feed_bottom as usize) as u16;
            frame.render_widget(
                Paragraph::new(progress),
                Rect::new(x, progress_y, width, progress_h),
            );
        }
        approval::draw(frame, app, composer);
    } else {
        let border = if busy { LINE } else { MINT };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(border))
            .style(Style::default().bg(PANEL));
        if busy {
            frame.render_widget(Paragraph::new(progress).block(block), composer);
        } else {
            frame.render_widget(block, composer);
            frame.render_widget(bold("›", border), row(x + 2, composer_y + 1, 1));
            let start = (cy + 1).saturating_sub(composer_h as usize - 2);
            if app.editor.text.is_empty() {
                let hint = if app.menu.picking() {
                    "Filter agents"
                } else if app.shell.conversation.remote.task_id.is_some() {
                    "Reply to continue"
                } else if width < 46 {
                    "Message or /"
                } else {
                    "Write a message"
                };
                frame.render_widget(line(hint, MUTED), row(x + 4, composer_y + 1, width - 6));
            } else {
                for (i, index) in (start..lines).take(composer_h as usize - 2).enumerate() {
                    frame.render_widget(
                        line(app.editor.row(index), TEXT),
                        row(x + 4, composer_y + 1 + i as u16, width - 6),
                    );
                }
            }
            frame.set_cursor_position((
                x + 4 + cx.min(width as usize - 6) as u16,
                composer_y + 1 + (cy - start) as u16,
            ));
        }
    }
    let selected = choices.get(app.menu.selected).map(|(cmd, _)| cmd.as_str());
    footer(frame, app, selected, row(x, bottom, width));
}
