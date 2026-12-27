use super::{App, Kind};
use crate::shell::Action;
use agent_agnostic_harness::{printable, runtime::Event, VERSION};
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
    Frame,
};
use std::time::Duration;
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
        format!("{}ms", d.as_millis())
    } else {
        format!("{:.1}s", d.as_secs_f32())
    }
}
fn shorten(text: &str, width: usize) -> String {
    let text = printable(text).replace(['\n', '\t'], " ");
    if text.width() <= width {
        return text;
    }
    let mut out = String::new();
    for c in text.chars() {
        let mut s = [0; 4];
        if out.width() + c.encode_utf8(&mut s).width() >= width {
            break;
        }
        out.push(c);
    }
    format!("{out}…")
}
fn wrap(text: &str, width: usize) -> Vec<String> {
    textwrap::wrap(text, width.max(1))
        .iter()
        .map(|s| s.to_string())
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
        result.push_str(&format!("\nMCP  {}  ·  {}", event.detail, event.kind));
    }
    result
}

fn draw_header(frame: &mut Frame<'_>, app: &App<'_>, area: Rect) {
    let Rect { x, y, width: w, .. } = area;
    let mut left = vec![bold("▞ ", MINT), bold("harness", TEXT)];
    if w >= 51 {
        left.push(span(format!("  v{VERSION}"), MUTED));
    }
    if let Some(session) = &app.shell.session {
        left.push(span("  /  ", LINE));
        left.push(span(shorten(&session.name, (w / 4) as usize), BLUE));
    } else if w > 62 {
        if let Some(name) = std::env::current_dir()
            .ok()
            .and_then(|p| p.file_name().map(|s| s.to_string_lossy().to_string()))
        {
            left.push(span("  /  ", LINE));
            left.push(span(shorten(&name, (w / 3) as usize), MUTED));
        }
    }
    let label = if app.job.is_some() {
        "running"
    } else if app.shell.spec.provider == "echo" {
        "offline"
    } else {
        "ready"
    };
    let right = if matches!(
        app.job.as_ref().map(|job| &job.action),
        Some(Action::Demo(_))
    ) {
        "demo · local".to_owned()
    } else if let Some(Action::Workflow { flow, .. }) = app.job.as_ref().map(|job| &job.action) {
        format!("{flow} · running")
    } else if w >= 48 {
        format!("{}  ·  {label}", app.shell.name)
    } else {
        shorten(&app.shell.name, 10)
    };
    let right = shorten(&right, w as usize / 2);
    let left_width = w.saturating_sub(right.width() as u16 + 4);
    frame.render_widget(Line::from(left), row(x, y, left_width));
    frame.render_widget(
        Line::from(vec![span("● ", MINT), span(right, TEXT)]).right_aligned(),
        row(x + left_width, y, w - left_width),
    );
    frame.render_widget(line("─".repeat(w as usize), LINE), row(x, y + 1, w));
}

fn welcome(frame: &mut Frame<'_>, app: &App<'_>, area: Rect) {
    let w = area.width;
    let h = area.height;
    let mut rows = Vec::<Row>::new();
    if w >= 44 && h >= 13 {
        let mark = [
            "█  █  ▄▀▀▄  █▀▀▄  █▄  █  █▀▀▀  ▄▀▀▀  ▄▀▀▀",
            "█▀▀█  █▄▄█  █▄▄▀  █ ▀▄█  █▀▀   ▀▀▀▄  ▀▀▀▄",
            "▀  ▀  ▀  ▀  ▀  ▀  ▀  ▀▀  ▀▀▀▀  ▀▀▀   ▀▀▀ ",
        ];
        rows.extend(mark.iter().map(|s| line(*s, MINT)));
        rows.push(Line::default());
    }
    let greeting = if w < 45 && app.shell.spec.provider == "echo" {
        "Offline test"
    } else if w < 45 {
        "Ready"
    } else if app.shell.spec.provider == "echo" {
        "Echo repeats your input locally."
    } else {
        "Send a message to begin."
    };
    rows.push(Line::from(vec![
        bold(shorten(&app.shell.name, if w < 45 { 9 } else { 16 }), TEXT),
        span("  /  ", LINE),
        span(greeting, MUTED),
    ]));
    rows.push(Line::default());
    let options = if w >= 45 {
        [
            ("/agents", "Choose an agent"),
            ("/demo", "Run a local release review"),
            ("/help", "Explore commands"),
        ]
    } else {
        [
            ("/agents", "Choose an agent"),
            ("/demo", "Run a demo"),
            ("/help", "Commands"),
        ]
    };
    for (cmd, desc) in options {
        rows.push(Line::from(vec![
            bold(format!("{cmd:<10}"), BLUE),
            span(desc, TEXT),
        ]));
    }
    if h >= 10 {
        rows.push(Line::default());
        let count = app.shell.runtime.config.workflows.len();
        if count > 0 {
            rows.push(line(
                format!("/run  ·  {count} configured workflows"),
                MUTED,
            ));
        } else if w >= 44 {
            rows.push(line("Grok   ·   AGY   ·   OpenCode   ·   A2A", MUTED));
        }
    }
    let width = (rows.iter().map(Line::width).max().unwrap_or_default() as u16).min(w);
    let height = (rows.len() as u16).min(h);
    let rect = Rect::new(
        area.x + (w - width) / 2,
        area.y + (h - height) / 2,
        width,
        height,
    );
    frame.render_widget(Paragraph::new(rows), rect);
}

