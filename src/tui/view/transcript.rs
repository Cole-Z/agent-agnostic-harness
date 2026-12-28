use super::*;

#[derive(Clone, Copy)]
enum Format {
    Title(Kind),
    Body(Kind),
    Heading,
    Code,
    Language,
    Blank,
}

/// One contiguous string and one byte offset per row. Allocating a styled
/// Ratatui Line per row is expensive for long logs full of short lines.
#[derive(Default)]
pub(in crate::tui) struct Transcript {
    pub(super) width: usize,
    entries: usize,
    text: String,
    rows: Vec<(usize, Format)>,
}

impl Transcript {
    fn push(&mut self, text: &str, format: Format) {
        self.text.push_str(text);
        self.rows.push((self.text.len(), format));
    }

    pub(super) fn len(&self) -> usize {
        self.rows.len()
    }

    pub(super) fn append(&mut self, text: &str, kind: Kind) {
        let width = self.width.saturating_sub(2);
        let mut fence = None;
        for raw in text.split('\n') {
            if kind == Kind::Agent {
                if let Some(mark) = fence {
                    if raw.trim_end() == mark {
                        fence = None;
                        continue;
                    }
                } else if let Some(mark) = ["```", "~~~"].into_iter().find(|m| raw.starts_with(m)) {
                    fence = Some(mark);
                    let label = raw[mark.len()..].trim();
                    if !label.is_empty() {
                        self.push(&shorten(label, width), Format::Language);
                    }
                    continue;
                }
            }
            if fence.is_some() {
                for chunk in cell_chunks(&raw.replace('\t', "    "), width) {
                    self.push(chunk, Format::Code);
                }
                continue;
            }
            let (format, content) = if raw.is_empty() {
                (Format::Blank, raw)
            } else if kind == Kind::Agent
                && raw.starts_with('#')
                && raw.trim_start_matches('#').starts_with(' ')
            {
                (Format::Heading, raw.trim_start_matches('#').trim_start())
            } else {
                (Format::Body(kind), raw)
            };
            if content.len() <= width {
                self.push(content, format);
            } else {
                for chunk in textwrap::wrap(content, width) {
                    self.push(&chunk, format);
                }
            }
        }
    }

    pub(super) fn visible(&self, start: usize, count: usize) -> Vec<Row> {
        let mut offset = if start == 0 {
            0
        } else {
            self.rows[start - 1].0
        };
        self.rows
            .iter()
            .skip(start)
            .take(count)
            .map(|&(end, format)| {
                let data = &self.text[offset..end];
                offset = end;
                match format {
                    Format::Blank => Line::default(),
                    Format::Title(kind) => title(data, kind),
                    Format::Heading => Line::from(bold(format!("  {data}"), TEXT)),
                    Format::Code => Line::from(vec![span("│ ", LINE), span(data, BLUE)]),
                    Format::Language => line(format!("  {data}"), MUTED),
                    Format::Body(kind) => body(data, kind),
                }
            })
            .collect()
    }
}

fn title(text: &str, kind: Kind) -> Row {
    let (symbol, color) = match kind {
        Kind::User => ("›", BLUE),
        Kind::Agent | Kind::Decision => ("◆", MINT),
        Kind::Note => ("•", GOLD),
        Kind::Error => ("!", RED),
        Kind::Trace => ("↳", MUTED),
    };
    Line::from(bold(format!("{symbol} {text}"), color))
}

fn body(chunk: &str, kind: Kind) -> Row {
    let color = match kind {
        Kind::Error => RED,
        Kind::Trace => MUTED,
        Kind::Decision if chunk.starts_with("SHIP") => MINT,
        Kind::Decision if chunk.starts_with("HOLD") => GOLD,
        _ => TEXT,
    };
    let mut spans = vec![span("  ", LINE)];
    if kind == Kind::Decision && matches!(color, MINT | GOLD) {
        spans.push(bold(chunk, color));
    } else if kind == Kind::Decision
        && (chunk.starts_with("metrics   ") || chunk.starts_with("tests     "))
    {
        let (name, report) = chunk.split_at(10);
        let (status, detail) = report.split_at(report.find(' ').unwrap_or(report.len()));
        let tint = match status {
            "PASS" => MINT,
            "FAIL" => RED,
            _ => GOLD,
        };
        spans.extend([span(name, MUTED), bold(status, tint), span(detail, TEXT)]);
    } else if kind == Kind::Agent && chunk.contains("**") {
        let mut tail = chunk;
        while let Some((prefix, rest)) = tail.split_once("**") {
            let Some((strong, after)) = rest.split_once("**") else {
                break;
            };
            if strong.is_empty() || strong.trim() != strong {
                break;
            }
            spans.push(span(prefix, color));
            spans.push(bold(strong, color));
            tail = after;
        }
        spans.push(span(tail, color));
    } else {
        spans.push(span(chunk, color));
    }
    Line::from(spans)
}

pub(super) fn feed(frame: &mut Frame<'_>, app: &mut App<'_>, area: Rect) {
    if area.height == 0 {
        return;
    }
    if app.entries.is_empty() && app.job.is_none() {
        welcome(frame, app, area);
        return;
    }
    let layout = &mut app.transcript;
    if layout.width != area.width as usize {
        *layout = Transcript {
            width: area.width as usize,
            ..Transcript::default()
        };
    }
    for entry in app.entries.iter().skip(layout.entries) {
        if layout.len() > 0 {
            layout.push("", Format::Blank);
        }
        layout.push(&entry.title, Format::Title(entry.kind));
        layout.append(&entry.text, entry.kind);
    }
    layout.entries = app.entries.len();
    app.max_scroll = layout.len().saturating_sub(area.height as usize);
    app.scroll = app.scroll.min(app.max_scroll);
    let visible = layout.visible(app.max_scroll - app.scroll, area.height as usize);
    frame.render_widget(Paragraph::new(visible), area);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_keep_every_character_when_the_status_wraps() {
        let report = "tests     PASS · 128 of 128 tests passed, including checkout retries.";
        for width in 27..=112 {
            let mut layout = Transcript {
                width,
                ..Transcript::default()
            };
            layout.append(report, Kind::Decision);
            let rows = layout.visible(0, layout.len());
            assert!(rows.iter().all(|r| r.width() <= width));
            let value = rows
                .iter()
                .map(|r| r.to_string().trim().to_owned())
                .collect::<Vec<_>>()
                .join(" ");
            assert_eq!(value, report);
        }
    }
}
