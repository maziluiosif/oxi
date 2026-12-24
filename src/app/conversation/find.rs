//! Cmd/Ctrl+F in the chat: incremental find over the transcript, in the shared find bar. The
//! current match is scrolled into view and its message gets a soft accent backdrop.
//!
//! Matching works per transcript unit (a prompt, or one agent reply with all its steps): that
//! is what the transcript can scroll to and highlight without laying out off-screen messages.

use std::sync::Arc;

use eframe::egui::{self, Ui};

use crate::model::{AssistantBlock, ChatMessage, MsgRole};
use crate::text_find::{FindOptions, FindPattern, InvalidPattern};
use crate::theme::*;
use crate::ui::find_bar::{FindBar, FindBarState, FindCount, FindOption, ToggleLabel};

use super::super::OxiApp;
use super::super::state::SessionKey;

/// A chat's search, kept on its transcript. Closing the bar keeps the query and the options.
#[derive(Default)]
pub(crate) struct ChatFind {
    pub bar: FindBarState,
    /// Index into the matches of the current query.
    pub current: usize,
    /// Scroll the current match into view on the next transcript pass.
    pub reveal: bool,
    options: FindOptions,
    /// Also search tool calls: names, arguments, output and diffs.
    include_tools: bool,
    /// Only while the bar is open.
    search: Option<Search>,
}

/// What a chat was last searched for, and what matched.
struct Search {
    query: String,
    options: FindOptions,
    include_tools: bool,
    /// Compiled once, also when a reply that streams in is searched again and again.
    pattern: Result<Arc<FindPattern>, InvalidPattern>,
    chat: (usize, usize),
    fingerprint: u64,
    /// Where the matching units start.
    matches: Arc<Vec<usize>>,
}

impl ChatFind {
    pub(crate) fn is_open(&self) -> bool {
        self.bar.is_open()
    }

    /// What the open bar searches for, to mark it in the text. `None` while it is invalid.
    pub(super) fn pattern(&self) -> Option<Arc<FindPattern>> {
        self.search.as_ref()?.pattern.as_ref().ok().cloned()
    }

    /// What the last search found.
    fn count(&self) -> FindCount {
        match &self.search {
            Some(search) if search.pattern.is_err() => FindCount::InvalidPattern,
            search => FindCount::Matches {
                current: self.current,
                total: search.as_ref().map_or(0, |search| search.matches.len()),
            },
        }
    }

    /// Steps to the next or previous match, around the ends, and scrolls to it.
    fn step(&mut self, forward: bool) {
        let FindCount::Matches {
            total: total @ 1.., ..
        } = self.count()
        else {
            return;
        };
        self.current = if forward {
            (self.current + 1) % total
        } else {
            (self.current + total - 1) % total
        };
        self.reveal = true;
    }

    fn close(&mut self) {
        self.bar.close();
        self.reveal = false;
        self.search = None;
    }
}

/// Whether `pattern` matches in what a unit is searched by: the source of prompts and of the
/// agent's answers, one text block at a time. Reasoning stays out, and so do tool calls unless
/// `include_tools`: they are collapsed, and they would match nearly every query in a coding chat.
fn unit_matches(messages: &[ChatMessage], pattern: &FindPattern, include_tools: bool) -> bool {
    messages.iter().any(|message| match message.role {
        MsgRole::Assistant => message.blocks.iter().any(|block| match block {
            AssistantBlock::Answer(text) => pattern.is_match(text),
            AssistantBlock::Tool {
                name,
                args_summary,
                output,
                diff,
                ..
            } if include_tools => {
                let texts = [
                    Some(name),
                    args_summary.as_ref(),
                    Some(output),
                    diff.as_ref(),
                ];
                let mut texts = texts.into_iter().flatten();
                texts.any(|text| pattern.is_match(text))
            }
            _ => false,
        }),
        MsgRole::User => pattern.is_match(&message.text),
    })
}

