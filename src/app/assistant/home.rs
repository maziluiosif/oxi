//! The Home tab: the hub the assistant runs on, the work it has going on in projects, and its
//! conversation: how much it holds and the ways to make it smaller.

use eframe::egui::{ScrollArea, scroll_area::ScrollBarVisibility};

use super::*;
use crate::app::right_sidebar::{CONTENT_GAP, FIELD_GAP, PADDING};
use crate::ui::scrollbar::ScrollAreaExt as _;

pub(super) const START_FRESH_HINT: &str = "A blank conversation; this one stays in History";
/// Between Home's sections.
const SECTION_GAP: f32 = 14.0;

impl AssistantContextInfo {
    /// What the conversation holds, a name and a figure each.
    fn figures(&self) -> [(&'static str, String); 4] {
        let tokens = if self.estimated_tokens >= 1_000 {
            format!("{:.1}k", self.estimated_tokens as f32 / 1_000.0)
        } else {
            self.estimated_tokens.to_string()
        };
        [
            ("Turns", self.turns.to_string()),
            ("Tokens", tokens),
            ("Times compacted", self.compactions.to_string()),
            ("Earlier chapters", self.chapters_rotated.to_string()),
        ]
    }
}

pub(super) fn section_title(ui: &mut Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .font(FontId::new(FS_TINY, strong_font()))
            .color(c_sidebar_section()),
    );
}

/// The faint text of an empty list.
pub(super) fn empty_note(ui: &mut Ui, text: &str) {
    let text = RichText::new(text).size(FS_SMALL).color(c_text_muted());
    ui.add(egui::Label::new(text).wrap());
}

/// The scrolling part of a tab.
pub(super) fn scroll(ui: &mut Ui, id: &str, add_contents: impl FnOnce(&mut Ui)) {
    ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink([false, false])
        .scroll_bar_visibility(ScrollBarVisibility::VisibleWhenNeeded)
        .show_in_padding(ui, PADDING, add_contents);
}

impl OxiApp {
    /// The Home tab of the right sidebar.
    pub(in crate::app) fn render_assistant_home(&mut self, ui: &mut Ui) {
        ui.add_space(CONTENT_GAP);
        scroll(ui, "assistant_home", |ui| {
            self.render_assistant_hub(ui);
            self.render_assistant_tasks(ui);
            self.render_assistant_conversation(ui);
        });
    }

