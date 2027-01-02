//! The Scheduled tab: what the assistant does on its own and when, and the form that adds a
//! schedule or changes one.

use chrono::{Local, NaiveDate, NaiveTime, TimeZone as _, Timelike as _};

use super::widgets::{
    FormAction, add_button, confirm_delete, empty_note, form_card, row_button, scroll,
};
use super::*;
use crate::app::right_sidebar::{CONTENT_GAP, FIELD_GAP, LIST_GAP};
use crate::assistant::schedule::{EVERY_DAY, Weekly};
use crate::ui::select_menu::{SelectMenu, SelectOption};

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ScheduleRow {
    id: String,
    title: String,
    prompt: String,
    /// "Every day at 08:00".
    when: String,
    /// Its five cron fields, in the server's time; none for a one-time schedule.
    cron: Option<String>,
    enabled: bool,
    /// Ran once and has nothing left to do.
    done: bool,
    next_run: Option<i64>,
    last_run: Option<i64>,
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
            cron: v["cron"].as_str().map(str::to_string),
            enabled: v["enabled"].as_bool().unwrap_or(false),
            done: v["cron"].is_null() && next_run.is_none() && !v["last_run"].is_null(),
            next_run,
            last_run: v["last_run"].as_i64(),
            retry_at: v["retry_at"].as_i64(),
        }
    }

    /// Runs at set hours, unlike "every 30 minutes", which is the same in every time zone.
    fn goes_by_the_clock(&self) -> bool {
        let Some(cron) = &self.cron else {
            return false;
        };
        let mut fields = cron.split_whitespace().skip(1);
        let any_hour = fields.next().is_some_and(|hour| hour.starts_with('*'));
        !any_hour || fields.any(|field| field != "*")
    }

    /// When it runs and how it stands. A repeating one runs by the clock of its server, `zone`
    /// when that is another machine; the next run is always in this one's time.
    pub(super) fn state(&self, zone: Option<&str>) -> String {
        if let Some(at) = self.retry_at {
            return format!("Failed, tries again at {}", clock_time(at));
        }
        let mut when = self.when.clone();
        if let Some(zone) = zone.filter(|_| self.goes_by_the_clock()) {
            when = format!("{when} ({zone}\u{2019}s time)");
        }
        match self.next_run {
            _ if self.done => format!("{when} · done"),
            Some(at) if self.enabled => format!("{when} · next {}", short_time(at)),
            _ => format!("{when} · paused"),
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
    Local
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
    /// The schedule being added or changed.
    form: Option<ScheduleForm>,
    /// The schedule whose prompt shows.
    unfolded: Option<String>,
    /// The schedule whose deletion waits for a second click: there is no undo.
    confirm_delete: Option<String>,
}

impl SchedulesTab {
    pub(super) fn settle(&mut self, id: u64, result: &Result<Value, String>) -> bool {
        SaveState::settle(&mut self.form, |form| &mut form.save, id, result)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Repeat {
    Once,
    Daily,
    Weekly,
    /// The cron as it is written.
    Custom,
}

impl Repeat {
    const ALL: [(Self, &str); 4] = [
        (Self::Once, "Once"),
        (Self::Daily, "Daily"),
        (Self::Weekly, "Weekly"),
        (Self::Custom, "Custom (cron)"),
    ];
}

/// When a schedule runs, as the server takes it.
#[derive(Clone, Debug, PartialEq)]
enum Timing {
    /// A moment, with its offset: the server may be in another time zone.
    At(String),
    Cron(String),
}

struct ScheduleForm {
    /// The schedule it changes; none adds one.
    id: Option<String>,
    title: String,
    prompt: String,
    repeat: Repeat,
    /// `2026-12-29`
    date: String,
    /// `08:00`
    time: String,
    /// Bit 0 is Sunday.
    weekdays: u8,
    cron: String,
    /// When the schedule it changes runs. It is only sent once it differs: the server refuses a
    /// time that went by.
    before: Option<Timing>,
    /// It changes one that ran and is over. A new time switches it on again.
    done: bool,
    save: SaveState,
}

impl ScheduleForm {
    fn new(now: chrono::DateTime<Local>) -> Self {
        let next_hour = now + chrono::Duration::hours(1);
        let next_hour = next_hour.with_minute(0).unwrap_or(next_hour);
        Self {
            id: None,
            title: String::new(),
            prompt: String::new(),
            repeat: Repeat::Daily,
            date: next_hour.format("%Y-%m-%d").to_string(),
            time: next_hour.format("%H:%M").to_string(),
            // Monday to Friday.
            weekdays: 0b011_1110,
            cron: String::new(),
            before: None,
            done: false,
            save: SaveState::default(),
        }
    }

    fn of(item: &ScheduleRow, now: chrono::DateTime<Local>) -> Self {
        let mut form = Self {
            id: Some(item.id.clone()),
            title: item.title.clone(),
            prompt: item.prompt.clone(),
            done: item.done,
            ..Self::new(now)
        };
        if let Some(cron) = &item.cron {
            form.cron = cron.clone();
            form.repeat = Repeat::Custom;
            if let Some(weekly) = Weekly::from_cron(cron) {
                form.time = format!("{:02}:{:02}", weekly.hour, weekly.minute);
                form.repeat = Repeat::Daily;
                if weekly.weekdays != EVERY_DAY {
                    form.repeat = Repeat::Weekly;
                    form.weekdays = weekly.weekdays;
                }
            }
        } else {
            form.repeat = Repeat::Once;
            if let Some(at) = item.next_run.or(item.last_run) {
                form.date = format_time(at, "%Y-%m-%d");
                form.time = format_time(at, "%H:%M");
            }
        }
        form.before = form.timing().ok();
        form
    }

    /// When it runs, or what is wrong with what was typed.
    fn timing(&self) -> Result<Timing, &'static str> {
        if self.repeat == Repeat::Custom {
            let cron = self.cron.trim();
            return if cron.is_empty() {
                Err("Give the five cron fields")
            } else {
                Ok(Timing::Cron(cron.to_string()))
            };
        }
        let time = NaiveTime::parse_from_str(self.time.trim(), "%H:%M")
            .map_err(|_| "Give the time like 08:00")?;
        let weekly = |weekdays| {
            let (hour, minute) = (time.hour(), time.minute());
            let weekly = Weekly {
                hour,
                minute,
                weekdays,
            };
            Ok(Timing::Cron(weekly.to_cron()))
        };
        match self.repeat {
            Repeat::Daily => weekly(EVERY_DAY),
            Repeat::Weekly if self.weekdays == 0 => Err("Pick at least one day"),
            Repeat::Weekly => weekly(self.weekdays),
            Repeat::Once | Repeat::Custom => {
                let date = NaiveDate::parse_from_str(self.date.trim(), "%Y-%m-%d")
                    .map_err(|_| "Give the date like 2026-12-29")?;
                let at = Local.from_local_datetime(&date.and_time(time)).earliest();
                let at = at.ok_or("The clocks skip that time")?;
                Ok(Timing::At(at.to_rfc3339()))
            }
        }
    }

    fn params(&self) -> Value {
        let mut params = json!({"title": self.title.trim(), "prompt": self.prompt.trim()});
        if let Some(id) = &self.id {
            params["id"] = json!(id);
        }
        let timing = self.timing().ok();
        let timing = timing.filter(|timing| Some(timing) != self.before.as_ref());
        if self.done && timing.is_some() {
            params["enabled"] = json!(true);
        }
        match timing {
            Some(Timing::At(at)) => params["at"] = json!(at),
            Some(Timing::Cron(cron)) => params["cron"] = json!(cron),
            None => {}
        }
        params
    }

    fn show(
        &mut self,
        ui: &mut Ui,
        zone: Option<&str>,
        unavailable: Option<&str>,
    ) -> Option<FormAction> {
        let title = if self.id.is_some() {
            "Edit schedule"
        } else {
            "New schedule"
        };
        let timing = self.timing();
        let missing = if self.title.trim().is_empty() || self.prompt.trim().is_empty() {
            Some("Fill in the title and what to do")
        } else {
            timing.as_ref().err().copied()
        };
        let save = std::mem::take(&mut self.save);
        let action = form_card(ui, title, &save, unavailable.or(missing), |ui| {
            chrome::settings_text_field(ui, &mut self.title, "Title, e.g. Morning report");
            chrome::settings_text_area(ui, &mut self.prompt, "What the assistant should do", 3);
            self.show_timing(ui);
            let note = match (&timing, self.repeat, zone) {
                (Err(wrong), ..) => Some((*wrong).to_string()),
                (_, Repeat::Once, Some(_)) => Some("In your time".to_string()),
                (_, _, Some(zone)) => Some(format!("In {zone}\u{2019}s time")),
                _ => None,
            };
            if let Some(note) = note {
                let color = if timing.is_err() {
                    c_warning_fg()
                } else {
                    c_text_muted()
                };
                ui.label(RichText::new(note).size(FS_TINY).color(color));
            }
        });
        self.save = save;
        action
    }

    /// How often, then the fields that takes.
    fn show_timing(&mut self, ui: &mut Ui) {
        const TIME_W: f32 = 64.0;
        let label = Repeat::ALL
            .iter()
            .find(|(repeat, _)| *repeat == self.repeat);
        let picked = SelectMenu::new("assistant_schedule_repeat", label.map_or("", |l| l.1))
            .framed(ui.available_width())
            .show(ui, || {
                let options = Repeat::ALL.iter();
                options
                    .map(|(repeat, label)| SelectOption::new(*label, *repeat == self.repeat))
                    .collect()
            });
        if let Some(i) = picked {
            let repeat = Repeat::ALL[i].0;
            // Custom starts from what was picked before, unless it has a cron already.
            if repeat == Repeat::Custom
                && self.cron.trim().is_empty()
                && let Ok(Timing::Cron(cron)) = self.timing()
            {
                self.cron = cron;
            }
            self.repeat = repeat;
        }
        match self.repeat {
            Repeat::Once => {
                ui.horizontal(|ui| {
                    chrome::settings_text_field_width(ui, &mut self.date, "2026-12-29", 104.0);
                    chrome::settings_text_field_width(ui, &mut self.time, "08:00", TIME_W);
                });
            }
            Repeat::Daily => {
                chrome::settings_text_field_width(ui, &mut self.time, "08:00", TIME_W);
            }
            Repeat::Weekly => {
                self.show_weekdays(ui);
                chrome::settings_text_field_width(ui, &mut self.time, "08:00", TIME_W);
            }
            Repeat::Custom => {
                let hint = "minute hour day month weekday";
                chrome::settings_text_field(ui, &mut self.cron, hint);
            }
        }
    }

    fn show_weekdays(&mut self, ui: &mut Ui) {
        // The week starts on Monday, the bits on Sunday.
        const DAYS: [(u8, &str); 7] = [
            (1, "Monday"),
            (2, "Tuesday"),
            (3, "Wednesday"),
            (4, "Thursday"),
            (5, "Friday"),
            (6, "Saturday"),
            (0, "Sunday"),
        ];
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.spacing_mut().button_padding.x = 0.0;
            for (day, name) in DAYS {
                let on = self.weekdays & (1 << day) != 0;
                let (fill, border, ink) = if on {
                    (c_pill_selected_bg(), c_pill_selected_border(), c_accent())
                } else {
                    (c_bg_input(), c_border_subtle(), c_text_muted())
                };
                let button = egui::Button::new(RichText::new(&name[..2]).size(FS_TINY).color(ink))
                    .fill(fill)
                    .stroke(egui::Stroke::new(1.0, border))
                    .corner_radius(CornerRadius::same(RADIUS_CHIP))
                    .min_size(egui::vec2(24.0, COMPACT_HEIGHT));
                let button = ui.add(button);
                button.widget_info(|| {
                    egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, name)
                });
                chrome::keyboard_focus_ring(ui, &button, CornerRadius::same(RADIUS_CHIP));
                if button.on_hover_text(name).clicked() {
                    self.weekdays ^= 1 << day;
                }
            }
        });
    }
}