/// Starts of the units of `units` that `pattern` matches in, in transcript order.
fn matching_units(
    messages: &[ChatMessage],
    units: &[(usize, usize)],
    pattern: &FindPattern,
    include_tools: bool,
) -> Vec<usize> {
    units
        .iter()
        .filter(|&&(start, end)| unit_matches(&messages[start..end], pattern, include_tools))
        .map(|&(start, _)| start)
        .collect()
}

impl OxiApp {
    /// Open the find bar of the active chat (Cmd/Ctrl+F) on its last query.
    pub(crate) fn open_chat_find(&mut self, ctx: &egui::Context) {
        // On the landing view there is no chat to search.
        let Some(key) = self.current_chat_key() else {
            return;
        };
        self.transcript_mut(key).find.bar.open(ctx, None);
    }

    /// Open the active chat's find bar on `query`, to show where a search result matched.
    pub(crate) fn find_in_chat(&mut self, ctx: &egui::Context, query: &str) {
        let key = self.active_session_key();
        let find = &mut self.transcript_mut(key).find;
        find.bar.open(ctx, Some(query.to_owned()));
        // That search has no options, and is of what was said.
        find.options = FindOptions::default();
        find.include_tools = false;
        find.current = 0;
        find.reveal = true;
    }

    /// Step through the active chat's matches (Cmd/Ctrl+G) while its find bar is open.
    pub(crate) fn step_chat_find(&mut self, forward: bool) {
        if let Some(key) = self.current_chat_key() {
            self.transcript_mut(key).find.step(forward);
        }
    }

    /// Escape with the find bar of the chat at `key` open: closes what the bar has open, then the
    /// bar.
    pub(crate) fn escape_chat_find(&mut self, ctx: &egui::Context, key: SessionKey) {
        if !self.transcript_mut(key).find.bar.close_menu(ctx) {
            self.close_chat_find(key);
        }
    }

    /// Close the find bar of the chat at `key`.
    pub(crate) fn close_chat_find(&mut self, key: SessionKey) {
        self.transcript_mut(key).find.close();
        self.focus_active_view_next_frame();
    }

    /// Whether the active chat's find bar is open.
    #[cfg(test)]
    pub(crate) fn chat_find_open(&self) -> bool {
        self.transcript(self.active_session_key())
            .is_some_and(|transcript| transcript.find.is_open())
    }

    /// The matches of the chat at `key` while its find bar is open, cached until the query, an
    /// option or the transcript changes.
    pub(super) fn chat_find_matches(
        &mut self,
        key: SessionKey,
        units: &[(usize, usize)],
    ) -> Arc<Vec<usize>> {
        let (wi, si) = (key.workspace_idx, key.session_idx);
        let chat = self.session_by_key(key).chat_id;
        let messages = &self.conv.workspaces[wi].sessions[si].messages;
        let find = &mut self.conv.transcripts.chat_mut(chat).find;
        if !find.is_open() {
            return Arc::default();
        }
        let fingerprint = {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            messages.len().hash(&mut hasher);
            if let Some(&(start, end)) = units.last() {
                super::transcript_unit_fingerprint(&messages[start..end]).hash(&mut hasher);
            }
            hasher.finish()
        };
        let last = find.search.take().filter(|last| {
            last.query == find.bar.query
                && last.options == find.options
                && last.include_tools == find.include_tools
        });
        let pattern = match last {
            Some(last) if last.chat == (wi, si) && last.fingerprint == fingerprint => {
                return Arc::clone(&find.search.insert(last).matches);
            }
            Some(last) => last.pattern,
            None => FindPattern::new(&find.bar.query, find.options).map(Arc::new),
        };
        let matches = Arc::new(match &pattern {
            Ok(pattern) => matching_units(messages, units, pattern, find.include_tools),
            Err(InvalidPattern) => Vec::new(),
        });
        find.current = find.current.min(matches.len().saturating_sub(1));
        find.search = Some(Search {
            query: find.bar.query.clone(),
            options: find.options,
            include_tools: find.include_tools,
            pattern,
            chat: (wi, si),
            fingerprint,
            matches: Arc::clone(&matches),
        });
        matches
    }