fn formatted(text: &str, width: usize, kind: Kind) -> Vec<Row> {
    let mut result = vec![];
    let mut code = false;
    for raw in text.split('\n') {
        if kind == Kind::Agent && raw.starts_with("~~~") {
            code = !code;
            continue;
        }
        if kind == Kind::Agent && raw.starts_with("```") {
            code = !code;
            let label = raw[3..].trim();
            if code && !label.is_empty() {
                result.push(line(format!("  {label}"), MUTED));
            }
            continue;
        }
        let heading = kind == Kind::Agent
            && raw.starts_with('#')
            && raw.trim_start_matches('#').starts_with(' ');
        let raw = if heading {
            raw.trim_start_matches('#').trim_start()
        } else {
            raw
        };
        let color = match kind {
            Kind::Error => RED,
            Kind::Trace => MUTED,
            Kind::Decision if raw.starts_with("SHIP") => MINT,
            Kind::Decision if raw.starts_with("HOLD") => GOLD,
            _ if code => BLUE,
            _ => TEXT,
        };
        for chunk in wrap(raw, width.saturating_sub(2)) {
            let prefix = if code { "│ " } else { "  " };
            let mut spans = vec![span(prefix, LINE)];
            if heading || (kind == Kind::Decision && matches!(color, MINT | GOLD)) {
                spans.push(bold(chunk, color));
            } else if kind == Kind::Decision
                && (chunk.starts_with("metrics ") || chunk.starts_with("tests "))
            {
                let (name, report) = chunk.split_at(10.min(chunk.len()));
                let (status, detail) = report.split_once(' ').unwrap_or((report, ""));
                let tint = match status {
                    "PASS" => MINT,
                    "FAIL" => RED,
                    _ => GOLD,
                };
                spans.extend([
                    span(name, MUTED),
                    bold(status, tint),
                    span(format!(" {detail}"), TEXT),
                ]);
            } else if kind == Kind::Agent && !code {
                for (i, part) in chunk.split("**").enumerate() {
                    if i % 2 == 1 {
                        spans.push(bold(part, color));
                    } else {
                        spans.push(span(part, color));
                    }
                }
            } else {
                spans.push(span(chunk, color));
            }
            result.push(Line::from(spans));
        }
    }
    result
}

