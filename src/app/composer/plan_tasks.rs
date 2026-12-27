//! Plan mode toggle, the "plan ready" bar, and the agent's live checklist (`todo_write`), all
//! shown inside the composer card.

use super::*;
use crate::agent::tools::{TodoItem, TodoStatus, parse_todos};
use crate::model::{AssistantBlock, MsgRole};

/// Checklist rows shown before collapsing the rest into "… N more".
const MAX_TASK_ROWS: usize = 8;

/// The most recent `todo_write` list in `messages`, if any.
pub(super) fn latest_todos(messages: &[crate::model::ChatMessage]) -> Option<Vec<TodoItem>> {
    messages
        .iter()
        .rev()
        .filter(|m| m.role == MsgRole::Assistant)
        .flat_map(|m| m.blocks.iter().rev())
        .find_map(|b| match b {
            AssistantBlock::Tool {
                name,
                args_summary: Some(args),
                is_error,
                ..
            } if name == "todo_write" && *is_error != Some(true) => serde_json::from_str(args)
                .ok()
                .and_then(|v| parse_todos(&v)),
            _ => None,
        })
}

/// The checklist worth showing. While a turn runs: the list it wrote, or the previous turn's
/// list if items were left open (the agent may carry on with it). Once the turn is over the
/// list is history, except after a failed turn, where it shows how far the work got. Agents
/// often end a turn without ticking the last item, so an open list alone is not a reason to
/// keep it on screen.
pub(super) fn visible_todos(
    messages: &[crate::model::ChatMessage],
    running: bool,
) -> Option<Vec<TodoItem>> {
    let turn_start = messages
        .iter()
        .rposition(|m| m.role == MsgRole::User)
        .map_or(0, |i| i + 1);
    let open = |t: &Vec<TodoItem>| t.iter().any(|t| t.status != TodoStatus::Completed);
    let this_turn = latest_todos(&messages[turn_start..]).filter(|t| !t.is_empty());
    if !running {
        let run = &messages[turn_start..];
        return this_turn.filter(|t| open(t) && crate::model::reply_failed(run));
    }
    if this_turn.is_some() {
        return this_turn;
    }
    let previous_start = messages[..turn_start.saturating_sub(1)]
        .iter()
        .rposition(|m| m.role == MsgRole::User)
        .map_or(0, |i| i + 1);
    latest_todos(&messages[previous_start..turn_start])
        .filter(|t| !t.is_empty())
        .filter(open)
}

/// A clickable "icon · title [· summary] ⌃/⌄" row that folds a composer tray section; the fold
/// state lives in egui temp data under `fold_id` (per chat, for the app's lifetime).
pub(in crate::app) fn tray_fold_header(
    ui: &mut Ui,
    fold_id: Id,
    folded: &mut bool,
    icon: &str,
    title: &str,
    summary: Option<(&str, Color32)>,
) {
    let header_bg = ui.painter().add(egui::Shape::Noop);
    let header = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            ui.add(
                egui::Label::new(
                    RichText::new(icon)
                        .font(egui::FontId::new(FS_SMALL, icon_font()))
                        .color(c_text_muted()),
                )
                .selectable(false),
            );
            ui.add(
                egui::Label::new(RichText::new(title).size(FS_SMALL).color(c_text_muted()))
                    .selectable(false),
            );
            if let Some((summary, color)) = summary {
                let max_summary_w = (ui.available_width() - 18.0).max(24.0);
                ui.scope(|ui| {
                    ui.set_max_width(max_summary_w);
                    ui.add(
                        egui::Label::new(RichText::new(summary).size(FS_SMALL).color(color))
                            .truncate()
                            .selectable(false),
                    );
                });
            }
            ui.add(
                egui::Label::new(
                    RichText::new(if *folded {
                        ICON_ANGLE_DOWN
                    } else {
                        ICON_ANGLE_UP
                    })
                    .font(egui::FontId::new(FS_TINY, icon_font()))
                    .color(c_text_faint()),
                )
                .selectable(false),
            );
        })
        .response
        .interact(Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if header.hovered() || header.has_focus() {
        ui.painter().set(
            header_bg,
            egui::Shape::rect_filled(
                header.rect.expand2(egui::vec2(6.0, 2.0)),
                CornerRadius::same(RADIUS_ROW),
                c_row_hover(),
            ),
        );
    }
    crate::ui::chrome::keyboard_focus_ring(ui, &header, CornerRadius::same(RADIUS_ROW));
    if header.clicked() {
        *folded = !*folded;
        ui.ctx().data_mut(|d| d.insert_temp(fold_id, *folded));
    }
}