    /// The find bar of the chat at `key` over its transcript, which shows in `pane`, and in `above`
    /// with nothing floating over its bottom. `unscrolled` is where the current match is with the
    /// transcript scrolled all the way up.
    pub(super) fn render_chat_find_bar(
        &mut self,
        ctx: &egui::Context,
        key: SessionKey,
        pane: egui::Rect,
        above: egui::Rect,
        unscrolled: Option<egui::Rect>,
    ) {
        let transcript = self.transcript_mut(key);
        let find = &mut transcript.find;
        // No scrolling gets such a match from under the bar.
        let stuck = unscrolled.is_some_and(|rect| rect.intersects(find.bar.top_area(pane)));
        let at_bottom = stuck && above.height() >= find.bar.clearance();
        let shown = FindBar {
            // Each chat's own, so two chats side by side can each show one.
            id: transcript.scroll_id.with("chat_find_bar"),
            hint: "Find in chat",
            pane: if at_bottom { above } else { pane },
            count: find.count(),
            options: &mut [
                FindOption::regex(&mut find.options.regex),
                FindOption::case_sensitive(&mut find.options.case_sensitive),
                FindOption::whole_word(&mut find.options.whole_word),
                FindOption {
                    label: ToggleLabel::Icon(ICON_TERMINAL),
                    name: "Include tool outputs",
                    key: None,
                    on: &mut find.include_tools,
                },
            ],
            replace: false,
            at_bottom,
        }
        .show(ctx, &mut find.bar);
        if shown.changed {
            // A new query starts from its first match, like Sublime's incremental find.
            find.current = 0;
            find.reveal = true;
        }
        if let Some(forward) = shown.step {
            // In the matches of what was typed in the same frame.
            let units = super::transcript_units(&self.session_by_key(key).messages);
            self.chat_find_matches(key, &units);
            self.transcript_mut(key).find.step(forward);
        }
        if shown.close {
            self.close_chat_find(key);
        }
    }
}

/// Paint the backdrop of the current match under the unit at `rect`.
pub(super) fn paint_match(ui: &Ui, slot: egui::layers::ShapeIdx, rect: egui::Rect) {
    ui.painter().set(
        slot,
        egui::Shape::rect_filled(
            rect.expand2(egui::vec2(8.0, 4.0)),
            RADIUS_CARD,
            c_accent().gamma_multiply(0.12),
        ),
    );
}

/// The user prompt to step to from `at`, as an index into `tops` (the prompts' top edges, in
/// transcript order): the last one above `at` going back, the first one below it going forward.
/// Prompts within a few points of `at` count as the one already shown.
pub(super) fn prev_user_prompt(tops: &[f32], at: f32) -> Option<usize> {
    tops.iter().rposition(|&top| top < at - PROMPT_STEP_SLOP)
}

/// See [`prev_user_prompt`].
pub(super) fn next_user_prompt(tops: &[f32], at: f32) -> Option<usize> {
    tops.iter().position(|&top| top > at + PROMPT_STEP_SLOP)
}

const PROMPT_STEP_SLOP: f32 = 6.0;