fn feed(frame: &mut Frame<'_>, app: &mut App<'_>, area: Rect) {
    if area.height == 0 {
        return;
    }
    if app.entries.is_empty() && app.job.is_none() {
        welcome(frame, app, area);
        return;
    }
    let mut rows = vec![];
    let width = area.width as usize;
    // Rewrap on resize or new messages, not on each spinner frame or keystroke.
    if app.render_width != width {
        for entry in &app.entries {
            let (symbol, color) = match entry.kind {
                Kind::User => ("›", BLUE),
                Kind::Agent | Kind::Decision => ("◆", MINT),
                Kind::Note => ("•", GOLD),
                Kind::Error => ("!", RED),
                Kind::Trace => ("↳", MUTED),
            };
            rows.push(Line::from(vec![
                bold(format!("{symbol} "), color),
                bold(entry.title.clone(), color),
            ]));
            rows.extend(formatted(&entry.text, width, entry.kind));
            rows.push(Line::default());
        }
        app.rendered = std::mem::take(&mut rows);
        app.render_width = width;
    }
    if let Some(job) = &app.job {
        if !job.action.is_chat() {
            for event in &app.events {
                let (symbol, color, detail) = match event.kind.as_str() {
                    "discovered" => ("◇", BLUE, event.detail.clone()),
                    "stage" => ("→", TEXT, event.detail.clone()),
                    "started"
                        if !app
                            .events
                            .iter()
                            .any(|e| e.agent == event.agent && e.kind == "discovered") =>
                    {
                        ("◇", BLUE, event.detail.clone())
                    }
                    "finished" => ("✓", MINT, format!("Completed in {}", event.detail)),
                    "approved" => ("✓", MINT, format!("Allowed {}", event.detail)),
                    "denied" => ("×", GOLD, format!("Declined {}", event.detail)),
                    _ => continue,
                };
                rows.push(Line::from(vec![
                    span(format!("{symbol} "), color),
                    bold(format!("{:<10}", event.agent), TEXT),
                    span(shorten(&detail, width.saturating_sub(12)), MUTED),
                ]));
            }
        }
        let spinner = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
        let t = job.start.elapsed();
        let status = if !app.approvals.is_empty() {
            "Waiting for your decision"
        } else {
            "Working"
        };
        rows.push(Line::from(vec![
            bold(spinner[(t.as_millis() / 90) as usize % spinner.len()], MINT),
            span(format!(" {status}  ·  {}", elapsed(t)), MUTED),
        ]));
    }
    app.max_scroll = (app.rendered.len() + rows.len()).saturating_sub(area.height as usize);
    app.scroll = app.scroll.min(app.max_scroll);
    let skipped = app.max_scroll - app.scroll;
    frame.render_widget(
        Paragraph::new(
            app.rendered
                .iter()
                .chain(&rows)
                .skip(skipped)
                .take(area.height as usize)
                .cloned()
                .collect::<Vec<_>>(),
        ),
        area,
    );
}

fn approval(frame: &mut Frame<'_>, app: &mut App<'_>, area: Rect) {
    let request = app.approvals.front().unwrap();
    let w = area.width as usize;
    let question = format!(
        "Allow {} to call {}?",
        request.agent,
        printable(&request.tool)
    );
    let mut rows = wrap(&question, w - 6)
        .into_iter()
        .map(|s| line(format!("  {s}"), TEXT))
        .collect::<Vec<_>>();
    if matches!(app.job.as_ref().map(|j| &j.action), Some(Action::Demo(_)))
        && w >= 60
        && area.height >= 7
    {
        rows.push(line(
            "  Read the local canary report for this release.",
            MUTED,
        ));
    }
    rows.extend(
        wrap(&request.args, w - 6)
            .into_iter()
            .map(|s| line(format!("  {s}"), BLUE)),
    );
    let visible = (area.height as usize).saturating_sub(3);
    let max = rows.len().saturating_sub(visible);
    app.approval_scroll = app.approval_scroll.min(max);
    let mut content = rows
        .into_iter()
        .skip(app.approval_scroll)
        .take(visible)
        .collect::<Vec<_>>();
    let mut keys = vec![
        bold("  Y ", MINT),
        span(if w < 34 { "Allow  " } else { "Allow once   " }, TEXT),
        bold("N ", GOLD),
        span("Decline", TEXT),
    ];
    if max > 0 {
        keys.push(span(
            if w < 46 {
                " ↑↓"
            } else {
                "   ↑↓ Scroll"
            },
            MUTED,
        ));
    }
    if content.len() < visible {
        content.push(Line::default());
    }
    content.push(Line::from(keys));
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(GOLD))
        .title(bold(" MCP permission ", GOLD))
        .style(Style::default().bg(PANEL));
    frame.render_widget(Paragraph::new(content).block(block), area);
}