/// Editing a previous prompt must keep the approved plan in the transcript.
fn render_plan_ready_actions(ui: &mut Ui, editing_prompt: bool) -> (bool, bool) {
    if editing_prompt {
        return (false, false);
    }
    let mut implement = false;
    let mut dismiss = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(
            RichText::new(ICON_PLAN)
                .font(egui::FontId::new(FS_SMALL, icon_font()))
                .color(c_accent()),
        );
        ui.label(
            RichText::new("Plan ready. Review it, then:")
                .size(FS_SMALL)
                .color(c_text_muted()),
        );
        if crate::ui::chrome::primary_button(ui, "Implement plan")
            .on_hover_text("Turn plan mode off and ask the agent to carry out the plan")
            .clicked()
        {
            implement = true;
        }
        if crate::ui::chrome::flat_button_icon(
            ui,
            "",
            "Keep planning",
            FS_SMALL,
            egui::vec2(0.0, CONTROL_HEIGHT),
            c_text_muted(),
        )
        .on_hover_text("Hide this; reply below to refine the plan")
        .clicked()
        {
            dismiss = true;
        }
    });
    ui.add_space(COMPOSER_GAP);
    (implement, dismiss)
}

impl OxiApp {
    pub(super) fn plan_mode_on(&self, key: SessionKey) -> bool {
        match self.run_state(key) {
            Some(run) => run.plan_mode,
            // Not opened since launch: what it will start with.
            None => key != self.active_session_key() && self.starts_in_plan_mode(key),
        }
    }

