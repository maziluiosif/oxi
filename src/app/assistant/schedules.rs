//! The Scheduled tab: what the assistant does on its own and when.

use super::home::{empty_note, scroll};
use super::memory::{confirm_delete, row_button};
use super::*;
use crate::app::right_sidebar::CONTENT_GAP;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ScheduleRow {
    id: String,
    title: String,
    prompt: String,
    /// "Every day at 08:00".
    when: String,
    enabled: bool,
    /// Ran once and has nothing left to do.
    done: bool,
    next_run: Option<i64>,
    /// Its last run failed and is tried again then.
    retry_at: Option<i64>,
}

impl ScheduleRow {
    fn from_wire(v: &Value) -> Self {
        let text = |key: &str| v[key].as_str().unwrap_or_default().to_string();
        let next_run = v["next_run"].as_i64();
        Self {
            id: text("id"),
            title: text("title"),
            prompt: text("prompt"),
            when: text("when"),
            enabled: v["enabled"].as_bool().unwrap_or(false),
            done: v["cron"].is_null() && next_run.is_none() && !v["last_run"].is_null(),
            next_run,
            retry_at: v["retry_at"].as_i64(),
        }
    }

    pub(super) fn state(&self) -> String {
        if let Some(at) = self.retry_at {
            return format!("Failed, tries again at {}", clock_time(at));
        }
        match self.next_run {
            _ if self.done => format!("{} · done", self.when),
            Some(at) if self.enabled => {
                format!("{} · next {}", self.when, short_time(at))
            }
            _ => format!("{} · paused", self.when),
        }
    }
}

/// "Wed 23 Dec 08:00", in local time.
fn short_time(secs: i64) -> String {
    format_time(secs, "%a %-d %b %H:%M")
}

/// "08:12": enough for something minutes away.
fn clock_time(secs: i64) -> String {
    format_time(secs, "%H:%M")
}

fn format_time(secs: i64, format: &str) -> String {
    use chrono::TimeZone as _;
    chrono::Local
        .timestamp_opt(secs, 0)
        .single()
        .map(|t| t.format(format).to_string())
        .unwrap_or_default()
}

pub(super) fn schedules_from_wire(list: &Value) -> Vec<ScheduleRow> {
    list.as_array()
        .into_iter()
        .flatten()
        .map(ScheduleRow::from_wire)
        .collect()
}

#[derive(Default)]
pub(super) struct SchedulesTab {
    /// The schedule whose prompt shows.
    unfolded: Option<String>,
    /// The schedule whose deletion waits for a second click: there is no undo.
    confirm_delete: Option<String>,
}

impl SchedulesTab {
    pub(super) fn settle(&mut self, _id: u64, _result: &Result<Value, String>) -> bool {
        false
    }
}

impl OxiApp {
    /// The Scheduled tab of the right sidebar.
    pub(in crate::app) fn render_assistant_schedules(&mut self, ui: &mut Ui) {
        let available = self.assistant_hub_unavailable_message().is_none();
        let info = self.assistant_info();
        let schedules = info.map(|info| info.schedules.clone()).unwrap_or_default();
        let mut tab = std::mem::take(&mut self.conv.assistant_panel.schedules);
        let mut ask = None;
        ui.add_space(CONTENT_GAP);
        scroll(ui, "assistant_schedules", |ui| {
            if schedules.is_empty() {
                empty_note(
                    ui,
                    "Nothing yet. Tell the assistant what you want and when, like \u{201c}every \
                     morning, send me a report\u{201d}.",
                );
            }
            for (i, item) in schedules.iter().enumerate() {
                if i > 0 {
                    ui.add_space(4.0);
                    chrome::hairline(ui);
                    ui.add_space(4.0);
                }
                ui.push_id(&item.id, |ui| {
                    render_schedule(ui, item, &mut tab, available, &mut ask);
                });
            }
        });
        self.conv.assistant_panel.schedules = tab;
        if let Some((method, params)) = ask {
            self.route_assistant_action(method, params, "Could not change the schedule");
        }
    }
}

/// One schedule: its title and state, which unfold its prompt, and what can be done with it.
fn render_schedule(
    ui: &mut Ui,
    item: &ScheduleRow,
    tab: &mut SchedulesTab,
    available: bool,
    ask: &mut Option<(&'static str, Value)>,
) {
    let label = |what: &str| format!("{what} \u{201c}{}\u{201d}", item.title);
    let unfolded = tab.unfolded.as_ref() == Some(&item.id);
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if tab.confirm_delete.as_ref() == Some(&item.id) {
                if let Some(sure) = confirm_delete(ui) {
                    tab.confirm_delete = None;
                    if sure {
                        *ask = Some(("schedule.delete", json!({"id": item.id})));
                    }
                }
            } else {
                if row_button(ui, ICON_TRASH, "Delete\u{2026}", label("Delete"), available) {
                    tab.confirm_delete = Some(item.id.clone());
                }
                if row_button(ui, ICON_PLAY, "Run now", label("Run"), available) {
                    *ask = Some(("schedule.run", json!({"id": item.id})));
                }
                if !item.done {
                    let mut on = item.enabled;
                    let hint = if on { "Pause" } else { "Resume" };
                    let toggle = ui.add_enabled_ui(available, |ui| {
                        chrome::toggle(ui, &mut on, "").on_hover_text(hint)
                    });
                    toggle.inner.widget_info(|| {
                        let kind = egui::WidgetType::Checkbox;
                        egui::WidgetInfo::selected(kind, available, item.enabled, label("Enable"))
                    });
                    if on != item.enabled {
                        let params = json!({"id": item.id, "enabled": on});
                        *ask = Some(("schedule.update", params));
                    }
                }
            }
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                let title = RichText::new(&item.title).size(FS_SMALL).color(c_text());
                let title = egui::Label::new(title).truncate().sense(Sense::click());
                let title = ui
                    .add(title)
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(if unfolded {
                        "Hide the prompt"
                    } else {
                        "Show the prompt"
                    });
                title.widget_info(|| {
                    let kind = egui::WidgetType::CollapsingHeader;
                    egui::WidgetInfo::selected(kind, true, unfolded, &item.title)
                });
                if title.clicked() {
                    tab.unfolded = (!unfolded).then(|| item.id.clone());
                }
                let color = if item.retry_at.is_some() {
                    c_warning_fg()
                } else {
                    c_text_muted()
                };
                let state = item.state();
                let text = RichText::new(&state).size(FS_TINY).color(color);
                ui.add(egui::Label::new(text).truncate())
                    .on_hover_text(state);
            });
        });
    });
    if unfolded {
        ui.add_space(4.0);
        let prompt = RichText::new(&item.prompt).size(FS_SMALL);
        let prompt = egui::Label::new(prompt.color(c_text_muted()));
        ui.add(prompt.wrap().selectable(true));
    }
}
