//! Cmd/Ctrl+F in the chat: Sublime-style incremental find over the transcript. Typing narrows the
//! matches at once, Enter / Shift+Enter (or the arrows) step through them, Escape closes. The
//! current match is scrolled into view and its message gets a soft accent backdrop.
//!
//! Matching works per transcript unit (a prompt, or one agent reply with all its steps): that
//! is what the transcript can scroll to and highlight without laying out off-screen messages.

use std::sync::Arc;

use eframe::egui::{self, Align2, Ui};

use crate::model::{AssistantBlock, ChatMessage, MsgRole};
use crate::theme::*;

use super::super::OxiApp;
use super::super::state::SessionKey;

const FIELD_ID: &str = "chat_find_field";
const BAR_W: f32 = 340.0;
/// Room kept above a revealed match for the bar floating over the transcript top.
pub(super) const BAR_CLEARANCE: f32 = 56.0;

/// Open find bar state, kept on the transcript.
#[derive(Default)]
pub(crate) struct ChatFind {
    pub query: String,
    /// Index into the matches of the current query.
    pub current: usize,
    pub focus_field: bool,
    /// Scroll the current match into view on the next transcript pass.
    pub reveal: bool,
    /// Also search tool calls: names, arguments, output and diffs.
    pub include_tools: bool,
    cache: Option<MatchCache>,
}

/// Matching unit starts, for the query, chat and transcript fingerprint they were found in.
struct MatchCache {
    query: String,
    include_tools: bool,
    chat: (usize, usize),
    fingerprint: u64,
    matches: Arc<Vec<usize>>,
}

/// The text a unit is searched by: prompts and the agent's answers. Reasoning stays out, and
/// so do tool calls unless `include_tools`: they are collapsed, and they would match nearly
/// every query in a coding chat.
fn unit_matches(messages: &[ChatMessage], needle: &str, include_tools: bool) -> bool {
    messages.iter().any(|message| match message.role {
        MsgRole::Assistant => message.blocks.iter().any(|block| match block {
            AssistantBlock::Answer(text) => contains_ignore_case(text, needle),
            AssistantBlock::Tool {
                name,
                args_summary,
                output,
                diff,
                ..
            } if include_tools => {
                contains_ignore_case(name, needle)
                    || args_summary
                        .as_deref()
                        .is_some_and(|args| contains_ignore_case(args, needle))
                    || contains_ignore_case(output, needle)
                    || diff
                        .as_deref()
                        .is_some_and(|diff| contains_ignore_case(diff, needle))
            }
            _ => false,
        }),
        MsgRole::User => contains_ignore_case(&message.text, needle),
    })
}

fn contains_ignore_case(haystack: &str, needle_lower: &str) -> bool {
    if haystack.is_ascii() && needle_lower.is_ascii() {
        let needle = needle_lower.as_bytes();
        return haystack
            .as_bytes()
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle));
    }
    haystack.to_lowercase().contains(needle_lower)
}

/// Starts of the units of `units` that contain `query`, in transcript order.
pub(super) fn matching_units(
    messages: &[ChatMessage],
    units: &[(usize, usize)],
    query: &str,
    include_tools: bool,
) -> Vec<usize> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    units
        .iter()
        .filter(|&&(start, end)| unit_matches(&messages[start..end], &needle, include_tools))
        .map(|&(start, _)| start)
        .collect()
}

impl OxiApp {
    /// Open the find bar of the active chat (Cmd/Ctrl+F).
    pub(crate) fn open_chat_find(&mut self) {
        // On the landing view there is no chat to search.
        let Some(key) = self.current_chat_key() else {
            return;
        };
        let find = self
            .transcript_mut(key)
            .find
            .get_or_insert_with(Default::default);
        find.focus_field = true;
        find.reveal = true;
    }

    /// Open the active chat's find bar on `query`, to show where a search result matched.
    pub(crate) fn find_in_chat(&mut self, query: &str) {
        self.open_chat_find();
        let key = self.active_session_key();
        if let Some(find) = self.transcript_mut(key).find.as_mut() {
            find.query = query.to_owned();
            find.current = 0;
        }
    }

