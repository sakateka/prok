use crate::app::{App, Focus, PopupRow};
use crate::{
    navigation::{Candidate, Operation},
    preview::Preview,
    source::{CapturedSource, ComparedSide},
    theme::Theme,
};
use anyhow::Result;
use crossterm::{
    event::{
        self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind, KeyModifiers,
        KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    Frame, Terminal,
    backend::CrosstermBackend,
    buffer::Buffer,
    layout::{Constraint, Direction, Layout, Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, BorderType, Borders, Clear, List, ListItem, ListState, Paragraph, Row, Table, Wrap,
    },
};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

fn cursorline_style() -> Style {
    Style::default()
        .underline_color(Color::Rgb(50, 50, 50))
        .add_modifier(Modifier::UNDERLINED)
}

fn clip_name(name: &str, width: usize) -> String {
    if name.width() <= width {
        return name.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let left_budget = width.saturating_sub(1).div_ceil(2);
    let right_budget = width.saturating_sub(1) / 2;
    fn take(parts: Vec<&str>, budget: usize) -> Vec<&str> {
        let mut used = 0;
        parts
            .into_iter()
            .take_while(|part| {
                used += part.width();
                used <= budget
            })
            .collect::<Vec<_>>()
    }
    let left = take(name.graphemes(true).collect(), left_budget).concat();
    let mut right = take(name.graphemes(true).rev().collect(), right_budget);
    right.reverse();
    format!("{left}…{}", right.concat())
}

fn file_row(
    item: &crate::git::Item,
    state: (bool, bool),
    width: usize,
    show_stats: bool,
    comment: Option<bool>,
    note: Option<&'static str>,
    theme: &crate::theme::Theme,
) -> Line<'static> {
    use crate::git::Statistics;
    let (reviewed, selected) = state;
    let name = item.name();
    let show_comment = comment.is_some() && width >= 4;
    let show_note = note.is_some() && width >= 4 + usize::from(show_comment) * 2;
    let icon_cells = 2 * (usize::from(show_comment) + usize::from(show_note));
    let icon_width = icon_cells + usize::from(icon_cells > 0 && width > icon_cells + 2);
    let available = width.saturating_sub(2 + icon_width);
    let statistics = item.statistics();
    let label = match statistics {
        Statistics::Text {
            additions,
            deletions,
        } => (additions + deletions).to_string(),
        Statistics::Binary => "binary".into(),
        Statistics::Unavailable => "unavailable".into(),
    };
    // Preserve the label and markers first; long names and graphs yield space.
    let name_minimum = name.width().min(12);
    let show_stats = show_stats && available >= usize::from(!name.is_empty()) + 2 + label.width();
    let graph_width = if show_stats {
        available
            .saturating_sub(name_minimum + 3 + label.width())
            .min(12)
    } else {
        0
    };
    let (plus, minus) = match statistics {
        Statistics::Text {
            additions,
            deletions,
        } if additions + deletions > 0 => {
            let cells = graph_width.min(additions + deletions);
            let plus = if additions == 0 {
                0
            } else if deletions == 0 {
                cells
            } else if cells >= 2 {
                (cells as u128 * additions as u128 / (additions + deletions) as u128)
                    .clamp(1, (cells - 1) as u128) as usize
            } else {
                usize::from(additions >= deletions) * cells
            };
            (plus, cells - plus)
        }
        _ => (0, 0),
    };
    let suffix_width = if show_stats {
        2 + label.width()
            + if plus + minus > 0 {
                1 + plus + minus
            } else {
                0
            }
    } else {
        0
    };
    let name_width = available.saturating_sub(suffix_width);
    let displayed_name = if name.width() <= name_width {
        name
    } else if item.old_path != item.new_path && name_width >= 9 {
        let old = crate::git::visible_name(&item.old_path);
        let new = crate::git::visible_name(&item.new_path);
        let old_width = (name_width - 3) / 2;
        format!(
            "{} → {}",
            clip_name(&old, old_width),
            clip_name(&new, name_width - 3 - old_width)
        )
    } else {
        clip_name(&name, name_width)
    };
    let padding = available.saturating_sub(displayed_name.width() + suffix_width);
    let mut spans = vec![
        Span::styled(
            if reviewed { "+ " } else { "- " },
            Style::default().fg(if reviewed {
                theme.reviewed_mark
            } else {
                theme.pending_mark
            }),
        ),
        Span::styled(
            displayed_name,
            Style::default()
                .fg(if reviewed {
                    theme.reviewed_name
                } else {
                    theme.pending_name
                })
                .patch(if selected {
                    theme.selection
                } else {
                    Style::default()
                }),
        ),
    ];
    spans.push(Span::raw(" ".repeat(padding)));
    if icon_width > 0 {
        if icon_width > icon_cells {
            spans.push(Span::raw(" "));
        }
        if let Some(marker) = note.filter(|_| show_note) {
            spans.push(Span::styled(marker, Style::default().fg(theme.comment)));
        }
        if show_comment {
            spans.push(Span::styled("💬", comment_style(comment.unwrap(), theme)));
        }
    }
    if show_stats {
        spans.push(Span::raw(format!("  {label}")));
        if plus + minus > 0 {
            spans.push(Span::raw(" "));
            spans.push(Span::styled(
                "+".repeat(plus),
                Style::default().fg(theme.stat_plus),
            ));
            spans.push(Span::styled(
                "-".repeat(minus),
                Style::default().fg(theme.stat_minus),
            ));
        }
    }
    Line::from(spans)
}

fn comment_style(outdated: bool, theme: &crate::theme::Theme) -> Style {
    if outdated {
        Style::default()
            .fg(theme.comment_outdated)
            .add_modifier(Modifier::DIM)
    } else {
        Style::default().fg(theme.comment)
    }
}

/// One-line sum of every captured item's statistics, e.g. `Σ +3 −0 · 1 binary`.
fn totals_line(
    items: &[crate::git::Item],
    current: usize,
    theme: &crate::theme::Theme,
) -> Line<'static> {
    use crate::git::Statistics;
    let (mut additions, mut deletions, mut binary, mut unavailable) = (0usize, 0usize, 0, 0);
    for item in items {
        match item.statistics() {
            Statistics::Text {
                additions: added,
                deletions: removed,
            } => {
                additions = additions.saturating_add(added);
                deletions = deletions.saturating_add(removed);
            }
            Statistics::Binary => binary += 1,
            Statistics::Unavailable => unavailable += 1,
        }
    }
    let neutral = Style::default().fg(theme.metrics);
    let mut spans = vec![
        Span::styled("Σ ", neutral),
        Span::styled(
            format!("+{additions}"),
            Style::default().fg(theme.stat_plus),
        ),
        Span::raw(" "),
        Span::styled(
            format!("−{deletions}"),
            Style::default().fg(theme.stat_minus),
        ),
    ];
    if let Some(item) = items.get(current) {
        spans.push(Span::styled(" current ", neutral));
        match item.statistics() {
            Statistics::Text {
                additions,
                deletions,
            } => {
                spans.push(Span::styled(
                    format!("+{additions}"),
                    Style::default().fg(theme.stat_plus),
                ));
                spans.push(Span::raw(" "));
                spans.push(Span::styled(
                    format!("−{deletions}"),
                    Style::default().fg(theme.stat_minus),
                ));
            }
            Statistics::Binary => spans.push(Span::styled("binary", neutral)),
            Statistics::Unavailable => spans.push(Span::styled("unavailable", neutral)),
        }
    }
    if binary > 0 {
        spans.push(Span::styled(format!(" · {binary} binary"), neutral));
    }
    if unavailable > 0 {
        spans.push(Span::styled(
            format!(" · {unavailable} unavailable"),
            neutral,
        ));
    }
    Line::from(spans)
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    let areas = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(0),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(frame.area());
    let original = app.capture.unavailable.is_some();
    app.file_area = ratatui::layout::Rect::default();
    app.preview_area = ratatui::layout::Rect::default();
    app.popup_area = Rect::default();
    app.popup_rows.clear();
    if !app.popup_navigation() {
        // Highlighted popup views live only while gd/gr results show.
        app.popup_views.clear();
    }
    let panels = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(if app.preview.is_some() && !original {
            vec![Constraint::Percentage(30), Constraint::Percentage(70)]
        } else {
            vec![Constraint::Percentage(100)]
        })
        .split(areas[0]);
    if !original {
        // Per-file statistics appear only while no preview is open.
        let show_stats = app.preview.is_none();
        let items: Vec<_> = app
            .capture
            .items
            .iter()
            .zip(&app.marks)
            .enumerate()
            .map(|(index, (item, reviewed))| {
                let comment = app
                    .comments
                    .for_item(item)
                    .map(|(_, comment)| comment.outdated)
                    .reduce(|a, b| a && b);
                let note = if app.agent.has_notes(index) {
                    Some("AI")
                } else {
                    app.notes.for_item(item).next().map(|_| "📝")
                };
                ListItem::new(file_row(
                    item,
                    (*reviewed, index == app.selected),
                    panels[0]
                        .width
                        .saturating_sub(if comment.is_some() || note.is_some() {
                            2
                        } else {
                            4
                        }) as usize,
                    show_stats,
                    comment,
                    note,
                    &app.theme,
                ))
            })
            .collect();
        let block = Block::default()
            .borders(Borders::ALL)
            .title(if app.capture.items.is_empty() {
                "Files — no changes"
            } else {
                "Files"
            })
            .border_style(Style::default().fg(if app.focus == Focus::Files {
                app.theme.border_focused
            } else {
                app.theme.border_unfocused
            }));
        let inner = block.inner(panels[0]);
        frame.render_widget(block, panels[0]);
        // The bottom inner row is reserved for the totals line whether or not
        // a diff is open, so the list height (and hit-testing) never changes
        // on open/close.
        let mut list_area = inner;
        if !app.capture.items.is_empty() && inner.height >= 2 {
            list_area.height -= 1;
            frame.render_widget(
                Paragraph::new(totals_line(&app.capture.items, app.selected, &app.theme)),
                Rect::new(inner.x, inner.y + list_area.height, inner.width, 1),
            );
        }
        let files = List::new(items)
            .highlight_style(app.theme.selection)
            .highlight_symbol("› ");
        let mut selection = ListState::default();
        app.file_area = list_area;
        *selection.offset_mut() = app.file_offset;
        frame.render_stateful_widget(files, list_area, &mut selection);
        app.file_offset = selection.offset();
        if app.cursorline && app.selected >= app.file_offset {
            let offset = app.selected - app.file_offset;
            if offset < list_area.height as usize {
                frame.buffer_mut().set_style(
                    Rect::new(list_area.x, list_area.y + offset as u16, list_area.width, 1),
                    cursorline_style(),
                );
            }
        }
    }
    let mut agent_here = false;
    if app.preview.is_some() {
        let area = if original { panels[0] } else { panels[1] };
        let inner = Block::default().borders(Borders::ALL).inner(area);
        let mut content = inner;
        content.height = content.height.saturating_sub(1);
        let status_area = ratatui::layout::Rect::new(
            inner.x,
            inner.y + content.height,
            inner.width,
            inner.height.min(1),
        );
        let markers = app.comment_markers();
        let notes = app.note_markers();
        // Reserve the AI gutter before the first reply so a late answer cannot reflow code.
        let agent_gutter = app.agent.config.enabled && app.file_diff_open();
        let marker_width = 2
            * (u16::from(markers.is_some()) + u16::from(notes.is_some()) + u16::from(agent_gutter));
        let mut text_area = content;
        text_area.width = text_area.width.saturating_sub(marker_width);
        app.preview_area = text_area;
        app.layout_preview(text_area.height as usize, text_area.width as usize);
        let preview = app.preview.as_ref().expect("preview exists");
        let agent_rows = app.agent_patch_rows();
        let delta = app.review_delta();
        let agent_note = |row: usize| {
            let patch_row = (*agent_rows.as_ref()?.get(row)?)?;
            app.agent.note(app.selected, patch_row)
        };
        let visual_top = if app.wrap { app.visual_top() } else { app.top };
        let rows: Vec<_> = (0..app.viewport.0)
            .filter_map(|offset| {
                if app.wrap {
                    preview
                        .visual_segment(visual_top + offset, app.viewport.1)
                        .map(|(row, start, _)| (row, start))
                } else {
                    (app.top + offset < preview.row_count()).then_some((app.top + offset, app.left))
                }
            })
            .collect();
        let mut lines: Vec<_> = rows
            .iter()
            .filter_map(|&(row, left)| {
                preview
                    .visible_with_delta(row, left, 1, app.viewport.1, delta)
                    .into_iter()
                    .next()
            })
            .collect();
        // The match under the cursor is drawn over the ordinary match colors.
        if let Some(current) = preview.search.as_ref().and_then(|search| {
            if search.lazy {
                search.current_lazy(preview, app.cursor)
            } else {
                search.current(app.cursor)
            }
        }) {
            for (line, &(row, left)) in lines.iter_mut().zip(&rows) {
                if row != current.row {
                    continue;
                }
                let mut column = left;
                for span in &mut line.spans {
                    let end = column + span.width();
                    if column < current.end && end > current.start {
                        span.style = span.style.patch(app.theme.current_match);
                    }
                    column = end;
                }
            }
        }
        if let Some((first, last)) = app.selected_rows() {
            // Characterwise selections cover inclusive cells; linewise whole rows.
            let cells = app.selected_cells();
            for (offset, line) in lines.iter_mut().enumerate() {
                let (row, left) = rows[offset];
                if !(first..=last).contains(&row) {
                    continue;
                }
                let (from, to) = match cells {
                    Some((start, end)) => (
                        if row == start.0 { start.1 } else { 0 },
                        if row == end.0 { end.1 } else { usize::MAX },
                    ),
                    None => (0, usize::MAX),
                };
                if line.spans.is_empty() {
                    if from <= left && left <= to {
                        line.spans.push(Span::styled(" ", app.theme.selection));
                    }
                    continue;
                }
                let mut column = left;
                for span in &mut line.spans {
                    let end = column + span.width();
                    if column <= to && end > from {
                        span.style = span.style.patch(app.theme.selection);
                    }
                    column = end;
                }
            }
        }
        let cursor_visual = if app.wrap {
            preview
                .visual_position(app.cursor.0, app.cursor.1, app.viewport.1)
                .0
        } else {
            app.cursor.0
        };
        let cursor_marker = |offset: usize| {
            app.cursorline
                && app.focus == Focus::Preview
                && rows
                    .get(offset)
                    .is_some_and(|(row, _)| *row == app.cursor.0)
                && if app.wrap {
                    visual_top + offset == cursor_visual
                } else {
                    true
                }
        };
        frame.render_widget(
            Block::default()
                .borders(Borders::ALL)
                .title(if original {
                    "Original Git output — file actions disabled"
                } else {
                    preview.title.as_deref().unwrap_or("Diff")
                })
                .border_style(Style::default().fg(if app.focus == Focus::Preview {
                    app.theme.border_focused
                } else {
                    app.theme.border_unfocused
                })),
            area,
        );
        frame.render_widget(Paragraph::new(lines), text_area);
        if let Some(markers) = &markers
            && content.width >= 2
        {
            for offset in 0..app.viewport.0 {
                if let Some(Some(index)) = rows.get(offset).and_then(|(row, _)| markers.get(*row)) {
                    let outdated = app.comments.comments[*index].outdated;
                    frame.buffer_mut().set_string(
                        content.x + content.width - 2,
                        content.y + offset as u16,
                        "💬",
                        if cursor_marker(offset) {
                            comment_style(outdated, &app.theme)
                                .remove_modifier(Modifier::DIM)
                                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
                        } else {
                            comment_style(outdated, &app.theme)
                        },
                    );
                }
            }
        }
        if let Some(notes) = &notes
            && content.width >= marker_width
        {
            for offset in 0..app.viewport.0 {
                if rows
                    .get(offset)
                    .and_then(|(row, _)| notes.get(*row))
                    .copied()
                    .unwrap_or(false)
                {
                    let has_comment = rows
                        .get(offset)
                        .and_then(|(row, _)| markers.as_ref().and_then(|markers| markers.get(*row)))
                        .is_some_and(Option::is_some);
                    let right = if has_comment { 4 } else { 2 };
                    frame.buffer_mut().set_string(
                        content.x + content.width - right,
                        content.y + offset as u16,
                        "📝",
                        if cursor_marker(offset) {
                            Style::default()
                                .fg(app.theme.comment)
                                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
                        } else {
                            Style::default().fg(app.theme.comment)
                        },
                    );
                }
            }
        }
        if agent_rows.is_some() && content.width >= marker_width {
            for (offset, &(row, _)) in rows.iter().enumerate() {
                if agent_note(row).is_some() {
                    let style = Style::default()
                        .fg(app.theme.border_focused)
                        .add_modifier(Modifier::BOLD);
                    frame.buffer_mut().set_string(
                        content.right() - marker_width,
                        content.y + offset as u16,
                        "AI",
                        style,
                    );
                }
            }
        }
        if let Some(offset) = (0..rows.len()).find(|&offset| cursor_marker(offset)) {
            frame.buffer_mut().set_style(
                Rect::new(content.x, content.y + offset as u16, content.width, 1),
                cursorline_style(),
            );
        }
        let total = preview.row_count();
        let (row, column) = if total == 0 {
            (0, 0)
        } else {
            (app.cursor.0 + 1, app.cursor.1 + 1)
        };
        let visual_total = if app.wrap {
            preview.visual_rows(app.viewport.1)
        } else {
            total
        };
        let scroll = if visual_total <= app.viewport.0 {
            "All".to_owned()
        } else if visual_top == 0 {
            "Top".to_owned()
        } else if visual_top >= visual_total.saturating_sub(app.viewport.0) {
            "Bot".to_owned()
        } else {
            format!("{}%", visual_top * 100 / (visual_total - app.viewport.0))
        };
        frame.render_widget(
            Paragraph::new(format!("{total} lines  {row}:{column}  {scroll}"))
                .style(Style::default().fg(app.theme.metrics)),
            status_area,
        );
        if app.help.is_none()
            && !app.popup_navigation()
            && app.focus == Focus::Preview
            && total > 0
            && app.viewport.0 > 0
            && app.viewport.1 > 0
        {
            let (row, column) = if app.wrap {
                let (row, column) =
                    preview.visual_position(app.cursor.0, app.cursor.1, app.viewport.1);
                (row.saturating_sub(visual_top), column)
            } else {
                (
                    app.cursor.0.saturating_sub(app.top),
                    app.cursor.1.saturating_sub(app.left),
                )
            };
            let cursor = Position::new(text_area.x + column as u16, text_area.y + row as u16);
            frame.set_cursor_position(cursor);
            if !app.agent.dismissed
                && app.editor.is_none()
                && app.notes_popup.is_none()
                && app.palette.is_none()
                && app.command.is_none()
                && app.search_prompt.is_none()
                && app.selection.is_none()
            {
                let row = app.cursor.0;
                let ai = agent_note(row);
                agent_here = ai.is_some();
                let comment = markers
                    .as_ref()
                    .and_then(|rows| rows[row])
                    .map(|index| &app.comments.comments[index]);
                let note_line = match notes.as_ref().and_then(|rows| rows.get(row)) {
                    Some(true) => preview.locations[row].1,
                    _ => None,
                };
                if app.virtualtext && (comment.is_some() || note_line.is_some() || agent_here) {
                    draw_virtual_text(frame, app, cursor, comment, note_line, ai);
                }
            }
        }
    }
    let prompt = app.navigation.as_ref().filter(|n| n.editing).map(|n| {
        format!(
            "Search/outline: {}_ (Enter searches both sides; Escape returns)",
            n.query
        )
    });
    let omission = app
        .preview
        .as_ref()
        .and_then(|p| p.reason.as_deref())
        .and_then(|reason| {
            reason
                .split("; ")
                .find(|note| note.starts_with("Display omitted"))
        });
    if let Some(command) = &app.command {
        // The command line owns the status row and the terminal cursor.
        draw_prompt(frame, areas[1], &format!(":{}", command.text));
    } else if let Some(search) = &app.search_prompt {
        // So does the live search prompt; its match summary follows the cursor.
        let column = draw_prompt(frame, areas[1], &format!("/{}", search.query));
        let rest = (areas[1].width as usize).saturating_sub(column + 3);
        if !search.summary.is_empty() && rest > 0 {
            frame.render_widget(
                Paragraph::new(search.summary.as_str())
                    .style(Style::default().fg(app.theme.metrics)),
                Rect::new(
                    areas[1].x + column as u16 + 3,
                    areas[1].y,
                    rest as u16,
                    areas[1].height.min(1),
                ),
            );
        }
    } else {
        let status = prompt.as_deref().or(omission).unwrap_or(app.status.trim());
        frame.render_widget(Paragraph::new(status), areas[1]);
    }
    let legend = if app.agent.running() {
        format!(
            "Agent running · {} · :agent cancel",
            app.agent.config.label()
        )
    } else if app.command.as_ref().is_some_and(|command| {
        matches!(
            command.text.split_whitespace().next(),
            Some("ask" | "review")
        )
    }) {
        app.agent_status()
    } else if agent_here {
        use crate::keybindings::Action;
        let mut hints = [
            (Action::ShowNotes, "read"),
            (Action::ReplyAgent, "follow up"),
            (Action::Comment, "edit comment"),
        ]
        .into_iter()
        .filter_map(|(action, hint)| {
            let key = app.bindings.short_label(action);
            (!key.is_empty()).then(|| format!("{key} {hint}"))
        })
        .collect::<Vec<_>>();
        if app.virtualtext {
            hints.push("esc hide".into());
        }
        format!("AI · {}", hints.join(" · "))
    } else {
        app.bindings.legend()
    };
    frame.render_widget(Paragraph::new(legend), areas[2]);
    if app.popup_navigation() {
        draw_navigation_popup(frame, app);
    }
    if let Some(palette) = &app.palette {
        draw_palette(frame, palette, &app.theme);
    }
    if let Some(editor) = &mut app.editor {
        draw_editor(frame, editor, &app.theme);
    }
    if let Some(popup) = &mut app.notes_popup {
        draw_notes(frame, popup, &app.theme);
    }
    if app.help.is_some() {
        draw_help(frame, app);
    }
}

