//! Left-edge vertical turn rail (Waku-style): quiet horizontal tick marks along the left margin
//! of the chat transcript with a bright mark for the active turn, smooth fisheye expansion on
//! hover, a floating prompt + reply preview card, and click-to-jump navigation.

use eframe::egui::{self, CornerRadius, Frame, Margin, Pos2, Rect, RichText, Sense, Stroke, Ui};

use crate::model::{AssistantBlock, ChatMessage, MsgRole};
use crate::theme::*;

use super::{PromptMark, find};

/// Minimum number of user prompts before the left turn rail appears. Short chats stay free of
/// stray ticks along the margin.
pub(super) const RAIL_MIN_PROMPTS: usize = 4;

/// Idle and hover geometry of the tick rail.
const TICK_W_IDLE: f32 = 8.0;
const TICK_W_ACTIVE: f32 = 13.0;
const TICK_W_HOVER_0: f32 = 26.0;
const TICK_W_HOVER_1: f32 = 16.0;
const TICK_W_HOVER_2: f32 = 11.0;

const TICK_H_IDLE: f32 = 2.0;
const TICK_H_ACTIVE: f32 = 2.5;
const TICK_H_HOVER: f32 = 2.5;

const TICK_STEP_DEFAULT: f32 = 12.0;
const TICK_STEP_MIN: f32 = 8.0;
const RAIL_HIT_W: f32 = 36.0;
const RAIL_LEFT_INSET: f32 = 12.0;
const CARD_GAP: f32 = 12.0;
const CARD_MAX_W: f32 = 280.0;

/// Decide which turn in `marks` is currently being viewed.
///
/// Picks the last turn whose prompt has scrolled to or past the top reading band
/// (`visible_top + 64.0`), falling back to `0` when all prompts are below it, and to the
/// newest turn when the transcript is scrolled to the bottom.
pub(super) fn active_turn_index(marks: &[PromptMark], visible_top: f32, at_bottom: bool) -> usize {
    if marks.is_empty() {
        return 0;
    }
    if at_bottom {
        return marks.len() - 1;
    }
    let threshold = visible_top + 64.0;
    marks
        .iter()
        .rposition(|mark| mark.top <= threshold)
        .unwrap_or(0)
}

/// Target tick width, thickness, and brightness weight (`0.0..=1.0`) for tick `index`.
fn tick_target(index: usize, active: usize, hovered: Option<usize>) -> (f32, f32, f32) {
    let is_active = index == active;
    if let Some(h) = hovered {
        let dist = index.abs_diff(h);
        match dist {
            0 => (TICK_W_HOVER_0, TICK_H_HOVER, 1.0),
            1 => (TICK_W_HOVER_1, 2.2, if is_active { 1.0 } else { 0.60 }),
            2 => (TICK_W_HOVER_2, 2.0, if is_active { 1.0 } else { 0.35 }),
            _ if is_active => (TICK_W_ACTIVE, TICK_H_ACTIVE, 1.0),
            _ => (TICK_W_IDLE, TICK_H_IDLE, 0.0),
        }
    } else if is_active {
        (TICK_W_ACTIVE, TICK_H_ACTIVE, 1.0)
    } else {
        (TICK_W_IDLE, TICK_H_IDLE, 0.0)
    }
}

/// Plain-text excerpt of the assistant reply that follows user message `turn_start`.
fn turn_reply_preview(
    messages: &[ChatMessage],
    turn_start: usize,
    next_turn_start: Option<usize>,
    max_chars: usize,
) -> Option<String> {
    let end = next_turn_start
        .unwrap_or(messages.len())
        .min(messages.len());
    let slice = messages.get(turn_start.saturating_add(1)..end)?;
    let mut streaming = false;
    for msg in slice {
        if msg.role != MsgRole::Assistant {
            continue;
        }
        streaming |= msg.streaming;
        for block in &msg.blocks {
            if let AssistantBlock::Answer(text) = block {
                let cleaned = clean_markdown_snippet(text, max_chars);
                if !cleaned.is_empty() {
                    return Some(cleaned);
                }
            }
        }
        if msg.blocks.is_empty() && !msg.text.trim().is_empty() {
            let cleaned = clean_markdown_snippet(&msg.text, max_chars);
            if !cleaned.is_empty() {
                return Some(cleaned);
            }
        }
    }
    streaming.then(|| "Working…".to_owned())
}

