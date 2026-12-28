use super::*;
use crossterm::event::{KeyCode, MouseEventKind};

/// The scroll position and approval state belong to a single invocation.
/// A newly queued request is never armed before its first draw.
#[derive(Default)]
pub(in crate::tui) struct Review {
    size: (u16, u16),
    rows: Vec<Row>,
    pinned: usize,
    offset: usize,
    page: usize,
}

impl Review {
    fn max_offset(&self) -> usize {
        self.rows.len().saturating_sub(self.page)
    }

    pub(in crate::tui) fn ready(&self) -> bool {
        self.page > 0 && self.offset == self.max_offset()
    }

    pub(in crate::tui) fn navigate(&mut self, code: KeyCode) {
        let step = self.page.saturating_sub(self.pinned);
        self.offset = match code {
            KeyCode::Up => self.offset.saturating_sub(1),
            KeyCode::Down => self.offset + 1,
            KeyCode::PageUp => self.offset.saturating_sub(step),
            KeyCode::PageDown => self.offset + step,
            KeyCode::Home => 0,
            KeyCode::End => self.max_offset(),
            _ => self.offset,
        }
        .min(self.max_offset());
    }

    pub(in crate::tui) fn wheel(&mut self, kind: MouseEventKind) {
        match kind {
            MouseEventKind::ScrollUp => self.offset = self.offset.saturating_sub(3),
            MouseEventKind::ScrollDown => self.offset = (self.offset + 3).min(self.max_offset()),
            _ => {}
        }
    }
}

pub(super) fn height(app: &mut App<'_>, width: u16, height: u16) -> u16 {
    let request = app.approvals.front_mut().unwrap();
    let review = &mut request.review;
    if review.size != (width, height) {
        review.size = (width, height);
        review.offset = 0;
        let w = width as usize - 6;
        let question = format!("Allow {} to call {}?", request.agent, request.tool);
        review.rows = wrap(&question, w)
            .iter()
            .map(|s| line(format!("  {s}"), TEXT))
            .collect();
        let limit = (height.saturating_sub(6) as usize).clamp(3, 12);
        review.pinned = review.rows.len();
        if review.pinned >= limit {
            // Keep a short identity visible while the full names scroll.
            let agent = shorten(&request.agent, w / 3);
            let tool = shorten(&request.tool, w - agent.width() - 3);
            review
                .rows
                .insert(0, line(format!("  {agent} → {tool}"), TEXT));
            review.pinned = 1;
        }
        if matches!(app.job.as_ref().map(|j| &j.action), Some(Action::Demo(_)))
            && width >= 60
            && height >= 18
        {
            review.rows.push(line(
                "  Read the local canary report for this release.",
                MUTED,
            ));
        }
        // Prose wrapping trims whitespace. Keep every character of the JSON,
        // including spaces at a line break inside an argument value.
        review
            .rows
            .extend(cell_chunks(&request.args, w).map(|s| line(format!("  {s}"), BLUE)));
        let gap = usize::from(height >= 17);
        review.page = (review.rows.len() + gap).clamp(3, limit);
    }
    (review.page + 3) as u16
}

pub(super) fn draw(frame: &mut Frame<'_>, app: &App<'_>, area: Rect) {
    let review = &app.approvals.front().unwrap().review;
    let w = area.width as usize;
    let mut content: Vec<_> = review
        .rows
        .iter()
        .take(review.pinned)
        .chain(review.rows[review.pinned + review.offset..].iter())
        .take(review.page)
        .cloned()
        .collect();
    content.resize_with(review.page, Line::default);
    let mut keys = if review.ready() {
        vec![
            bold("  Y ", MINT),
            span(if w < 31 { "Allow  " } else { "Allow once   " }, TEXT),
        ]
    } else {
        vec![
            bold("  ↓ ", BLUE),
            span(if w < 44 { "Review  " } else { "Review more   " }, TEXT),
        ]
    };
    keys.extend([bold("N ", GOLD), span("Decline", TEXT)]);
    if review.max_offset() > 0 && w >= 50 {
        keys.push(span(
            format!(
                "   {}–{} of {}",
                review.offset + 1,
                review.offset + review.page - review.pinned,
                review.rows.len() - review.pinned
            ),
            MUTED,
        ));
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