impl OxiApp {
    /// The Scheduled tab of the right sidebar.
    pub(in crate::app) fn render_assistant_schedules(&mut self, ui: &mut Ui) {
        let unavailable = self.assistant_unavailable_message();
        let available = unavailable.is_none();
        let info = self.assistant_info();
        let schedules = info.map(|info| info.schedules.clone()).unwrap_or_default();
        let mut tab = std::mem::take(&mut self.assistant_panel().schedules);
        let zone = self.assistant_schedule_zone();
        let mut ask = None;
        let mut action = None;
        ui.add_space(CONTENT_GAP);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // One form at a time, so opening another never drops what was typed.
                let can_open = available && tab.form.is_none();
                if add_button(ui, "Add a schedule", can_open) {
                    tab.form = Some(ScheduleForm::new(Local::now()));
                }
            });
        });
        ui.add_space(FIELD_GAP);
        scroll(ui, "assistant_schedules", |ui| {
            if let Some(form) = &mut tab.form {
                action = form.show(ui, zone.as_deref(), unavailable.as_deref());
                ui.add_space(LIST_GAP);
            }
            if schedules.is_empty() {
                empty_note(
                    ui,
                    "Nothing yet. Tell the assistant what you want and when, like \u{201c}every \
                     morning, send me a report\u{201d}, or add it.",
                );
            }
            for (i, item) in schedules.iter().enumerate() {
                if i > 0 {
                    ui.add_space(4.0);
                    chrome::hairline(ui);
                    ui.add_space(4.0);
                }
                ui.push_id(&item.id, |ui| {
                    let state = item.state(zone.as_deref());
                    render_schedule(ui, item, state, &mut tab, available, &mut ask);
                });
            }
        });
        match (action, &mut tab.form) {
            (Some(FormAction::Save), Some(form)) => {
                let method = if form.id.is_some() {
                    "schedule.update"
                } else {
                    "schedule.create"
                };
                let params = form.params();
                form.save = self.send_assistant_form(method, params);
            }
            (Some(FormAction::Cancel), _) => tab.form = None,
            _ => {}
        }
        self.assistant_panel().schedules = tab;
        if let Some((method, params)) = ask {
            self.route_assistant_action(method, params, "Could not change the schedule");
        }
    }

    /// The machine whose clock repeating schedules go by, when it is not this one.
    fn assistant_schedule_zone(&self) -> Option<String> {
        let host = self.assistant_daemon_host();
        (host != LOCAL_MACHINE).then(|| self.conv.servers.display_name(host))
    }
}

