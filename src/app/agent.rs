//! Agent responses belong to the immutable capture, not the current viewport.
use super::{App, CommandLine, Focus};
use crate::{agent_context, agent_process, comments};
use anyhow::{Result, anyhow, ensure};
use std::{collections::BTreeMap, ops::Range};

#[derive(Default)]
pub struct Agent {
    pub config: agent_process::Config,
    pending: Option<(agent_process::Job, Request)>,
    // File index -> original patch row, including rows hidden by after-changes.
    notes: BTreeMap<usize, BTreeMap<usize, Note>>,
    pub dismissed: bool,
}

struct Question {
    item: usize,
    row: usize,
    rows: Vec<usize>,
    selection: Option<String>,
    text: String,
}

enum Request {
    Ask(Question),
    Review(Range<usize>),
}

#[derive(Default)]
pub struct Note {
    reply: Option<(Question, String)>,
    review: String,
}

impl Note {
    pub fn texts(&self) -> impl Iterator<Item = &str> {
        self.reply
            .iter()
            .map(|(_, text)| text.as_str())
            .chain((!self.review.is_empty()).then_some(self.review.as_str()))
    }

    fn previous(&self) -> (&str, &str) {
        match &self.reply {
            Some((q, answer)) => (&q.text, answer),
            None => ("Review this diff", &self.review),
        }
    }
}

impl Agent {
    pub fn running(&self) -> bool {
        self.pending.is_some()
    }

    pub fn has_notes(&self, item: usize) -> bool {
        self.notes.contains_key(&item)
    }

    pub fn note(&self, item: usize, row: usize) -> Option<&Note> {
        self.notes.get(&item)?.get(&row)
    }

    const DISABLED: &str = "Agent disabled: set enabled = true in [agent]";

    fn ready(&self) -> Result<()> {
        ensure!(self.config.enabled, Self::DISABLED);
        ensure!(
            !self.running(),
            "Agent busy; finish or cancel the current request"
        );
        Ok(())
    }
}

impl App {
    pub fn agent_status(&self) -> String {
        let config = &self.agent.config;
        if !config.enabled {
            return Agent::DISABLED.into();
        }
        let target = match &self.agent.pending {
            Some((_, Request::Ask(q))) => format!(
                "Question · {} · patch row {}",
                self.capture.items[q.item].name(),
                q.row + 1
            ),
            Some((_, Request::Review(items))) if items.len() == 1 => {
                format!("Review · {}", self.capture.items[items.start].name())
            }
            Some((_, Request::Review(items))) => format!("Review · {} files", items.len()),
            None => return format!("Agent ready · {}", config.info()),
        };
        format!("{target} · timeout: {}s", config.timeout)
    }

    pub fn agent_patch_rows(&self) -> Option<Vec<Option<usize>>> {
        if !self.agent.has_notes(self.selected) || !self.file_diff_open() {
            return None;
        }
        Some(self.preview.as_ref()?.patch_rows())
    }

    pub(super) fn agent_at_cursor(&self) -> Option<&Note> {
        if self.focus != Focus::Preview {
            return None;
        }
        let row = (*self.agent_patch_rows()?.get(self.cursor.0)?)?;
        self.agent.note(self.selected, row)
    }

    pub(super) fn dismiss_agent(&mut self) -> bool {
        if !self.virtualtext || self.agent.dismissed || self.agent_at_cursor().is_none() {
            return false;
        }
        self.agent.dismissed = true;
        true
    }

    pub(super) fn agent_comment(&self) -> Option<(&[usize], &str)> {
        let note = self.agent_at_cursor()?;
        match &note.reply {
            Some((q, answer)) => Some((&q.rows, answer)),
            None => Some((&[], &note.review)),
        }
    }

    pub(super) fn append_agent_notes(&self, output: &mut Vec<String>) {
        let Some(notes) = self.agent.notes.get(&self.selected) else {
            return;
        };
        let item = &self.capture.items[self.selected];
        let current = if self.focus == Focus::Preview {
            let Some(row) = self
                .agent_patch_rows()
                .and_then(|rows| rows.get(self.cursor.0).copied().flatten())
            else {
                return;
            };
            Some(row)
        } else {
            None
        };
        let rows =
            comments::rows(std::str::from_utf8(&item.patch).expect("agent context is UTF-8"));
        for (&row, note) in notes {
            if current.is_some_and(|index| index != row) {
                continue;
            }
            let location = match rows[row].kind {
                comments::RowKind::Source { new: Some(n), .. } => format!(":{n}"),
                comments::RowKind::Source { old: Some(n), .. } => format!(":{n} (old)"),
                _ => format!(" (patch row {})", row + 1),
            };
            let label = format!("AI · {}{location}", item.name());
            if let Some((q, answer)) = &note.reply {
                output.push(format!("{label}\n{}\n{answer}", q.text));
            }
            if !note.review.is_empty() {
                output.push(format!("{label}\n{}", note.review));
            }
        }
    }