    /// Plan mode switch next to the attach button: a map glyph while off, an accent "Plan"
    /// chip while on. Plan mode keeps the agent read-only and asks for a plan; it stays on for
    /// the chat until switched off (click, Shift+Tab in the composer, or `/plan`).
    pub(super) fn render_plan_toggle(&mut self, ui: &mut Ui, key: SessionKey) {
        let on = self.plan_mode_on(key);
        let hover = if on {
            "Plan mode is on: the agent only investigates (read-only tools) and proposes a plan \
             you can implement in one click. Click, press Shift+Tab or send /plan to turn it off."
        } else {
            "Plan mode: the agent investigates without changing files and proposes a plan first \
             (Shift+Tab, or /plan)"
        };
        let resp = super::mode_toggle(ui, ICON_PLAN, "Plan", on, hover);
        resp.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), on, "Plan mode")
        });
        if resp.clicked() {
            self.act_in(key, Self::toggle_plan_mode);
        }
    }

    /// Turn plan mode on or off for the active chat (remembered for the workspace).
    pub(crate) fn toggle_plan_mode(&mut self) {
        let key = self.active_session_key();
        let run = self.run_state_mut(key);
        run.plan_mode = !run.plan_mode;
        let on = run.plan_mode;
        self.save_settings_quietly();
        self.conv.composers.focus_next_frame = true;
        crate::ui::chrome::show_toast(
            &self.conv.git_ctx,
            if on {
                "Plan mode on: read-only, proposes a plan first"
            } else {
                "Plan mode off"
            },
        );
    }

    /// After a plan-mode answer: offer to implement it (turns plan mode off and sends the go).
    pub(super) fn render_plan_ready_bar(&mut self, ui: &mut Ui, key: SessionKey) {
        let Some(run) = self.run_state(key) else {
            return;
        };
        let last_is_answer = self
            .session_by_key(key)
            .messages
            .last()
            .is_some_and(|m| m.role == MsgRole::Assistant && !m.streaming);
        if !run.last_turn_planned
            || run.waiting_response
            || run.stream_error.is_some()
            || !last_is_answer
        {
            return;
        }
        let (implement, dismiss) =
            render_plan_ready_actions(ui, self.composer(key).editing_last_prompt.is_some());
        if dismiss {
            self.run_state_mut(key).last_turn_planned = false;
        }
        if implement {
            self.act_in(key, Self::implement_plan);
        }
    }

    /// Turn plan mode off in the current chat and send the go, with what is written after it.
    fn implement_plan(&mut self) {
        let run = self.run_state_mut(self.active_session_key());
        run.plan_mode = false;
        run.last_turn_planned = false;
        self.save_settings_quietly();
        let input = &mut self.current_composer_mut().input;
        *input = match input.trim() {
            "" => "Implement the plan above.".to_string(),
            draft => format!("Implement the plan above. {draft}"),
        };
        self.send_message();
    }

    pub(super) fn render_task_panel(&mut self, ui: &mut Ui, key: SessionKey, server: Option<&str>) {
        if self.run_state(key).is_some_and(|run| run.progress_hidden) {
            return;
        }
        let running = self.waiting_response(key);
        let todos = visible_todos(&self.session_by_key(key).messages, running).unwrap_or_default();
        if todos.is_empty() && server.is_none() {
            return;
        }
        let fold_id = self.composer_input_id(key).with("tasks_folded");
        let action = progress_row(
            ui,
            fold_id,
            &todos,
            server,
            running && !self.remote_offline(key),
        );
        match action {
            Some(ProgressAction::Hide) => self.run_state_mut(key).progress_hidden = true,
            Some(ProgressAction::Stop) => self.act_in(key, Self::send_abort),
            None => {}
        }
        ui.add_space(COMPOSER_GAP);
    }
}

#[derive(Debug, PartialEq)]
enum ProgressAction {
    Hide,
    Stop,
}

fn server_badge(ui: &mut Ui, name: &str, has_tasks: bool) {
    let tip = format!(
        "Running on {name}\nYou can close oxi. The task keeps running on the server \
         until it finishes or needs your input."
    );
    ui.label(crate::ui::chrome::icon_glyph_rich(
        ICON_SERVER,
        FS_TINY,
        c_success(),
    ))
    .on_hover_text(&tip);
    // Keep room for the task count and current step on narrow screens.
    let width = ui.available_width();
    if has_tasks && width < 320.0 {
        return;
    }
    ui.scope(|ui| {
        if has_tasks {
            ui.set_max_width((width * 0.25).min(160.0));
        }
        ui.add(
            egui::Label::new(RichText::new(name).size(FS_SMALL).color(c_text_muted())).truncate(),
        )
        .on_hover_text(tip);
    });
}