/// One schedule: its title and state, which unfold its prompt, and what can be done with it.
fn render_schedule(
    ui: &mut Ui,
    item: &ScheduleRow,
    state: String,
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
                if let Some(sure) = confirm_delete(ui, available) {
                    tab.confirm_delete = None;
                    if sure {
                        *ask = Some(("schedule.delete", json!({"id": item.id})));
                    }
                }
            } else {
                if row_button(ui, ICON_TRASH, "Delete\u{2026}", label("Delete"), available) {
                    tab.confirm_delete = Some(item.id.clone());
                }
                let can_edit = available && tab.form.is_none();
                if row_button(ui, ICON_PENCIL, "Edit", label("Edit"), can_edit) {
                    tab.form = Some(ScheduleForm::of(item, Local::now()));
                    tab.confirm_delete = None;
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

#[cfg(test)]
mod tests {
    use super::super::tests::{Tab, click, fill, tab_harness};
    use super::*;
    use crate::settings::RightSidebarTab;
    use egui_kittest::kittest::Queryable as _;

    fn row(wire: Value) -> ScheduleRow {
        let mut row = json!({"id": "a", "title": "Report", "prompt": "Sum up", "enabled": true});
        let given = wire.as_object().unwrap().clone();
        row.as_object_mut().unwrap().extend(given);
        ScheduleRow::from_wire(&row)
    }

    fn scheduled(rows: Value) -> Tab {
        tab_harness(RightSidebarTab::Scheduled, json!({"schedules": rows}))
    }

    /// 29 December 2026, 08:30 on this machine's clock.
    fn morning() -> chrono::DateTime<Local> {
        Local.with_ymd_and_hms(2026, 12, 29, 8, 30, 0).unwrap()
    }

    #[test]
    fn repeating_times_name_the_clock_they_go_by_when_it_is_not_this_one() {
        let when = |when: &str, cron: Value| row(json!({"when": when, "cron": cron}));
        let daily = when("Every day at 08:00", json!("0 8 * * *"));
        assert_eq!(daily.state(None), "Every day at 08:00 \u{b7} paused");
        assert_eq!(
            daily.state(Some("mini")),
            "Every day at 08:00 (mini\u{2019}s time) \u{b7} paused"
        );
        let often = when("Every 30 minutes", json!("*/30 * * * *"));
        assert_eq!(often.state(Some("mini")), "Every 30 minutes \u{b7} paused");
        let once = when("Once", Value::Null);
        assert_eq!(once.state(Some("mini")), "Once \u{b7} paused");
    }

    #[test]
    fn each_choice_becomes_what_the_server_takes() {
        let mut form = ScheduleForm::new(morning());
        form.time = "8:05".into();
        assert_eq!(form.timing(), Ok(Timing::Cron("5 8 * * *".into())));
        form.repeat = Repeat::Weekly;
        assert_eq!(form.timing(), Ok(Timing::Cron("5 8 * * 1,2,3,4,5".into())));
        form.weekdays = 0;
        assert_eq!(form.timing(), Err("Pick at least one day"));
        form.repeat = Repeat::Custom;
        assert_eq!(form.timing(), Err("Give the five cron fields"));

        form.repeat = Repeat::Once;
        form.time = "08:30".into();
        let Ok(Timing::At(at)) = form.timing() else {
            panic!("a moment");
        };
        let at = chrono::DateTime::parse_from_rfc3339(&at).unwrap();
        assert_eq!(at, morning(), "the offset keeps it exact elsewhere");
        form.date = "tomorrow".into();
        assert_eq!(form.timing(), Err("Give the date like 2026-12-29"));
    }

    #[test]
    fn a_schedule_opens_in_the_choice_that_fits_it() {
        let open = |cron: &str| ScheduleForm::of(&row(json!({"cron": cron})), morning());
        let daily = open("0 8 * * *");
        assert_eq!(
            (daily.repeat, daily.time.as_str()),
            (Repeat::Daily, "08:00")
        );
        let weekly = open("15 9 * * 1,3");
        assert_eq!((weekly.repeat, weekly.weekdays), (Repeat::Weekly, 0b1010));
        let custom = open("*/30 * * * *");
        assert_eq!(custom.repeat, Repeat::Custom);
        assert_eq!(custom.cron, "*/30 * * * *");
        let at = morning().timestamp();
        let once = ScheduleForm::of(&row(json!({"next_run": at})), morning());
        assert_eq!(once.repeat, Repeat::Once);
        assert_eq!((&*once.date, &*once.time), ("2026-12-29", "08:30"));
    }

    #[test]
    fn a_time_left_as_it_was_is_not_sent() {
        let item = row(json!({"next_run": morning().timestamp()}));
        let mut form = ScheduleForm::of(&item, morning());
        form.title = "Summary".into();
        let params = json!({"id": "a", "title": "Summary", "prompt": "Sum up"});
        assert_eq!(form.params(), params);
        form.repeat = Repeat::Daily;
        assert_eq!(form.params()["cron"], "30 8 * * *");
    }

    #[test]
    fn a_one_time_schedule_that_ran_runs_again_only_at_a_new_time() {
        let ran = morning().timestamp();
        let item = row(json!({"enabled": false, "last_run": ran}));
        let mut form = ScheduleForm::of(&item, morning());
        assert_eq!((&*form.date, &*form.time), ("2026-12-29", "08:30"));
        form.title = "Summary".into();
        let params = json!({"id": "a", "title": "Summary", "prompt": "Sum up"});
        assert_eq!(form.params(), params);
        form.date = "2026-12-30".into();
        assert_eq!(form.params()["enabled"], true);
        assert!(form.params()["at"].is_string());
    }

    #[test]
    fn adding_one_keeps_it_until_the_server_took_it() {
        let mut tab = scheduled(json!([]));
        click(&mut tab, "Add a schedule");
        fill(&mut tab, "Title, e.g. Morning report", "Report");
        fill(&mut tab, "What the assistant should do", "Sum up");
        click(&mut tab, "Save");
        tab.get_by_label("Not connected to the assistant's server");
        tab.get_by_label("New schedule");

        let form = |tab: &mut Tab| tab.state_mut().assistant_panel().schedules.form.take();
        let mut sent = form(&mut tab).unwrap();
        assert_eq!(sent.params()["title"], "Report");
        sent.save.asked = Some(9);
        tab.state_mut().assistant_panel().schedules.form = Some(sent);
        let past = "2020-01-01 08:00 is in the past";
        tab.state_mut().on_assistant_form_saved(9, Err(past.into()));
        tab.run_steps(3);
        tab.get_by_label(past);
        click(&mut tab, "Cancel");
        assert!(form(&mut tab).is_none());
    }

    #[test]
    fn a_row_unfolds_its_prompt_and_deleting_it_asks_again() {
        let mut tab = scheduled(json!([
            {"id": "a", "title": "Report", "prompt": "Sum up yesterday", "when": "Once"},
        ]));
        assert!(tab.query_by_label("Sum up yesterday").is_none());
        tab.get_by_label("Report").click();
        tab.run_steps(3);
        tab.get_by_label("Sum up yesterday");

        click(&mut tab, "Delete \u{201c}Report\u{201d}");
        assert!(tab.state().conv.sidebar.notice.is_none());
        click(&mut tab, "Delete");
        let notice = tab.state().conv.sidebar.notice.clone();
        assert!(notice.unwrap().contains("not connected"), "it was sent");
    }
}