/// Draw a one-row text prompt that owns the terminal cursor at its end,
/// keeping the end visible; returns the cursor column within `area`.
fn draw_prompt(frame: &mut Frame, area: Rect, text: &str) -> usize {
    let width = text.width();
    let available = area.width as usize;
    let skip = width.saturating_sub(available.saturating_sub(1));
    let mut shown = String::new();
    let mut cells = 0;
    for grapheme in text.graphemes(true) {
        if cells >= skip {
            shown.push_str(grapheme);
        }
        cells += grapheme.width();
    }
    let column = shown.width().min(available.saturating_sub(1));
    frame.render_widget(Paragraph::new(shown), area);
    if area.width > 0 {
        frame.set_cursor_position((area.x + column as u16, area.y));
    }
    column
}

/// How the gd/gr popup shares its inner area between the list and the preview.
#[derive(Clone, Copy, PartialEq)]
enum PopupSplit {
    ListOnly,
    /// List left, preview right of a vertical rule.
    Side,
    /// List on top, preview below a rule row that carries its title.
    Stacked,
}

/// Emphasis of the navigated symbol in result rows and the preview.
fn symbol_emphasis() -> Modifier {
    Modifier::BOLD | Modifier::UNDERLINED
}

/// Zero-based scalar columns of the candidate's symbol.
fn symbol_columns(candidate: &Candidate) -> std::ops::Range<usize> {
    let col = candidate.tag.col as usize;
    col..col.saturating_add(candidate.tag.len as usize)
}