fn progress_row(
    ui: &mut Ui,
    fold_id: Id,
    todos: &[TodoItem],
    server: Option<&str>,
    can_stop: bool,
) -> Option<ProgressAction> {
    let mut folded = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(fold_id))
        .unwrap_or(true);
    let mut action = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = SPACE_SM;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let close = crate::ui::chrome::icon_button_plain(ui, ICON_CLOSE, COMPACT_HEIGHT, false)
                .on_hover_text("Hide progress for this turn without stopping the agent");
            close.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Hide progress")
            });
            if close.clicked() {
                action = Some(ProgressAction::Hide);
            }
            if can_stop
                && crate::ui::chrome::mini_button(ui, "Stop")
                    .on_hover_text("Stop the entire response (Cmd/Ctrl+.)")
                    .clicked()
            {
                action = Some(ProgressAction::Stop);
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                if let Some(name) = server {
                    server_badge(ui, name, !todos.is_empty());
                }
                if !todos.is_empty() {
                    let done = todos
                        .iter()
                        .filter(|t| t.status == TodoStatus::Completed)
                        .count();
                    let current = todos
                        .iter()
                        .find(|t| t.status == TodoStatus::InProgress)
                        .filter(|_| folded && ui.available_width() > 180.0)
                        .map(|t| format!("· {}", t.content));
                    tray_fold_header(
                        ui,
                        fold_id,
                        &mut folded,
                        ICON_TASKS,
                        &format!("Tasks {done}/{}", todos.len()),
                        current.as_deref().map(|c| (c, c_text())),
                    );
                }
            });
        });
    });
    if !folded {
        for todo in todos.iter().take(MAX_TASK_ROWS) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.add_space(2.0);
                let (icon, icon_color, text) = match todo.status {
                    TodoStatus::Completed => (
                        ICON_CHECK,
                        c_accent(),
                        RichText::new(&todo.content)
                            .size(FS_SMALL)
                            .color(c_text_faint())
                            .strikethrough(),
                    ),
                    TodoStatus::InProgress => (
                        ICON_DOT_CIRCLE,
                        c_accent(),
                        strong_rich(&todo.content, FS_SMALL, c_text_strong()),
                    ),
                    TodoStatus::Pending => (
                        ICON_CIRCLE,
                        c_text_faint(),
                        RichText::new(&todo.content)
                            .size(FS_SMALL)
                            .color(c_text_muted()),
                    ),
                };
                ui.label(
                    RichText::new(icon)
                        .font(egui::FontId::new(FS_TINY, icon_font()))
                        .color(icon_color),
                );
                ui.add(egui::Label::new(text).wrap());
            });
        }
        if todos.len() > MAX_TASK_ROWS {
            ui.label(
                RichText::new(format!("… {} more", todos.len() - MAX_TASK_ROWS))
                    .size(FS_TINY)
                    .color(c_text_faint()),
            );
        }
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ChatMessage;
    use egui_kittest::kittest::Queryable;

    #[test]
    fn progress_starts_compact_and_distinguishes_hide_from_stop() {
        let todos = [
            TodoItem {
                content: "Check changes".repeat(12),
                status: TodoStatus::InProgress,
            },
            TodoItem {
                content: "Run tests".into(),
                status: TodoStatus::Pending,
            },
        ];
        for width in [280.0, 640.0] {
            let mut setup = false;
            let mut harness = egui_kittest::Harness::builder()
                .with_size(egui::vec2(width, 300.0))
                .build_ui_state(
                    |ui, action| {
                        if !setup {
                            crate::theme::apply_theme(ui.ctx(), "dark");
                            setup = true;
                            return;
                        }
                        let available = ui.available_width();
                        *action = progress_row(
                            ui,
                            Id::new("fold"),
                            &todos,
                            Some(&"server".repeat(32)),
                            true,
                        );
                        assert!(
                            ui.min_rect().width() <= available + 1.0,
                            "{width}: {:?}",
                            ui.min_rect()
                        );
                    },
                    None,
                );
            harness.run_steps(3);
            assert!(harness.query_by_label("Run tests").is_none());
            harness.get_by_label("Tasks 0/2").click();
            harness.run_steps(3);
            assert!(harness.query_by_label("Run tests").is_some());
            harness.get_by_label("Hide progress").click();
            harness.step();
            assert_eq!(*harness.state(), Some(ProgressAction::Hide));
            harness.get_by_label("Stop").click();
            harness.step();
            assert_eq!(*harness.state(), Some(ProgressAction::Stop));
        }
    }

    #[test]
    fn hiding_progress_is_scoped_to_one_turn() {
        let mut run = crate::app::state::SessionRunState::default();
        run.begin_waiting_response();
        run.progress_hidden = true;
        run.end_waiting_response();
        assert!(run.progress_hidden);
        run.begin_waiting_response();
        assert!(!run.progress_hidden);
    }

    #[test]
    fn plan_handoff_is_hidden_while_editing_a_prompt() {
        let mut setup = false;
        let mut harness = egui_kittest::Harness::builder().build_ui_state(
            |ui, state: &mut (bool, (bool, bool))| {
                if !setup {
                    crate::theme::apply_theme(ui.ctx(), "dark");
                    setup = true;
                    return;
                }
                state.1 = render_plan_ready_actions(ui, state.0);
            },
            (false, (false, false)),
        );
        harness.run_steps(3);
        assert!(harness.query_by_label("Implement plan").is_some());
        harness.state_mut().0 = true;
        harness.run_steps(3);
        assert!(harness.query_by_label("Implement plan").is_none());
        assert!(harness.query_by_label("Keep planning").is_none());
        assert_eq!(harness.state().1, (false, false));
        harness.state_mut().0 = false;
        harness.run_steps(3);
        harness.get_by_label("Implement plan").click();
        harness.step();
        assert_eq!(harness.state().1, (true, false));
    }

    fn todo_block(args: &str) -> AssistantBlock {
        AssistantBlock::Tool {
            tool_call_id: "t".into(),
            name: "todo_write".into(),
            args_summary: Some(args.into()),
            output: String::new(),
            diff: None,
            is_error: None,
            full_output_path: None,
            output_truncated: false,
            metadata: None,
        }
    }

    fn assistant() -> ChatMessage {
        ChatMessage {
            msg_id: crate::model::new_message_id(),
            created_at: chrono::Utc::now().timestamp_micros(),
            role: MsgRole::Assistant,
            text: String::new(),
            is_summary: false,
            attachments: Vec::new(),
            blocks: Vec::new(),
            streaming: false,
            started_at: None,
            worked_duration: None,
            route: None,
            changes: None,
            evidence: None,
        }
    }

    #[test]
    fn latest_todo_list_wins() {
        let mut first = assistant();
        first.blocks.push(todo_block(
            r#"{"todos":[{"content":"a","status":"pending"}]}"#,
        ));
        let mut second = assistant();
        second.blocks.push(todo_block(
            r#"{"todos":[{"content":"a","status":"completed"},{"content":"b","status":"in_progress"}]}"#,
        ));
        let todos = latest_todos(&[first, second]).unwrap();
        assert_eq!(todos.len(), 2);
        assert_eq!(todos[1].status, TodoStatus::InProgress);
        assert!(latest_todos(&[]).is_none());
    }

    #[test]
    fn checklist_shows_while_its_turn_runs_and_after_a_failure() {
        let list = |status: &str| {
            let mut m = assistant();
            m.blocks.push(todo_block(&format!(
                r#"{{"todos":[{{"content":"a","status":"completed"}},{{"content":"b","status":"{status}"}}]}}"#
            )));
            m
        };
        let user = ChatMessage {
            msg_id: crate::model::new_message_id(),
            created_at: chrono::Utc::now().timestamp_micros(),
            role: MsgRole::User,
            ..assistant()
        };
        // Written in the running turn, finished or not: shown.
        assert!(visible_todos(&[user.clone(), list("completed")], true).is_some());
        assert!(visible_todos(&[user.clone(), list("in_progress")], true).is_some());
        // The turn ended without ticking the last item: hidden, not stuck at 1/2.
        assert!(visible_todos(&[user.clone(), list("in_progress")], false).is_none());
        assert!(visible_todos(&[user.clone(), list("completed")], false).is_none());
        // The turn failed: the open list stays to show where it stopped.
        let mut failed = list("in_progress");
        failed.append_answer("\n[Error] quota\n");
        assert!(visible_todos(&[user.clone(), failed], false).is_some());
        // The next turn picks up an open list from the previous one while it runs...
        let carried = [user.clone(), list("pending"), user.clone(), assistant()];
        assert!(visible_todos(&carried, true).is_some());
        assert!(visible_todos(&carried, false).is_none());
        // ...but not a finished one, nor one from two turns back.
        let finished = [user.clone(), list("completed"), user.clone(), assistant()];
        assert!(visible_todos(&finished, true).is_none());
        let old = [
            user.clone(),
            list("pending"),
            user.clone(),
            assistant(),
            user,
            assistant(),
        ];
        assert!(visible_todos(&old, true).is_none());
    }
}