    pub fn ask_agent(&mut self, question: &str) {
        if let Err(error) = self.start_question(question) {
            self.status = format!("{error:#}");
        }
    }

    fn start_question(&mut self, question: &str) -> Result<()> {
        self.agent.ready()?;
        ensure!(
            self.focus == Focus::Preview && self.file_diff_open() && self.diff_item().is_ok(),
            "Focus a text diff to ask the agent"
        );
        if question.is_empty() {
            let mut command = CommandLine::default();
            command.text = "ask ".into();
            self.command = Some(command);
            return Ok(());
        }
        let item = self.selected;
        let patch = self.preview.as_ref().unwrap().patch_rows();
        let (first, last) = self
            .selected_rows()
            .unwrap_or((self.cursor.0, self.cursor.0));
        let rows = (first..=last)
            .map(|row| patch.get(row).copied().flatten())
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| anyhow!("Ask on captured diff lines only"))?;
        let row = rows[self.cursor.0 - first];
        let previous = self.agent.note(item, row);
        let (rows, selection) = if let Some(selection) = self.selection {
            let (start, end) = self.selected_cells().unwrap_or(((first, 0), (last, 0)));
            let copied = self
                .selection_text(start, end, selection.linewise)
                .map_err(anyhow::Error::msg)?;
            (rows, Some(copied.text))
        } else if let Some((q, _)) = previous.and_then(|note| note.reply.as_ref()) {
            (q.rows.clone(), q.selection.clone())
        } else {
            (rows, None)
        };
        let prompt = agent_context::ask_prompt(
            self,
            question,
            &rows,
            selection.as_deref(),
            previous.map(Note::previous),
        )?;
        let request = Request::Ask(Question {
            item,
            row,
            rows,
            selection,
            text: question.into(),
        });
        self.launch_agent(request, prompt)?;
        self.selection = None;
        Ok(())
    }

    pub fn review(&mut self, all: bool) {
        let result = self.agent.ready().and_then(|()| {
            ensure!(
                self.capture.unavailable.is_none() && !self.capture.items.is_empty(),
                "No captured files to review"
            );
            ensure!(
                self.preview.is_none() || self.file_diff_open(),
                "Return to the file list or diff to review"
            );
            let items = if all {
                0..self.capture.items.len()
            } else {
                self.selected..self.selected + 1
            };
            let prompt = agent_context::review_prompt(self, items.clone())?;
            self.launch_agent(Request::Review(items), prompt)
        });
        if let Err(error) = result {
            self.status = format!("{error:#}");
        }
    }

    fn launch_agent(&mut self, request: Request, prompt: String) -> Result<()> {
        let job = agent_process::Job::start(&self.agent.config, &self.capture.cwd, prompt)?;
        self.agent.pending = Some((job, request));
        self.status = self.agent_status();
        Ok(())
    }

    pub fn show_agent_command(&mut self) {
        if let Some((job, _)) = &self.agent.pending {
            self.show_text_popup(" Agent command ", job.command_line.clone());
        } else {
            self.status = "No agent request running".into();
        }
    }

    pub fn cancel_agent(&mut self) {
        self.status = if self.agent.pending.take().is_some() {
            "Agent cancelled"
        } else {
            "No agent request running"
        }
        .into();
    }

    pub fn poll_agent(&mut self) {
        let Some(result) = self.agent.pending.as_mut().and_then(|(job, _)| job.poll()) else {
            return;
        };
        let (_, request) = self.agent.pending.take().unwrap();
        self.status = match result.and_then(|text| self.apply_agent(request, text)) {
            Ok(message) => message,
            Err(error) => format!("Agent: {error:#}"),
        };
    }

    fn apply_agent(&mut self, request: Request, text: String) -> Result<String> {
        let message = match request {
            Request::Ask(question) => {
                let mut text = text;
                text.truncate(text.trim_end_matches('\n').len());
                let item = question.item;
                let row = question.row;
                let note = self
                    .agent
                    .notes
                    .entry(item)
                    .or_default()
                    .entry(row)
                    .or_default();
                note.reply = Some((question, text));
                format!(
                    "Agent answered · {} · patch row {}",
                    self.capture.items[item].name(),
                    row + 1
                )
            }
            Request::Review(items) => {
                let findings = agent_context::parse_review(&self.capture, items.clone(), &text)?;
                // Only replace an earlier review after the entire new response validates.
                self.agent.notes.retain(|item, notes| {
                    if items.contains(item) {
                        notes.retain(|_, note| {
                            note.review.clear();
                            note.reply.is_some()
                        });
                    }
                    !notes.is_empty()
                });
                let count = findings.len();
                for finding in findings {
                    let note = self
                        .agent
                        .notes
                        .entry(finding.item)
                        .or_default()
                        .entry(finding.row)
                        .or_default();
                    if !note.review.is_empty() {
                        note.review.push_str("\n\n");
                    }
                    note.review.push_str(&finding.text);
                }
                format!("Agent review: {count} finding(s)")
            }
        };
        self.agent.dismissed = false;
        Ok(message)
    }
}