fn digits(value: u64) -> usize {
    value.checked_ilog10().map_or(1, |log| log as usize + 1)
}

/// Replace a border line cell with a junction where an inner rule meets it.
fn junction(buffer: &mut Buffer, (x, y): (u16, u16), line: &str, joint: &str) {
    if buffer.area.contains(Position::new(x, y)) && buffer[(x, y)].symbol() == line {
        buffer[(x, y)].set_symbol(joint);
    }
}

/// Nerd Font file icon by extension for gd/gr popup file headers.
fn file_icon(path: &[u8]) -> &'static str {
    let name = path.rsplit(|byte| *byte == b'/').next().unwrap_or(path);
    let name = String::from_utf8_lossy(name).to_lowercase();
    match name.rsplit_once('.').map_or("", |(_, extension)| extension) {
        "rs" => "\u{e7a8}",
        "c" | "h" => "\u{e61e}",
        "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" => "\u{e61d}",
        "go" => "\u{e627}",
        "zig" => "\u{e6a9}",
        "py" | "pyi" => "\u{e606}",
        "sh" | "bash" | "zsh" => "\u{e795}",
        "yaml" | "yml" => "\u{e6a8}",
        "json" => "\u{e60b}",
        "toml" => "\u{e6b2}",
        "md" | "markdown" => "\u{e609}",
        _ => "\u{f15b}",
    }
}