    /// The hub's name and state, and the controls of its standbys. Nothing without a hub.
    fn render_assistant_hub(&mut self, ui: &mut Ui) {
        let name = self.assistant_hub_display_name();
        if name.is_none() && self.conv.settings.assistant_hosts.len() < 2 {
            return;
        }
        section_title(ui, "Hub");
        if let Some(name) = name {
            let status = self.assistant_hub_status();
            let (label, color) = match &status {
                AssistantHubStatus::Ready => ("Connected", c_success()),
                AssistantHubStatus::Connecting | AssistantHubStatus::Loading => {
                    ("Connecting\u{2026}", c_text_muted())
                }
                AssistantHubStatus::Unsupported(_) => ("Update required", c_warning_fg()),
                AssistantHubStatus::Offline(_) => ("Offline", c_warning_fg()),
                AssistantHubStatus::Local => ("Local", c_text_muted()),
            };
            let ready = matches!(
                status,
                AssistantHubStatus::Local | AssistantHubStatus::Ready
            );
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !ready && chrome::mini_button(ui, "Reconnect").clicked() {
                        self.reconnect_assistant_hub();
                    }
                    ui.label(RichText::new(label).size(FS_TINY).color(color));
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let name = RichText::new(name).size(FS_SMALL).color(c_text());
                        ui.add(egui::Label::new(name).truncate());
                    });
                });
            });
            if let Some(message) = self.assistant_hub_unavailable_message() {
                let message = RichText::new(message).size(FS_TINY).color(c_warning_fg());
                ui.add(egui::Label::new(message).wrap());
            }
        }
        self.hub_banner(ui, true);
        ui.add_space(SECTION_GAP);
    }

    /// What the conversation holds, and the ways to start over or shorten it.
    fn render_assistant_conversation(&mut self, ui: &mut Ui) {
        section_title(ui, "Conversation");
        let context = self.assistant_info().and_then(|info| info.context.clone());
        if let Some(context) = &context {
            for (name, figure) in context.figures() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(name).size(FS_SMALL).color(c_text_muted()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(figure).size(FS_SMALL).color(c_text()));
                    });
                });
            }
        }
        let compacting = context.is_some_and(|context| context.compacting);
        if compacting {
            ui.horizontal(|ui| {
                crate::theme::small_spinner(ui);
                let text = RichText::new("Compacting\u{2026}").size(FS_TINY);
                ui.label(text.color(c_text_muted()));
            });
        }
        ui.add_space(FIELD_GAP);
        let unavailable = self.assistant_hub_unavailable_message();
        ui.horizontal_wrapped(|ui| {
            if unavailable.is_some() {
                ui.disable();
            }
            let button = |ui: &mut Ui, label: &str, hint: &str| {
                let button = chrome::mini_button(ui, label).on_hover_text(hint);
                let why = unavailable.as_deref().unwrap_or("Compacting already");
                button.on_disabled_hover_text(why).clicked()
            };
            if button(ui, "Start fresh", START_FRESH_HINT) {
                self.start_fresh_assistant();
            }
            if button(
                ui,
                "New chapter",
                "Archive this chat and continue in a new one with a handoff summary",
            ) {
                self.context_action("assistant.rotate");
            }
            if compacting {
                ui.disable();
            }
            if button(
                ui,
                "Compact now",
                "Summarize older turns while keeping recent messages intact",
            ) {
                self.context_action("assistant.compact");
            }
        });
    }

    fn context_action(&mut self, method: &str) {
        self.route_assistant_action(method, json!({}), "Could not update assistant context");
    }

    /// "Working for you": each task it handed to a project, with a way to look at it or stop it.
    fn render_assistant_tasks(&mut self, ui: &mut Ui) {
        struct TaskRow {
            parent: String,
            task: String,
            title: String,
            state: crate::delegation::TaskState,
            chat: Option<String>,
            root: Option<String>,
            error: Option<String>,
            /// What it does now and for how long, or why it stopped.
            detail: String,
            needs_you: bool,
            resumable: bool,
        }
        let host = self.assistant_daemon_host().to_string();
        let rows: Vec<TaskRow> = self
            .assistant_tasks()
            .into_iter()
            .map(|t| TaskRow {
                parent: t.parent.clone(),
                task: t.status.task.clone(),
                title: t.status.title.clone(),
                state: t.status.state,
                chat: t.chat_location(),
                root: t.chat_root(),
                error: t.status.error.clone(),
                detail: if t.status.state.ended() {
                    "Interrupted".to_string()
                } else {
                    let state = match &t.activity {
                        _ if t.needs_approval => "Waits for your answer",
                        Some(activity) => activity.as_str(),
                        None if t.status.state == crate::delegation::TaskState::Starting => {
                            "Starting"
                        }
                        None => "Working",
                    };
                    let time = t.running_for().map(|t| format!("{t} · "));
                    format!("{}{state}", time.unwrap_or_default())
                },
                needs_you: t.needs_approval,
                resumable: t.resumable,
            })
            .collect();
        if rows.is_empty() {
            return;
        }
        section_title(ui, "Working for you");
        let mut open: Option<&TaskRow> = None;
        let mut stop: Option<&TaskRow> = None;
        let mut resume: Option<&TaskRow> = None;
        let mut dismiss: Option<&TaskRow> = None;
        for row in &rows {
            ui.push_id(&row.task, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let ended = row.state.ended();
                    if ended || row.needs_you {
                        ui.label(
                            RichText::new(ICON_WARNING)
                                .font(FontId::new(FS_SMALL, icon_font()))
                                .color(c_warning_fg()),
                        );
                    } else {
                        crate::theme::small_spinner(ui);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ended
                            && chrome::dismiss_button(ui)
                                .on_hover_text("Dismiss")
                                .clicked()
                        {
                            dismiss = Some(row);
                        }
                        if row.resumable
                            && chrome::mini_button(ui, "Resume")
                                .on_hover_text("Go on where it was cut short")
                                .clicked()
                        {
                            resume = Some(row);
                        }
                        if !ended
                            && chrome::mini_button(ui, "Stop")
                                .on_hover_text("Stop this task")
                                .clicked()
                        {
                            stop = Some(row);
                        }
                        if row.chat.is_some()
                            && chrome::mini_button(
                                ui,
                                if row.needs_you { "Answer" } else { "Open" },
                            )
                            .on_hover_text("Show the task's chat")
                            .clicked()
                        {
                            open = Some(row);
                        }
                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&row.title).size(FS_SMALL).color(c_text()),
                                )
                                .truncate(),
                            );
                            let color = if ended || row.needs_you {
                                c_warning_fg()
                            } else {
                                c_text_muted()
                            };
                            let detail = ui.add(
                                egui::Label::new(
                                    RichText::new(&row.detail).size(FS_TINY).color(color),
                                )
                                .truncate(),
                            );
                            if let Some(error) = &row.error {
                                detail.on_hover_text(error);
                            }
                        });
                    });
                });
            });
        }
        if let Some(row) = stop {
            self.remote_cancel_delegation(&host, &row.parent, &row.task);
        }
        if let Some(row) = resume {
            self.remote_resume_delegation(&host, &row.parent, &row.task);
        }
        if let Some(row) = dismiss {
            self.remote_dismiss_delegation(&host, &row.parent, &row.task);
        }
        if let Some(row) = open
            && let Some(chat) = &row.chat
        {
            self.open_chat_in(chat, row.root.as_deref());
        }
        ui.add_space(SECTION_GAP);
    }
}
