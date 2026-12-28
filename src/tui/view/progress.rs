use super::*;

/// Summarize just the current stage. Full events, including past stages,
/// remain available through /trace and the original JSON output.
pub(super) fn rows(app: &App<'_>, width: usize) -> Vec<Row> {
    let Some(job) = &app.job else { return vec![] };
    let t = job.start.elapsed();
    let spinner = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    let spin = spinner[(t.as_millis() / 100) as usize % spinner.len()];
    // Use the declared plan for membership and handoffs. Event details are
    // presentation strings and may include several agents or a stage number.
    let mut stages = app.events.rsplit(|e| e.kind == "stage");
    let current = stages.next().unwrap_or_default();
    let number = stages.count();
    let mut rows = vec![];
    let names = if let Some(members) = number.checked_sub(1).and_then(|i| job.stages.get(i)) {
        let mut title = vec![bold(
            format!(" Stage {number} of {}", job.stages.len()),
            TEXT,
        )];
        if app.approvals.is_empty() {
            title.push(span(format!("  ·  {}", elapsed(t)), MUTED));
        }
        if let Some(next) = job.stages.get(number) {
            let handoff = format!("   Next → {}", next.join(" + "));
            if title.iter().map(Span::width).sum::<usize>() + handoff.width() <= width {
                title.push(span(handoff, BLUE));
            }
        }
        rows.push(Line::from(title));
        members.as_slice()
    } else if job.action.is_chat() {
        std::slice::from_ref(&app.shell.name)
    } else {
        return vec![line(format!(" {spin} Preparing workflow"), MUTED)];
    };

    let col = names
        .iter()
        .map(|s| s.width())
        .max()
        .unwrap_or(0)
        .min(width / 3);
    for (i, name) in names.iter().enumerate() {
        if names[..i].contains(name) {
            continue;
        }
        let count = names.iter().filter(|&s| s == name).count();
        let events = current.iter().filter(|e| &e.agent == name);
        let last = events
            .clone()
            .rev()
            .find(|e| !matches!(e.kind.as_str(), "usage" | "output"));
        let done = events.clone().filter(|e| e.kind == "finished").count();
        let (icon, tint, status) = if count > 1 {
            (
                if done == count { "✓" } else { spin },
                MINT,
                format!("{done}/{count} done"),
            )
        } else {
            match last.map(|e| (e.kind.as_str(), &e.detail)) {
                Some(("finished", duration)) => ("✓", MINT, format!("Done · {duration}")),
                Some(("requested", _)) => ("?", GOLD, "Approval needed".into()),
                Some(("approved", tool)) => (spin, BLUE, format!("Running {tool}")),
                Some(("denied", _)) => (spin, GOLD, "Tool declined".into()),
                Some(("tool_result", _)) => (spin, MINT, "Reading result".into()),
                Some(("tool_error", _)) => ("!", GOLD, "Tool error".into()),
                Some(("input_required", _)) => ("?", GOLD, "Input needed".into()),
                _ => (spin, BLUE, "Working".into()),
            }
        };
        let mut parts = vec![
            bold(format!(" {icon} "), tint),
            bold(format!("{:<col$}  ", shorten(name, col)), TEXT),
        ];
        let available = width.saturating_sub(col + 6);
        let mut detail = status;
        if job.action.is_chat() {
            detail.push_str(&format!(" · {}", elapsed(t)));
        } else if let Some(source) = app
            .events
            .iter()
            .rev()
            .find(|e| &e.agent == name && e.kind == "discovered")
            .or_else(|| events.clone().find(|e| e.kind == "started"))
        {
            let transport = source.detail.split(" · ").next().unwrap_or_default();
            if transport.width() + 4 + detail.width() <= available {
                detail = format!("{transport}  ·  {detail}");
            }
        }
        parts.push(span(shorten(&detail, available), MUTED));
        rows.push(Line::from(parts));
    }
    rows
}