/// A small colored `old`/`new` badge in the theme's removed/added tones.
fn side_badge(side: ComparedSide, theme: &Theme) -> Span<'static> {
    let (fg, bg) = match side {
        ComparedSide::Old => (theme.removed_fg, theme.removed_bg),
        ComparedSide::New => (theme.added_fg, theme.added_bg),
    };
    Span::styled(
        format!(" {} ", side.label()),
        Style::default().fg(fg).bg(bg),
    )
}

/// ` Definitions · foo · 3 results `; the symbol is omitted when unknown.
fn popup_title(nav: &crate::app::Navigation) -> String {
    let operation = if nav.operation == Operation::References {
        "References"
    } else {
        "Definitions"
    };
    let results = match nav.candidates.len() {
        1 => "1 result".to_owned(),
        count => format!("{count} results"),
    };
    let symbol = crate::app::candidate_field(&nav.query);
    if symbol.is_empty() {
        format!(" {operation} · {results} ")
    } else {
        format!(" {operation} · {symbol} · {results} ")
    }
}

/// Key hints for the popup's bottom border, from the active bindings.
fn popup_footer(bindings: &crate::keybindings::Bindings) -> String {
    use crate::keybindings::Action::*;
    let pair = |first, second| {
        let (first, second) = (bindings.short_label(first), bindings.short_label(second));
        if first.is_empty() || second.is_empty() {
            first + &second
        } else {
            format!("{first}/{second}")
        }
    };
    let hints = [
        (bindings.short_label(OpenDiffView), "open"),
        (bindings.short_label(CloseDiffView), "back"),
        (pair(CursorDown, CursorUp), "select"),
        (pair(OldSide, NewSide), "old/new"),
    ];
    let hints: Vec<_> = hints
        .iter()
        .filter(|(keys, _)| !keys.is_empty())
        .map(|(keys, text)| format!("{keys} {text}"))
        .collect();
    format!(" {} ", hints.join(" · "))
}