    /// Close the find bar of the chat at `key`.
    pub(crate) fn close_chat_find(&mut self, key: SessionKey) {
        self.transcript_mut(key).find = None;
        self.focus_active_view_next_frame();
    }

    /// Whether the active chat's find bar is open.
    pub(crate) fn chat_find_open(&self) -> bool {
        self.transcript(self.active_session_key())
            .is_some_and(|transcript| transcript.find.is_some())
    }

    /// The matches of the open find bar of the chat at `key`, cached until the query or the
    /// transcript changes.
    pub(super) fn chat_find_matches(
        &mut self,
        key: SessionKey,
        units: &[(usize, usize)],
    ) -> Arc<Vec<usize>> {
        let (wi, si) = (key.workspace_idx, key.session_idx);
        let chat = self.session_by_key(key).chat_id;
        let messages = &self.conv.workspaces[wi].sessions[si].messages;
        let Some(find) = self.conv.transcripts.chat_mut(chat).find.as_mut() else {
            return Arc::default();
        };
        let fingerprint = {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            messages.len().hash(&mut hasher);
            if let Some(&(start, end)) = units.last() {
                super::transcript_unit_fingerprint(&messages[start..end]).hash(&mut hasher);
            }
            hasher.finish()
        };
        if let Some(cache) = &find.cache
            && cache.query == find.query
            && cache.include_tools == find.include_tools
            && cache.chat == (wi, si)
            && cache.fingerprint == fingerprint
        {
            return Arc::clone(&cache.matches);
        }
        let matches = Arc::new(matching_units(
            messages,
            units,
            &find.query,
            find.include_tools,
        ));
        find.current = find.current.min(matches.len().saturating_sub(1));
        find.cache = Some(MatchCache {
            query: find.query.clone(),
            include_tools: find.include_tools,
            chat: (wi, si),
            fingerprint,
            matches: Arc::clone(&matches),
        });
        matches
    }