/// Collapse whitespace and strip heavy inline markdown punctuation for a calm preview excerpt.
fn clean_markdown_snippet(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    let mut prev_space = true;
    let mut in_code_fence = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_code_fence = !in_code_fence;
            continue;
        }
        if in_code_fence || trimmed.is_empty() {
            continue;
        }
        let trimmed = trimmed.trim_start_matches(['#', '>', ' ']);
        for ch in trimmed.chars() {
            if matches!(ch, '*' | '`' | '_') {
                continue;
            }
            if ch.is_whitespace() {
                if !prev_space && count > 0 {
                    out.push(' ');
                    count += 1;
                    prev_space = true;
                }
            } else {
                out.push(ch);
                count += 1;
                prev_space = false;
            }
            if count > max_chars {
                break;
            }
        }
        if !prev_space && count > 0 && count <= max_chars {
            out.push(' ');
            count += 1;
            prev_space = true;
        }
        if count > max_chars {
            break;
        }
    }
    let trimmed = out.trim();
    if trimmed.chars().count() > max_chars {
        let mut s: String = trimmed.chars().take(max_chars).collect();
        while s.ends_with(char::is_whitespace) {
            s.pop();
        }
        s.push('…');
        s
    } else {
        trimmed.to_owned()
    }
}

/// Render the left-edge Waku-style turn rail and its hover preview card.
/// Returns the message index of a clicked turn, if any.
pub(super) fn render_turn_rail(
    ui: &Ui,
    scroll_id: egui::Id,
    viewport_rect: Rect,
    bottom_overlay_h: f32,
    marks: &[PromptMark],
    messages: &[ChatMessage],
    at_bottom: bool,
) -> Option<usize> {
    if marks.len() < RAIL_MIN_PROMPTS {
        return None;
    }

    let visible_top = viewport_rect.top() + SPACE_SM;
    let visible_bottom = (viewport_rect.bottom() - bottom_overlay_h).max(visible_top + 60.0);
    let usable_h = (visible_bottom - visible_top - 16.0).max(32.0);
    let active = active_turn_index(marks, visible_top, at_bottom);

    // If a conversation has very many turns, compress step cleanly down to `TICK_STEP_MIN` and
    // window around the active turn so the rail never overflows the viewport.
    let max_visible = ((usable_h / TICK_STEP_MIN).floor() as usize).max(2);
    let (window_start, window_len) = if marks.len() <= max_visible {
        (0, marks.len())
    } else {
        let half = max_visible / 2;
        let start = active
            .saturating_sub(half)
            .min(marks.len().saturating_sub(max_visible));
        (start, max_visible)
    };
    let slice = &marks[window_start..window_start + window_len];
    let step = if window_len <= 1 {
        TICK_STEP_DEFAULT
    } else {
        (usable_h / window_len as f32).clamp(TICK_STEP_MIN, TICK_STEP_DEFAULT)
    };
    let rail_h = (window_len as f32 - 1.0).max(0.0) * step + 16.0;
    let center_y = (visible_top + visible_bottom) * 0.5;
    let rail_top =
        (center_y - rail_h * 0.5).clamp(visible_top, (visible_bottom - rail_h).max(visible_top));
    // Sit neatly inside the chat's left margin gutter (~12px from the column edge) so the idle
    // ticks never touch chat prose even in narrow or split panes.
    let rail_left = (viewport_rect.left() - RAIL_LEFT_INSET).max(ui.clip_rect().left() + 6.0);
    // It floats over everything, so not in a group too small for it: it would cover the one
    // beside it.
    let rail_size = egui::vec2(RAIL_HIT_W, rail_h);
    let rail = Rect::from_min_size(Pos2::new(rail_left, rail_top), rail_size);
    if !ui.clip_rect().contains_rect(rail) {
        return None;
    }

    let mut picked = None;
    let mut hovered_local: Option<usize> = None;
    let mut hovered_tick_y = center_y;

    let area_id = scroll_id.with("turn_rail");
    egui::Area::new(area_id)
        .order(egui::Order::Foreground)
        .fixed_pos(rail.min)
        .show(ui.ctx(), |ui| {
            let (rect, response) = ui.allocate_exact_size(rail_size, Sense::click());

            let pointer = if response.hovered() {
                ui.ctx().input(|i| i.pointer.hover_pos())
            } else {
                None
            };
            if let Some(pos) = pointer {
                let first_y = rect.top() + 8.0;
                let rel = ((pos.y - first_y) / step).round();
                let idx = (rel.clamp(0.0, (window_len - 1) as f32)) as usize;
                hovered_local = Some(idx);
                hovered_tick_y = first_y + idx as f32 * step;
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }

            // Calm at rest yet clearly legible; fuller on hover for quick scanning.
            let rail_vis =
                ui.ctx()
                    .animate_bool_with_time(area_id.with("vis"), hovered_local.is_some(), 0.15);
            let idle_alpha = egui::lerp(0.55..=0.85, rail_vis);
            let active_alpha = egui::lerp(0.85..=1.0, rail_vis);
            let idle_col = c_text_muted().linear_multiply(idle_alpha);
            let active_col = c_text_strong().linear_multiply(active_alpha);
            let first_y = rect.top() + 8.0;
            let painter = ui.painter();

            for local_i in 0..window_len {
                let global_i = window_start + local_i;
                let (target_w, target_h, bright) =
                    tick_target(global_i, active, hovered_local.map(|h| window_start + h));
                let anim_w =
                    ui.ctx()
                        .animate_value_with_time(area_id.with(("w", global_i)), target_w, 0.12);
                let anim_bright =
                    ui.ctx()
                        .animate_value_with_time(area_id.with(("b", global_i)), bright, 0.12);
                let color = blend_color(idle_col, active_col, anim_bright);
                let y = first_y + local_i as f32 * step;
                let bar = Rect::from_min_size(
                    Pos2::new(rect.left(), y - target_h * 0.5),
                    egui::vec2(anim_w, target_h),
                );
                painter.rect_filled(bar, CornerRadius::same(1), color);
            }

            if response.clicked()
                && let Some(local_i) = hovered_local
            {
                picked = Some(slice[local_i].start);
            }
        });

    if let Some(local_i) = hovered_local {
        let global_i = window_start + local_i;
        let turn_start = marks[global_i].start;
        let next_start = marks.get(global_i + 1).map(|m| m.start);
        let raw_prompt = messages.get(turn_start).map_or("", |m| m.text.as_str());
        let plain_prompt = crate::app::mentions::strip_mention_context(raw_prompt);
        let title = find::prompt_preview(plain_prompt, 110);
        let reply = turn_reply_preview(messages, turn_start, next_start, 180);

        let card_left = rail_left + TICK_W_HOVER_0 + CARD_GAP;
        let avail_w = (viewport_rect.right() - card_left - SPACE_MD).max(140.0);
        let card_w = CARD_MAX_W.min(avail_w);
        let card_id = area_id.with("preview_card");
        let last_h = ui
            .ctx()
            .data(|d| d.get_temp::<f32>(card_id))
            .unwrap_or(72.0);
        let card_top = (hovered_tick_y - last_h * 0.5)
            .clamp(visible_top, (visible_bottom - last_h).max(visible_top));

        let card = egui::Area::new(card_id)
            .order(egui::Order::Tooltip)
            .interactable(false)
            .fixed_pos(Pos2::new(card_left, card_top))
            .show(ui.ctx(), |ui| {
                Frame::new()
                    .fill(c_bg_elevated())
                    .stroke(Stroke::new(1.0, c_border()))
                    .corner_radius(CornerRadius::same(RADIUS_CARD))
                    .shadow(ui.visuals().popup_shadow)
                    .inner_margin(Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.set_width(card_w - 28.0);
                        ui.spacing_mut().item_spacing.y = 5.0;
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("Turn {} of {}", global_i + 1, marks.len()))
                                    .size(FS_TINY)
                                    .color(c_text_faint()),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new("Click to jump")
                                            .size(FS_TINY)
                                            .color(c_text_faint()),
                                    );
                                },
                            );
                        });
                        ui.add(
                            egui::Label::new(strong_rich(&title, FS_SMALL, c_text_strong()))
                                .wrap()
                                .selectable(false),
                        );
                        if let Some(reply) = reply {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(reply).size(FS_SMALL).color(c_text_muted()),
                                )
                                .wrap()
                                .selectable(false),
                            );
                        }
                    });
            });
        ui.ctx()
            .data_mut(|d| d.insert_temp(card_id, card.response.rect.height()));
    }

    picked
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AssistantBlock, ChatMessage};

    fn mark(start: usize, top: f32) -> PromptMark {
        PromptMark {
            start,
            top,
            height: 40.0,
        }
    }

    #[test]
    fn active_turn_tracks_viewport_and_bottom() {
        let marks = [
            mark(0, -400.0),
            mark(2, -120.0),
            mark(4, 20.0),
            mark(6, 360.0),
        ];
        // Visible top = 0 -> threshold = 64 -> turn 2 (top=20) is active.
        assert_eq!(active_turn_index(&marks, 0.0, false), 2);
        // When at the bottom, the latest turn is always active.
        assert_eq!(active_turn_index(&marks, 0.0, true), 3);
        // When every prompt is below the reading threshold, pick the first turn.
        let all_below = [mark(0, 120.0), mark(2, 420.0)];
        assert_eq!(active_turn_index(&all_below, 0.0, false), 0);
    }

    #[test]
    fn tick_target_expands_hovered_and_neighbors_while_preserving_active() {
        let (w_hover, _, b_hover) = tick_target(2, 5, Some(2));
        let (w_near, _, b_near) = tick_target(1, 5, Some(2));
        let (w_active_far, _, b_active_far) = tick_target(5, 5, Some(2));
        let (w_idle, _, b_idle) = tick_target(0, 5, Some(2));

        assert!(w_hover > w_near);
        assert!(w_near > w_idle);
        assert_eq!(b_hover, 1.0);
        assert!(b_near > b_idle);
        // Distant active turn still stays visibly brighter and wider than idle ticks.
        assert!(w_active_far > w_idle);
        assert_eq!(b_active_far, 1.0);
    }

    #[test]
    fn clean_markdown_snippet_strips_formatting_and_truncates_utf8_safely() {
        let raw = "### Rezumat\nDeschide **PS5Upload → Play → Set up** și verifică `Account ID`.\n```bash\necho ignored\n```";
        let out = clean_markdown_snippet(raw, 48);
        assert!(!out.contains("**"));
        assert!(!out.contains('`'));
        assert!(!out.contains("###"));
        assert!(out.starts_with("Rezumat Deschide PS5Upload"));
        assert!(out.ends_with('…'));
    }

    #[test]
    fn turn_reply_preview_extracts_answer_within_turn_bounds() {
        let mut a1 = ChatMessage::streaming_assistant(None);
        a1.blocks
            .push(AssistantBlock::Answer("First **answer** here.".into()));
        a1.finish_streaming();
        let mut a2 = ChatMessage::streaming_assistant(None);
        a2.blocks
            .push(AssistantBlock::Answer("Second answer here.".into()));
        a2.finish_streaming();
        let messages = vec![
            ChatMessage::user("Prompt one", &[]),
            a1,
            ChatMessage::user("Prompt two", &[]),
            a2,
        ];
        assert_eq!(
            turn_reply_preview(&messages, 0, Some(2), 80).as_deref(),
            Some("First answer here.")
        );
        assert_eq!(
            turn_reply_preview(&messages, 2, None, 80).as_deref(),
            Some("Second answer here.")
        );
    }
}