/// A file group header: optional icon, accented path, side badge and count.
fn popup_header(
    source: &CapturedSource,
    count: usize,
    icons: bool,
    width: usize,
    theme: &Theme,
) -> Line<'static> {
    let accent = Style::default().fg(theme.hunk);
    let icon = if icons {
        format!("{} ", file_icon(&source.path))
    } else {
        String::new()
    };
    let badge = side_badge(source.side, theme);
    let count = count.to_string();
    // Long paths yield space in the middle, so the badge and count stay visible.
    let fixed = 1 + icon.width() + 1 + badge.width() + 1 + count.width();
    let path = clip_name(
        &crate::app::candidate_field(&crate::git::visible_bytes(&source.path)),
        width.saturating_sub(fixed),
    );
    Line::from(vec![
        Span::raw(" "),
        Span::styled(icon, accent),
        Span::styled(path, accent.add_modifier(Modifier::BOLD)),
        Span::raw(" "),
        badge,
        Span::raw(" "),
        Span::styled(count, Style::default().fg(theme.metrics)),
    ])
}

/// The candidate's highlighted source line from its captured view, leading
/// whitespace trimmed and the symbol emphasized, built up to `width` cells.
fn popup_code(view: &Preview, candidate: &Candidate, width: usize) -> Option<Vec<Span<'static>>> {
    let row = (candidate.tag.line as usize).checked_sub(1)?;
    let line = view.lines.get(row)?;
    let cells = view.cells.get(row);
    let symbol = symbol_columns(candidate);
    let mut spans = Vec::new();
    let (mut cell, mut used) = (0, 0);
    // Source view spans are single graphemes; each starts at its first cell.
    for span in &line.spans {
        let size = span.width();
        let scalar = cells.and_then(|cells| cells.get(cell)).copied().flatten();
        cell += size;
        if spans.is_empty() && span.content.chars().all(char::is_whitespace) {
            continue;
        }
        if used >= width {
            break;
        }
        let mut style = span.style;
        if scalar.is_some_and(|scalar| symbol.contains(&scalar)) {
            style = style.add_modifier(symbol_emphasis());
        }
        spans.push(Span::styled(span.content.clone(), style));
        used += size;
    }
    Some(spans)
}

/// One result row: dim `line:col`, then the highlighted source line.
fn popup_result(
    view: Option<&Preview>,
    candidate: &Candidate,
    location_width: usize,
    width: usize,
    theme: &Theme,
) -> Line<'static> {
    let location = format!(
        "{}:{}",
        candidate.tag.line,
        u64::from(candidate.tag.col) + 1
    );
    let mut spans = vec![
        Span::raw("   "),
        Span::styled(
            format!("{location:<location_width$}"),
            Style::default().fg(theme.metrics),
        ),
        Span::raw("  "),
    ];
    let budget = width.saturating_sub(5 + location_width);
    match view.and_then(|view| popup_code(view, candidate, budget)) {
        Some(code) => spans.extend(code),
        None => spans.push(Span::raw(crate::app::candidate_field(
            candidate
                .tag
                .context
                .as_deref()
                .unwrap_or(&candidate.tag.name),
        ))),
    }
    Line::from(spans)
}

/// The selected result's captured file around the target row: dim line
/// numbers, the target row marked with a gutter sign and a subtle
/// background, and the symbol emphasized. `ruled` draws the title row as a
/// horizontal rule under a stacked list.
fn draw_popup_preview(
    frame: &mut Frame,
    area: Rect,
    ruled: bool,
    (source, candidate): (&CapturedSource, &Candidate),
    view: Option<&Preview>,
    theme: &Theme,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let rule = Style::default().fg(theme.border_focused);
    let badge = side_badge(source.side, theme);
    let fixed = 2 + usize::from(ruled) + badge.width() + 1;
    let location = clip_name(
        &format!(
            "{}:{}",
            crate::app::candidate_field(&crate::git::visible_bytes(&source.path)),
            candidate.tag.line
        ),
        (area.width as usize).saturating_sub(fixed),
    );
    let mut title = Vec::new();
    if ruled {
        title.push(Span::styled("─", rule));
    }
    title.extend([
        Span::raw(" "),
        Span::styled(
            location,
            Style::default().fg(theme.hunk).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        badge,
        Span::raw(" "),
    ]);
    if ruled {
        let used: usize = title.iter().map(Span::width).sum();
        title.push(Span::styled(
            "─".repeat((area.width as usize).saturating_sub(used)),
            rule,
        ));
    }
    frame.render_widget(
        Paragraph::new(Line::from(title)),
        Rect::new(area.x, area.y, area.width, 1),
    );
    let code = Rect::new(area.x, area.y + 1, area.width, area.height - 1);
    let height = code.height as usize;
    let target = (candidate.tag.line as usize).saturating_sub(1);
    if height == 0 {
        return;
    }
    let Some(view) = view.filter(|view| target < view.lines.len()) else {
        frame.render_widget(
            Paragraph::new("Preview unavailable: the target row is not retained")
                .style(Style::default().fg(theme.metrics)),
            Rect::new(code.x, code.y, code.width, 1),
        );
        return;
    };
    // Center the target; near the end of the file, fill the pane from above.
    let top = target
        .saturating_sub((height - 1) / 2)
        .min(view.lines.len().saturating_sub(height));
    let bottom = (top + height).min(view.lines.len());
    let number_width = digits(bottom as u64);
    let width = (code.width as usize).saturating_sub(number_width + 3);
    let symbol = symbol_columns(candidate);
    let cells = view.cells.get(target);
    let in_symbol = |cell: usize| {
        cells
            .and_then(|cells| cells.get(cell))
            .copied()
            .flatten()
            .is_some_and(|scalar| symbol.contains(&scalar))
    };
    // Scroll right only when the symbol would otherwise be clipped.
    let left = cells
        .and_then(|cells| {
            let start = (0..cells.len()).find(|cell| in_symbol(*cell))?;
            let end = (0..cells.len()).rfind(|cell| in_symbol(*cell))? + 1;
            (end > width).then(|| start.saturating_sub(width / 4))
        })
        .unwrap_or(0);
    let marker = Style::default().fg(theme.hunk).add_modifier(Modifier::BOLD);
    let dim = Style::default().fg(theme.metrics);
    for (offset, mut line) in view
        .visible(top, left, bottom - top, width)
        .into_iter()
        .enumerate()
    {
        let row = top + offset;
        let is_target = row == target;
        if is_target {
            let mut cell = left;
            for span in &mut line.spans {
                if in_symbol(cell) {
                    span.style = span.style.add_modifier(symbol_emphasis());
                }
                cell += span.width();
            }
        }
        let mut spans = vec![
            Span::styled(if is_target { "› " } else { "  " }, marker),
            Span::styled(format!("{:>number_width$} ", row + 1), dim),
        ];
        spans.extend(line.spans);
        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(if is_target {
                Style::default().bg(theme.target_line)
            } else {
                Style::default()
            }),
            Rect::new(code.x, code.y + offset as u16, code.width, 1),
        );
    }
}