    /// The floating "Find in chat" button of the chat at `key`, its top-left corner at `pos`:
    /// round like "Jump to latest", in line with it.
    pub(super) fn render_chat_find_button(
        &mut self,
        ctx: &egui::Context,
        key: SessionKey,
        pos: egui::Pos2,
    ) {
        let ids = self.transcript_mut(key).scroll_id;
        let shortcut = if cfg!(target_os = "macos") {
            "\u{2318}F"
        } else {
            "Ctrl+F"
        };
        let clicked = egui::Area::new(ids.with("chat_find_button"))
            .order(egui::Order::Middle)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                super::floating_round_button(ui, ICON_SEARCH, "Find in chat")
                    .on_hover_text(format!("Find in chat ({shortcut})"))
                    .clicked()
            })
            .inner;
        if clicked {
            self.open_chat_find();
        }
    }

    /// The floating find bar of the chat at `key`, at the top right of its column.
    pub(super) fn render_chat_find_bar(
        &mut self,
        ctx: &egui::Context,
        key: SessionKey,
        anchor: egui::Pos2,
        matches: usize,
    ) {
        let transcript = self.transcript_mut(key);
        // Each chat's bar has ids of its own, so two chats side by side can each show one.
        let ids = transcript.scroll_id;
        let Some(find) = transcript.find.as_mut() else {
            return;
        };
        let mut close = false;
        let mut step: Option<bool> = None;
        let previous_query = find.query.clone();
        let previous_tools = find.include_tools;
        egui::Area::new(ids.with("chat_find_bar"))
            .order(egui::Order::Foreground)
            .pivot(Align2::RIGHT_TOP)
            .fixed_pos(anchor)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(c_bg_elevated())
                    .stroke(egui::Stroke::new(1.0, c_border()))
                    .corner_radius(RADIUS_CARD)
                    .shadow(ui.visuals().popup_shadow)
                    .inner_margin(egui::Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        ui.set_width(BAR_W);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = SPACE_XS;
                            let status = if find.query.trim().is_empty() {
                                String::new()
                            } else if matches == 0 {
                                "No matches".to_string()
                            } else {
                                format!("{} of {matches}", find.current + 1)
                            };
                            let field_w = BAR_W - 4.0 * 26.0 - 4.0 * SPACE_XS;
                            let (field_rect, field) = crate::ui::chrome::framed_singleline_input(
                                ui,
                                ids.with(FIELD_ID),
                                &mut find.query,
                                "Find in chat",
                                field_w,
                                76,
                            );
                            if !status.is_empty() {
                                ui.painter().text(
                                    egui::pos2(field_rect.right() - 8.0, field_rect.center().y),
                                    Align2::RIGHT_CENTER,
                                    status,
                                    egui::FontId::proportional(FS_TINY),
                                    if matches == 0 {
                                        c_error_fg()
                                    } else {
                                        c_text_faint()
                                    },
                                );
                            }
                            if std::mem::take(&mut find.focus_field) {
                                field.request_focus();
                            }
                            // A single-line field drops focus on Enter, so check `lost_focus` too.
                            let (enter, shift, escape) = ui.input(|i| {
                                (
                                    i.key_pressed(egui::Key::Enter),
                                    i.modifiers.shift,
                                    i.key_pressed(egui::Key::Escape),
                                )
                            });
                            if (field.has_focus() || field.lost_focus()) && enter {
                                step = Some(!shift);
                                find.focus_field = true;
                            }
                            if (field.has_focus() || field.lost_focus()) && escape {
                                close = true;
                            }
                            let tools = crate::ui::chrome::icon_button_plain(
                                ui,
                                ICON_TERMINAL,
                                26.0,
                                find.include_tools,
                            )
                            .on_hover_text(if find.include_tools {
                                "Include tool outputs in search (on)"
                            } else {
                                "Include tool outputs in search"
                            });
                            if tools.clicked() {
                                find.include_tools = !find.include_tools;
                                find.focus_field = true;
                            }
                            let up = crate::ui::chrome::icon_button_plain(
                                ui,
                                ICON_ANGLE_UP,
                                26.0,
                                false,
                            )
                            .on_hover_text("Previous match  (Shift+Enter)");
                            if up.clicked() {
                                step = Some(false);
                            }
                            let down = crate::ui::chrome::icon_button_plain(
                                ui,
                                ICON_ANGLE_DOWN,
                                26.0,
                                false,
                            )
                            .on_hover_text("Next match  (Enter)");
                            if down.clicked() {
                                step = Some(true);
                            }
                            let x =
                                crate::ui::chrome::icon_button_plain(ui, ICON_CLOSE, 26.0, false)
                                    .on_hover_text("Close  (Esc)");
                            if x.clicked() {
                                close = true;
                            }
                        });
                    });
            });
        if close {
            self.close_chat_find(key);
            return;
        }
        let Some(find) = self.transcript_mut(key).find.as_mut() else {
            return;
        };
        if find.query != previous_query || find.include_tools != previous_tools {
            // A new query starts from its first match, like Sublime's incremental find.
            find.current = 0;
            find.reveal = true;
        }
        if let Some(forward) = step
            && matches > 0
        {
            find.current = if forward {
                (find.current + 1) % matches
            } else {
                (find.current + matches - 1) % matches
            };
            find.reveal = true;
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
        assert_eq!(matching_units(&messages, &units, "csv", false), vec![0, 1]);
        assert_eq!(
            matching_units(&messages, &units, "MEDIAN", false),
            vec![2, 3]
        );
        assert!(
            matching_units(&messages, &units, "unrelated", false).is_empty(),
            "reasoning is not searched"
        );
        assert!(matching_units(&messages, &units, "  ", false).is_empty());
        assert_eq!(
            matching_units(&messages, &units, "ăș", false),
            Vec::<usize>::new()
        );
    }

    #[test]
    fn non_ascii_text_matches_ignoring_case() {
        let messages = vec![user("Rezolvă Ștergerea ultimei litere")];
        assert_eq!(
            matching_units(&messages, &[(0, 1)], "ștergerea", false),
            vec![0]
        );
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
                matching_units(&messages, &units, query, false).is_empty(),
                "{query} matched without tools"
            );
            assert_eq!(
                matching_units(&messages, &units, query, true),
                vec![1],
                "{query} missed with tools"
            );
        }
        // Answers and prompts match either way.
        assert_eq!(matching_units(&messages, &units, "green", false), vec![1]);
        assert_eq!(matching_units(&messages, &units, "run the", true), vec![0]);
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