pub fn draw(frame: &mut Frame<'_>, app: &mut App<'_>) {
    let size = frame.area();
    frame.render_widget(
        Block::default().style(Style::default().bg(BG).fg(TEXT)),
        size,
    );
    if size.width < 29 || size.height < 10 {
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
    let bottom = size.height - 1;
    let (lines, cy, cx) = app.editor.rows(width as usize - 6);
    let asking = !app.approvals.is_empty();
    let composer_h = if asking {
        if app
            .approvals
            .front()
            .is_some_and(|request| request.args.width() + 6 >= width as usize)
        {
            (size.height / 2).clamp(6, 14)
        } else {
            (size.height / 3).clamp(6, 7)
        }
    } else {
        (lines.len() as u16).clamp(1, (size.height / 4).min(7)) + 2
    };
    let composer_y = bottom - composer_h;
    let top = y + 2;
    let choices = app.choices();
    let visible = (choices.len() as u16)
        .min(7)
        .min(composer_y.saturating_sub(top + 1));
    let has_hint = visible == 0 && !asking && composer_y > top + 3;
    let feed_bottom = composer_y.saturating_sub(visible + u16::from(has_hint));
    let pad = u16::from(feed_bottom > top + 4);
    feed(
        frame,
        app,
        Rect::new(x, top + pad, width, feed_bottom.saturating_sub(top + pad)),
    );
    if visible > 0 {
        let skip = (app.selected + 1).saturating_sub(visible as usize);
        for (i, (cmd, desc)) in choices.iter().enumerate().skip(skip).take(visible as usize) {
            let active = app.selected == i;
            let col = if width >= 60 { 23 } else { 14 };
            let bg = if active { SELECT } else { PANEL };
            let mut parts = vec![
                span(if active { " › " } else { "   " }, MINT),
                bold(
                    format!("{:<col$}", shorten(cmd, col - 1)),
                    if active { MINT } else { TEXT },
                ),
            ];
            if width > 33 {
                parts.push(span(shorten(desc, width as usize - col - 4), MUTED));
            }
            frame.render_widget(
                Paragraph::new(Line::from(parts)).style(Style::default().bg(bg)),
                row(x, composer_y - visible + (i - skip) as u16, width),
            );
        }
    } else if has_hint {
        let hint = if app.scroll > 0 && width < 50 {
            format!("  ↑ {} lines   PgDn", app.scroll)
        } else if app.scroll > 0 {
            format!("  ↑ {} lines above latest  ·  PgDn to return", app.scroll)
        } else if let Some(last) = app
            .entries
            .back()
            .filter(|e| e.kind == Kind::Decision && (width < 76 || size.height < 24))
        {
            let status = last.text.lines().next().unwrap_or("Review");
            if last.text.contains("declined") {
                format!("  {status} · MCP declined")
            } else {
                format!("  {status} · /trace")
            }
        } else if let Some(message) = &app.banner {
            format!("  {message}")
        } else if let Some(elapsed_time) = app.elapsed {
            let usage = app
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
            if usage > 0 {
                format!(
                    "  Last run  {}  ·  {usage} reported tokens  ·  /trace",
                    elapsed(elapsed_time)
                )
            } else {
                format!("  Last run  {}    /trace  details", elapsed(elapsed_time))
            }
        } else {
            String::new()
        };
        frame.render_widget(
            line(shorten(&hint, width as usize), MUTED),
            row(x, composer_y - 1, width),
        );
    }
    let composer = Rect::new(x, composer_y, width, composer_h);
    if asking {
        approval(frame, app, composer);
    } else {
        let busy = app.job.is_some();
        let border = if busy { LINE } else { MINT };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(border))
            .style(Style::default().bg(PANEL));
        frame.render_widget(block, composer);
        frame.render_widget(bold("›", border), row(x + 2, composer_y + 1, 1));
        let start = (cy + 1).saturating_sub(composer_h as usize - 2);
        if app.editor.text.is_empty() {
            let hint = if busy {
                "Esc to stop"
            } else if width < 46 {
                "Message or /"
            } else {
                "Send a message, or type / for commands"
            };
            frame.render_widget(line(hint, MUTED), row(x + 4, composer_y + 1, width - 6));
        } else {
            for (i, part) in lines
                .iter()
                .skip(start)
                .take(composer_h as usize - 2)
                .enumerate()
            {
                frame.render_widget(
                    line(part, TEXT),
                    row(x + 4, composer_y + 1 + i as u16, width - 6),
                );
            }
        }
        if !busy {
            frame.set_cursor_position((
                x + 4 + cx.min(width as usize - 6) as u16,
                composer_y + 1 + (cy - start) as u16,
            ));
        }
    }
    let help = if asking {
        "Requests default to decline"
    } else if visible > 0 && width < 55 {
        "↑↓ select   Enter choose"
    } else if visible > 0 {
        "↑↓ select   Tab complete   Enter choose   Esc close"
    } else if app.job.is_some() {
        "Esc stop   PgUp scroll"
    } else if width >= 70 {
        "↵ send   Ctrl+J newline   Ctrl+G agents   / help"
    } else if width >= 45 {
        "↵ send   Ctrl+J newline   / help"
    } else {
        "↵ send   / help"
    };
    let label = if asking {
        format!("{} pending", app.approvals.len())
    } else if app.shell.session.is_some() {
        "saved locally".to_owned()
    } else {
        app.shell
            .spec
            .model
            .clone()
            .unwrap_or_else(|| "in memory".into())
    };
    let left = help.width() as u16 + 2;
    frame.render_widget(line(format!(" {help}"), MUTED), row(x, bottom, width));
    if width > left + 10 {
        frame.render_widget(
            line(
                format!("{} ", shorten(&label, (width - left - 1) as usize)),
                MUTED,
            )
            .right_aligned(),
            row(x + left, bottom, width - left),
        );
    }
}