/// Definition and reference results overlay the retained review view: one
/// rounded window with results grouped by file and a highlighted preview of
/// the selected result beside (wide) or below (narrow) the list.
fn draw_navigation_popup(frame: &mut Frame, app: &mut App) {
    let screen = frame.area();
    let bordered = screen.width >= 5 && screen.height >= 5;
    let area = if bordered {
        let width = ((u32::from(screen.width) * 9 / 10) as u16).clamp(3, 160);
        let height = ((u32::from(screen.height) * 7 / 10) as u16).max(3);
        Rect::new(
            screen.x + (screen.width - width) / 2,
            screen.y + (screen.height - height) / 2,
            width,
            height,
        )
    } else {
        screen
    };
    let theme = app.theme;
    let rule = Style::default().fg(theme.border_focused);
    let nav = app.navigation.as_ref().expect("popup navigation");
    let block = if bordered {
        Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(rule)
            .title(popup_title(nav))
            .title_bottom(popup_footer(&app.bindings))
    } else {
        Block::default()
    };
    let inner = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);
    let split = if nav.candidates.is_empty() || inner.height < 12 || inner.width < 40 {
        PopupSplit::ListOnly
    } else if inner.width >= 100 {
        PopupSplit::Side
    } else {
        PopupSplit::Stacked
    };
    let (list, preview) = match split {
        PopupSplit::ListOnly => (inner, None),
        PopupSplit::Side => {
            let width = inner.width * 2 / 5;
            let x = inner.x + width;
            let buffer = frame.buffer_mut();
            for y in inner.y..inner.bottom() {
                buffer[(x, y)].set_symbol("│").set_style(rule);
            }
            junction(buffer, (x, area.y), "─", "┬");
            junction(buffer, (x, area.bottom() - 1), "─", "┴");
            (
                Rect::new(inner.x, inner.y, width, inner.height),
                Some(Rect::new(
                    x + 1,
                    inner.y,
                    inner.right() - x - 1,
                    inner.height,
                )),
            )
        }
        PopupSplit::Stacked => {
            let height = inner.height / 2;
            let y = inner.y + height;
            let buffer = frame.buffer_mut();
            junction(buffer, (area.x, y), "│", "├");
            junction(buffer, (area.right() - 1, y), "│", "┤");
            (
                Rect::new(inner.x, inner.y, inner.width, height),
                Some(Rect::new(inner.x, y, inner.width, inner.bottom() - y)),
            )
        }
    };
    let empty = nav.candidates.is_empty();
    let coverage = if nav.coverage.is_empty() {
        "Searching…".to_owned()
    } else if empty {
        format!("{} · No results", nav.coverage)
    } else {
        nav.coverage.clone()
    };
    // Reserve space for coverage even when there are no results. In a short
    // popup retain one selectable row whenever there is room for both;
    // without results the wrapped coverage may take the whole list.
    let coverage_rows = if list.height <= 1 {
        list.height
    } else if empty {
        let wanted = coverage.width().div_ceil(usize::from(list.width.max(1))) + 1;
        list.height
            .min(u16::try_from(wanted).unwrap_or(u16::MAX).max(2))
    } else {
        list.height.saturating_sub(1).min(2)
    };
    let rows_area = Rect::new(list.x, list.y, list.width, list.height - coverage_rows);
    frame.render_widget(
        Paragraph::new(coverage)
            .wrap(Wrap { trim: false })
            .style(Style::default().fg(theme.metrics)),
        Rect::new(list.x, rows_area.bottom(), list.width, coverage_rows),
    );
    app.popup_area = rows_area;
    app.layout_popup(rows_area.height as usize);
    let nav = app.navigation.as_ref().expect("popup navigation");
    let catalog = &app.capture.catalog;
    let views = &mut app.popup_views;
    let width = rows_area.width as usize;
    let location_width = nav
        .candidates
        .iter()
        .map(|candidate| {
            digits(candidate.tag.line.into()) + 1 + digits(u64::from(candidate.tag.col) + 1)
        })
        .max()
        .unwrap_or(0);
    for (offset, row) in app.popup_rows.iter().enumerate() {
        let row_area = Rect::new(rows_area.x, rows_area.y + offset as u16, rows_area.width, 1);
        match *row {
            PopupRow::Header { first, count } => {
                let source = &catalog.sources[nav.candidates[first].source];
                frame.render_widget(
                    Paragraph::new(popup_header(source, count, app.icons, width, &theme)),
                    row_area,
                );
            }
            PopupRow::Result(index) => {
                let candidate = &nav.candidates[index];
                let view = views.get(catalog, candidate.source, &theme);
                frame.render_widget(
                    Paragraph::new(popup_result(view, candidate, location_width, width, &theme))
                        .style(if index == nav.selected {
                            theme.selection
                        } else {
                            Style::default()
                        }),
                    row_area,
                );
            }
        }
    }
    if let Some(pane) = preview
        && let Some(candidate) = nav.candidates.get(nav.selected)
    {
        let source = &catalog.sources[candidate.source];
        let view = views.get(catalog, candidate.source, &theme);
        draw_popup_preview(
            frame,
            pane,
            split == PopupSplit::Stacked,
            (source, candidate),
            view,
            &theme,
        );
    }
}

/// Centered floating command palette; owns the terminal cursor while open.
fn draw_palette(
    frame: &mut Frame,
    palette: &crate::commands::Palette,
    theme: &crate::theme::Theme,
) {
    let screen = frame.area();
    let width = screen.width.saturating_sub(4).min(90);
    let height = screen.height.saturating_sub(4).min(16);
    if width < 3 || height < 3 {
        return;
    }
    let area = Rect::new(
        screen.x + (screen.width - width) / 2,
        screen.y + (screen.height - height) / 2,
        width,
        height,
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.border_focused))
        .title(" Command palette ")
        .title_bottom(" enter run · esc cancel · ↑/↓ select ");
    let inner = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);
    let rows = inner.height as usize;
    let columns = inner.width as usize;
    if rows == 0 || columns == 0 {
        return;
    }
    // The query row keeps its end, and the cursor after it, in view.
    let text = format!("> {}", palette.query);
    let skip = text.width().saturating_sub(columns.saturating_sub(1));
    let mut shown = String::new();
    let mut cells = 0;
    for grapheme in text.graphemes(true) {
        if cells >= skip {
            shown.push_str(grapheme);
        }
        cells += grapheme.width();
    }
    let column = shown.width().min(columns - 1);
    frame.render_widget(
        Paragraph::new(shown),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
    frame.set_cursor_position((inner.x + column as u16, inner.y));
    let list = rows - 1;
    if list == 0 {
        return;
    }
    let matches = palette.matches();
    if matches.is_empty() {
        frame.render_widget(
            Paragraph::new("No matching commands").style(Style::default().fg(theme.metrics)),
            Rect::new(inner.x, inner.y + 1, inner.width, 1),
        );
        return;
    }
    let top = (palette.selected + 1).saturating_sub(list);
    for (offset, entry) in matches.iter().enumerate().skip(top).take(list) {
        let line = Line::from(vec![
            Span::raw(entry.text.clone()),
            Span::raw("  "),
            Span::styled(entry.summary, Style::default().fg(theme.metrics)),
        ]);
        let style = if offset == palette.selected {
            theme.selection
        } else {
            Style::default()
        };
        frame.render_widget(
            Paragraph::new(line).style(style),
            Rect::new(inner.x, inner.y + 1 + (offset - top) as u16, inner.width, 1),
        );
    }
}