/// One line of a prompt for the turn outline: whitespace collapsed, cut at `max` chars.
pub(super) fn prompt_preview(text: &str, max: usize) -> String {
    let mut out = String::new();
    for (i, word) in text.split_whitespace().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(word);
        if out.chars().count() > max {
            break;
        }
    }
    if out.chars().count() > max {
        out = out
            .chars()
            .take(max)
            .collect::<String>()
            .trim_end()
            .to_owned();
        out.push('…');
    }
    if out.is_empty() {
        out.push_str("(attachment)");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where the units that contain `query` start, with the options off.
    fn found(
        messages: &[ChatMessage],
        units: &[(usize, usize)],
        query: &str,
        include_tools: bool,
    ) -> Vec<usize> {
        let pattern = FindPattern::new(query, FindOptions::default()).unwrap();
        matching_units(messages, units, &pattern, include_tools)
    }

    fn user(text: &str) -> ChatMessage {
        ChatMessage::user(text, &[])
    }

    fn reply(answer: &str, thinking: &str) -> ChatMessage {
        let mut msg = ChatMessage::streaming_assistant(None);
        msg.blocks = vec![
            AssistantBlock::Thinking(thinking.into()),
            AssistantBlock::Answer(answer.into()),
        ];
        msg.finish_streaming();
        msg
    }

    #[test]
    fn finds_prompts_and_answers_case_insensitively_in_order() {
        let messages = vec![
            user("Add CSV export"),
            reply("Done: export.csv is written by `write_csv`.", "plan"),
            user("Now the median"),
            reply("Fixed the Median.", "csv is unrelated here"),
        ];
        let units = [(0, 1), (1, 2), (2, 3), (3, 4)];
        assert_eq!(found(&messages, &units, "csv", false), vec![0, 1]);
        assert_eq!(found(&messages, &units, "MEDIAN", false), vec![2, 3]);
        assert!(
            found(&messages, &units, "unrelated", false).is_empty(),
            "reasoning is not searched"
        );
        assert!(found(&messages, &units, "", false).is_empty());
        assert_eq!(found(&messages, &units, "ăș", false), Vec::<usize>::new());
    }

    #[test]
    fn non_ascii_text_matches_ignoring_case() {
        let messages = vec![user("Rezolvă Ștergerea ultimei litere")];
        assert_eq!(found(&messages, &[(0, 1)], "ștergerea", false), vec![0]);
    }

    fn tool_reply(answer: &str, name: &str, args: &str, output: &str) -> ChatMessage {
        let mut msg = ChatMessage::streaming_assistant(None);
        msg.blocks = vec![
            AssistantBlock::Tool {
                tool_call_id: "t1".into(),
                name: name.into(),
                args_summary: Some(args.into()),
                output: output.into(),
                diff: Some("+fn parse_config()".into()),
                is_error: None,
                full_output_path: None,
                output_truncated: false,
                metadata: None,
            },
            AssistantBlock::Answer(answer.into()),
        ];
        msg.finish_streaming();
        msg
    }

    #[test]
    fn tool_calls_are_searched_only_when_included() {
        let messages = vec![
            user("Run the tests"),
            tool_reply(
                "All green.",
                "bash",
                "cargo test --lib",
                "test result: ok. 42 passed",
            ),
        ];
        let units = [(0, 1), (1, 2)];
        for query in ["42 passed", "cargo test", "BASH", "parse_config"] {
            assert!(
                found(&messages, &units, query, false).is_empty(),
                "{query} matched without tools"
            );
            assert_eq!(
                found(&messages, &units, query, true),
                vec![1],
                "{query} missed with tools"
            );
        }
        // Answers and prompts match either way.
        assert_eq!(found(&messages, &units, "green", false), vec![1]);
        assert_eq!(found(&messages, &units, "run the", true), vec![0]);
    }

    #[test]
    fn prompt_stepping_moves_one_prompt_at_a_time() {
        let tops = [0.0, 400.0, 900.0, 1500.0];
        // Sitting on the second prompt.
        assert_eq!(prev_user_prompt(&tops, 400.0), Some(0));
        assert_eq!(next_user_prompt(&tops, 400.0), Some(2));
        // Within the slop of a prompt counts as on it.
        assert_eq!(next_user_prompt(&tops, 397.0), Some(2));
        // Between prompts.
        assert_eq!(prev_user_prompt(&tops, 650.0), Some(1));
        assert_eq!(next_user_prompt(&tops, 650.0), Some(2));
        // Ends do not wrap.
        assert_eq!(prev_user_prompt(&tops, 0.0), None);
        assert_eq!(next_user_prompt(&tops, 1500.0), None);
        assert_eq!(prev_user_prompt(&[], 10.0), None);
        assert_eq!(next_user_prompt(&[], 10.0), None);
    }

    #[test]
    fn prompt_preview_is_one_short_line() {
        assert_eq!(prompt_preview("  fix\n the   bug ", 40), "fix the bug");
        assert_eq!(prompt_preview("abcdef ghijkl", 8), "abcdef g…");
        assert_eq!(prompt_preview("", 8), "(attachment)");
        assert_eq!(prompt_preview("ăîșțâ ăîșțâ", 6), "ăîșțâ…");
    }
}