/// Wrap lazily so a floating preview only visits the text that fits on screen.
fn wrapped_lines(text: &str, width: usize) -> impl Iterator<Item = Line<'_>> {
    text.split('\n').flat_map(move |line| {
        let mut rest = Some(line);
        std::iter::from_fn(move || {
            let mut line = rest.take()?;
            let mut cells = 0;
            for (byte, grapheme) in line.grapheme_indices(true) {
                let size = grapheme.width();
                if cells > 0 && cells + size > width {
                    rest = Some(&line[byte..]);
                    line = &line[..byte];
                    break;
                }
                cells += size;
            }
            Some(if line.contains(char::is_control) {
                Line::raw(line.replace(char::is_control, " "))
            } else {
                Line::raw(line)
            })
        })
    })
}

/// Paint over the diff only, leaving the cursor row, gutter and viewport intact.
fn draw_virtual_text(
    frame: &mut Frame,
    app: &App,
    cursor: Position,
    comment: Option<&crate::comments::Comment>,
    note_line: Option<usize>,
    ai: Option<&crate::app::agent::Note>,
) {
    let area = app.preview_area;
    let above = cursor.y - area.y;
    let below = area.bottom() - cursor.y - 1;
    let room = above.max(below);
    if room < 3 || area.width < 4 {
        return;
    }
    let comments = comment.into_iter().map(|comment| {
        let label = if comment.outdated {
            " Comment [outdated] "
        } else {
            " Comment "
        };
        (label, comment.text.as_str())
    });
    let notes = note_line.into_iter().flat_map(|line| {
        app.notes
            .for_item(&app.capture.items[app.selected])
            .filter(move |note| note.line == line)
            .map(|note| (" Note ", note.text.as_str()))
    });
    let columns = (area.width - 2).min(72) as usize;
    let accent = Style::default().fg(app.theme.comment);
    let answers = ai
        .into_iter()
        .flat_map(|note| note.texts())
        .map(|text| (" AI ", text));
    let mut entries = answers.chain(comments).chain(notes);
    let Some((title, first)) = entries.next() else {
        return;
    };
    let mut body = wrapped_lines(first, columns).chain(entries.flat_map(|(label, text)| {
        std::iter::once(Line::styled(label.trim(), accent)).chain(wrapped_lines(text, columns))
    }));
    let lines: Vec<_> = body.by_ref().take((room - 2) as usize).collect();
    let width = lines
        .iter()
        .map(Line::width)
        .max()
        .unwrap_or(0)
        .max(title.width())
        .min(columns) as u16
        + 2;
    let height = lines.len() as u16 + 2;
    let y = if height <= above {
        cursor.y - height
    } else {
        cursor.y + 1
    };
    let popup = Rect::new(cursor.x.min(area.right() - width), y, width, height);
    let mut block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(accent)
        .title(title);
    if body.next().is_some() {
        block = block.title_bottom(" … ");
    }
    frame.render_widget(Clear, popup);
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}

fn draw_notes(frame: &mut Frame, popup: &mut crate::app::NotesPopup, theme: &crate::theme::Theme) {
    let screen = frame.area();
    let width = screen.width.saturating_sub(4).min(90);
    let height = screen.height.saturating_sub(4).min(24);
    if width < 3 || height < 3 {
        return;
    }
    let area = Rect::new(
        screen.x + (screen.width - width) / 2,
        screen.y + (screen.height - height) / 2,
        width,
        height,
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.border_focused))
        .title(popup.title)
        .title_bottom(" ↑/↓ scroll · esc close ");
    let inner = block.inner(area);
    let lines: Vec<_> = wrapped_lines(&popup.text, inner.width as usize).collect();
    popup.max_scroll = lines
        .len()
        .saturating_sub(inner.height as usize)
        .min(u16::MAX as usize) as u16;
    popup.scroll = popup.scroll.min(popup.max_scroll);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);
    frame.render_widget(Paragraph::new(lines).scroll((popup.scroll, 0)), inner);
}

/// Centered floating help; the active bindings are its only content source.
fn draw_help(frame: &mut Frame, app: &mut App) {
    let screen = frame.area();
    let entries = app.filtered_help();
    let lines = entries.len();
    let width = screen.width.saturating_sub(4).min(90);
    let height = (u32::from(screen.height) * 90 / 100) as u16;
    if width < 3 || height < 3 {
        app.layout_help(0, lines);
        return;
    }
    let area = Rect::new(
        screen.x + (screen.width - width) / 2,
        screen.y + (screen.height - height) / 2,
        width,
        height,
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(app.theme.border_focused))
        .title(" Help ")
        .title_bottom(" / search · ↑/↓ select · esc close ");
    let inner = block.inner(area);
    app.layout_help(inner.height.saturating_sub(1) as usize, lines);
    let help = app.help.expect("help is open");
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let key_width = entries
        .iter()
        .map(|(_, keys)| keys.width())
        .max()
        .unwrap_or(0)
        .max("Keybinding".width())
        .min(u16::MAX as usize) as u16;
    let rows = entries
        .into_iter()
        .enumerate()
        .skip(help.scroll)
        .map(|(index, (action, keys))| {
            let description = action.description();
            let positions =
                crate::app::fuzzy_positions(&format!("{keys}  {description}"), &app.help_query)
                    .unwrap_or_default();
            let keys_len = keys.chars().count();
            let style = if index == help.selected {
                app.theme.selection
            } else {
                Style::default()
            };
            Row::new(vec![
                help_matches(&keys, 0, &positions, &app.theme),
                help_matches(&description, keys_len + 2, &positions, &app.theme),
            ])
            .style(style)
        });
    let table_area = inner;
    frame.render_widget(
        Table::new(rows, [Constraint::Length(key_width), Constraint::Min(0)])
            .header(
                Row::new(vec!["Keybinding", "Description"])
                    .style(Style::default().add_modifier(Modifier::BOLD)),
            )
            .column_spacing(2),
        table_area,
    );
    if lines == 0 && table_area.height > 1 {
        frame.render_widget(
            Paragraph::new("No matches").style(Style::default().fg(app.theme.metrics)),
            Rect::new(table_area.x, table_area.y + 1, table_area.width, 1),
        );
    }
    if help.searching && screen.height > 0 && screen.width > 0 {
        let prompt = format!("/{}", app.help_query);
        let skip = prompt
            .width()
            .saturating_sub((screen.width as usize).saturating_sub(1));
        let shown: String = prompt
            .graphemes(true)
            .scan(0, |cells, grapheme| {
                let start = *cells;
                *cells += grapheme.width();
                Some(if start >= skip { grapheme } else { "" })
            })
            .collect();
        let prompt_area = Rect::new(screen.x, screen.y + screen.height - 1, screen.width, 1);
        frame.render_widget(Clear, prompt_area);
        frame.render_widget(Paragraph::new(shown.clone()), prompt_area);
        frame.set_cursor_position((
            screen.x + shown.width().min(screen.width.saturating_sub(1) as usize) as u16,
            prompt_area.y,
        ));
    }
}

fn help_matches(
    text: &str,
    offset: usize,
    positions: &[usize],
    theme: &crate::theme::Theme,
) -> Line<'static> {
    Line::from(
        text.chars()
            .enumerate()
            .map(|(index, c)| {
                let style = if positions.contains(&(index + offset)) {
                    Style::default()
                        .fg(theme.stat_plus)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                };
                Span::styled(c.to_string(), style)
            })
            .collect::<Vec<_>>(),
    )
}

/// Centered floating comment editor; owns the terminal cursor while open.
fn draw_editor(
    frame: &mut Frame,
    editor: &mut crate::comments::Editor,
    theme: &crate::theme::Theme,
) {
    let screen = frame.area();
    let width = screen.width.saturating_sub(4).min(90);
    let height = screen.height.saturating_sub(4).min(14);
    if width < 3 || height < 3 {
        return;
    }
    let area = Rect::new(
        screen.x + (screen.width - width) / 2,
        screen.y + (screen.height - height) / 2,
        width,
        height,
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.border_focused))
        .title(format!(" Comment · {} ", editor.title))
        .title_bottom(" enter save · ctrl-enter/alt-enter/ctrl-j newline · esc cancel ");
    let inner = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);
    let rows = inner.height as usize;
    let columns = inner.width as usize;
    if rows == 0 || columns == 0 {
        return;
    }
    editor.wrap_width = Some(columns);
    let lines = editor.visual_lines(columns);
    let (cursor_row, cursor_column) = editor.visual_cursor(&lines, columns);
    let top = (cursor_row + 1).saturating_sub(rows);
    let text: Vec<Line> = lines
        .iter()
        .skip(top)
        .take(rows)
        .map(|line| Line::raw(line.text.to_owned()))
        .collect();
    frame.render_widget(Paragraph::new(text), inner);
    frame.set_cursor_position((
        inner.x + cursor_column as u16,
        inner.y + (cursor_row - top) as u16,
    ));
}

/// Whether keyboard enhancement flags were pushed and must be popped.
static ENHANCED_KEYBOARD: AtomicBool = AtomicBool::new(false);

fn restore_terminal() {
    if ENHANCED_KEYBOARD.swap(false, Ordering::SeqCst) {
        let _ = execute!(io::stdout(), PopKeyboardEnhancementFlags);
    }
    let _ = disable_raw_mode();
    let _ = execute!(
        io::stdout(),
        DisableMouseCapture,
        LeaveAlternateScreen,
        crossterm::cursor::Show
    );
}

type PanicHook = Arc<dyn Fn(&std::panic::PanicHookInfo<'_>) + Send + Sync>;
struct Restore {
    hook: PanicHook,
    signals: Vec<signal_hook::SigId>,
}
impl Drop for Restore {
    fn drop(&mut self) {
        for signal in self.signals.drain(..) {
            signal_hook::low_level::unregister(signal);
        }
        if !std::thread::panicking() {
            let hook = self.hook.clone();
            std::panic::set_hook(Box::new(move |info| hook(info)));
        }
        restore_terminal();
    }
}

pub fn run(app: &mut App) -> Result<()> {
    let old_hook: PanicHook = std::panic::take_hook().into();
    let mut restore = Restore {
        hook: old_hook.clone(),
        signals: Vec::new(),
    };
    let terminal_started = Instant::now();
    enable_raw_mode()?;
    execute!(io::stdout(), EnterAlternateScreen, EnableMouseCapture)?;
    // Disambiguated key codes distinguish Ctrl+Enter/Shift+Enter from Enter in
    // the comment editor. Alternate keys keep shifted Alt chords such as
    // alt-< reported as their shifted character. Only pushed when the terminal
    // answers the kitty keyboard query; every restore path pops it.
    if matches!(
        crossterm::terminal::supports_keyboard_enhancement(),
        Ok(true)
    ) {
        execute!(
            io::stdout(),
            PushKeyboardEnhancementFlags(
                KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                    | KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS
            )
        )?;
        ENHANCED_KEYBOARD.store(true, Ordering::SeqCst);
    }
    let ui_thread = std::thread::current().id();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().id() == ui_thread {
            restore_terminal();
        }
        old_hook(info);
    }));
    let interrupted = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        restore
            .signals
            .push(signal_hook::flag::register(signal, interrupted.clone())?);
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<()> {
        let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
        let terminal_setup = terminal_started.elapsed();
        loop {
            app.poll_analysis();
            app.poll_agent();
            app.poll_diff_highlight();
            terminal.draw(|frame| draw(frame, app))?;
            // Copied text reaches the terminal clipboard only between frames.
            if let Some(text) = app.clipboard.take() {
                let backend = terminal.backend_mut();
                io::Write::write_all(backend, crate::clipboard::osc52(&text).as_bytes())?;
                io::Write::flush(backend)?;
            }
            if let Some(startup) = app.startup.take() {
                let first_frame = crate::telemetry::since_start();
                crate::telemetry::record(
                    "startup",
                    crate::telemetry::startup_fields(
                        &startup,
                        terminal_setup,
                        first_frame,
                        &app.capture,
                    ),
                );
            }
            #[cfg(test)]
            match std::env::var("REVIEW_TERMINAL_SCENARIO").as_deref() {
                Ok("panic") => panic!("injected UI panic"),
                Ok("error") => anyhow::bail!("injected terminal I/O failure"),
                _ => {}
            }
            if interrupted.load(Ordering::Relaxed) {
                break;
            }
            if !event::poll(Duration::from_millis(50))? {
                continue;
            }
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    if key.code == event::KeyCode::Char('c')
                        && key.modifiers.contains(KeyModifiers::CONTROL)
                    {
                        break;
                    }
                    if app.key_event(key) {
                        break;
                    }
                }
                Event::Mouse(mouse) => app.mouse(mouse, Instant::now()),
                _ => {}
            }
        }
        terminal.show_cursor()?;
        Ok(())
    }));
    drop(restore);
    match result {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}
