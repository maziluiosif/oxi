//! The Memory tab: what the assistant remembers between chats, and the form that adds an entry
//! or changes one.

use super::home::{empty_note, scroll};
use super::*;
use crate::app::right_sidebar::{CONTENT_GAP, FIELD_GAP, LIST_GAP};
use crate::ui::select_menu::{SelectMenu, SelectOption};

const SECTIONS: [(&str, &str); 4] = [
    ("profile", "Profile"),
    ("open_loop", "Open loop"),
    ("project", "Project"),
    ("note", "Note"),
];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct MemoryRow {
    id: String,
    section: String,
    key: String,
    content: String,
    source: String,
}

impl MemoryRow {
    fn from_wire(v: &Value) -> Self {
        let text = |key: &str| v[key].as_str().unwrap_or_default().to_string();
        Self {
            id: text("id"),
            section: text("section"),
            key: text("key"),
            content: text("content"),
            source: text("source"),
        }
    }

    pub(super) fn section_label(&self) -> &str {
        let known = SECTIONS.iter().find(|(slug, _)| *slug == self.section);
        known.map_or(&self.section, |(_, label)| label)
    }
}

pub(super) fn memory_from_wire(list: &Value) -> Vec<MemoryRow> {
    list.as_array()
        .into_iter()
        .flatten()
        .map(MemoryRow::from_wire)
        .collect()
}

#[derive(Default)]
pub(super) struct MemoryTab {
    filter: String,
    /// The entry being added or changed.
    form: Option<MemoryForm>,
    /// The entry whose deletion waits for a second click: there is no undo.
    confirm_delete: Option<String>,
}

impl MemoryTab {
    pub(super) fn settle(&mut self, id: u64, result: &Result<Value, String>) -> bool {
        Save::settle(&mut self.form, |form| &mut form.save, id, result)
    }
}

struct MemoryForm {
    /// The entry it changes; none adds one.
    id: Option<String>,
    section: String,
    key: String,
    content: String,
    save: Save,
}

impl Default for MemoryForm {
    fn default() -> Self {
        Self {
            id: None,
            section: SECTIONS[0].0.into(),
            key: String::new(),
            content: String::new(),
            save: Save::default(),
        }
    }
}

impl MemoryForm {
    fn of(entry: &MemoryRow) -> Self {
        Self {
            id: Some(entry.id.clone()),
            section: entry.section.clone(),
            key: entry.key.clone(),
            content: entry.content.clone(),
            save: Save::default(),
        }
    }

    fn params(&self) -> Value {
        let mut params = json!({
            "section": self.section,
            "key": self.key.trim(),
            "content": self.content.trim(),
        });
        if let Some(id) = &self.id {
            params["id"] = json!(id);
        }
        params
    }

    fn show(&mut self, ui: &mut Ui) -> Option<FormAction> {
        let title = if self.id.is_some() {
            "Edit entry"
        } else {
            "New entry"
        };
        let complete = !self.key.trim().is_empty() && !self.content.trim().is_empty();
        let missing = (!complete).then_some("Fill in the name and what to remember");
        form_card(ui, title, &self.save, missing, |ui| {
            let selected = SECTIONS.iter().position(|(slug, _)| *slug == self.section);
            let label = selected.map_or(self.section.as_str(), |i| SECTIONS[i].1);
            let picked = SelectMenu::new("assistant_memory_section", label)
                .framed(ui.available_width())
                .show(ui, || {
                    let options = SECTIONS.iter().enumerate();
                    options
                        .map(|(i, (_, label))| SelectOption::new(*label, selected == Some(i)))
                        .collect()
                });
            if let Some(i) = picked {
                self.section = SECTIONS[i].0.into();
            }
            chrome::settings_text_field(ui, &mut self.key, "Name, e.g. Language");
            chrome::settings_text_area(
                ui,
                &mut self.content,
                "What to remember, in a sentence or two",
                3,
            );
        })
    }
}

/// What a form's buttons ask for.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum FormAction {
    Save,
    Cancel,
}

/// A form of the assistant's tabs: its fields, the server's error and its buttons. `missing` says
/// what keeps it from being saved.
pub(super) fn form_card(
    ui: &mut Ui,
    title: &str,
    save: &Save,
    missing: Option<&str>,
    fields: impl FnOnce(&mut Ui),
) -> Option<FormAction> {
    let mut action = None;
    chrome::card_frame().show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.label(strong_rich(title, FS_SMALL, c_text_strong()));
        let saving = save.asked.is_some();
        ui.add_enabled_ui(!saving, fields);
        if let Some(error) = &save.error {
            let error = RichText::new(error).size(FS_TINY).color(c_danger());
            ui.add(egui::Label::new(error).wrap());
        }
        ui.horizontal(|ui| {
            let button = chrome::primary_button_widget("Save");
            let button = ui
                .add_enabled(!saving && missing.is_none(), button)
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_disabled_hover_text(missing.unwrap_or("Saving\u{2026}"));
            if button.clicked() {
                action = Some(FormAction::Save);
            }
            if chrome::ghost_button(ui, "Cancel", false).clicked() {
                action = Some(FormAction::Cancel);
            }
            if saving {
                crate::theme::small_spinner(ui);
            }
        });
    });
    action
}

/// The buttons in place of a row's own while its deletion waits for a second click, laid out from
/// the right. `Some(true)` deletes.
pub(super) fn confirm_delete(ui: &mut Ui) -> Option<bool> {
    let keep = chrome::mini_button(ui, "Keep").clicked();
    let delete = chrome::mini_button_icon_danger(ui, ICON_TRASH, "Delete", true).clicked();
    (keep || delete).then_some(delete)
}

/// The button that opens a tab's empty form.
pub(super) fn add_button(ui: &mut Ui, label: &str, enabled: bool) -> bool {
    let button = chrome::mini_button_icon_enabled(ui, ICON_PLUS, "Add", enabled);
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    button.on_hover_text(label).clicked()
}

impl OxiApp {
    /// The Memory tab of the right sidebar.
    pub(in crate::app) fn render_assistant_memory(&mut self, ui: &mut Ui) {
        let available = self.assistant_hub_unavailable_message().is_none();
        let info = self.assistant_info();
        let entries = info.map(|info| info.memory.clone()).unwrap_or_default();
        let mut tab = std::mem::take(&mut self.conv.assistant_panel.memory);
        // One form at a time, so opening another never drops what was typed.
        let can_open = available && tab.form.is_none();

        ui.add_space(CONTENT_GAP);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if add_button(ui, "Add a memory entry", can_open) {
                    tab.form = Some(MemoryForm::default());
                }
                chrome::sidebar_text_field(ui, &mut tab.filter, "Filter memory\u{2026}");
            });
        });
        ui.add_space(FIELD_GAP);

        let mut action = None;
        let mut delete = None;
        scroll(ui, "assistant_memory", |ui| {
            if let Some(form) = &mut tab.form {
                action = form.show(ui);
                ui.add_space(LIST_GAP);
            }
            if entries.is_empty() {
                empty_note(
                    ui,
                    "Nothing saved yet. Facts about you, preferences and things still open are \
                     kept here between chats. Tell the assistant to remember something, or add it.",
                );
                return;
            }
            let needle = tab.filter.trim().to_lowercase();
            let mut shown = entries.iter().filter(|entry| {
                let text = format!("{} {} {}", entry.section_label(), entry.key, entry.content);
                text.to_lowercase().contains(&needle)
            });
            let Some(first) = shown.next() else {
                empty_note(ui, "No entries match the filter");
                return;
            };
            for (i, entry) in std::iter::once(first).chain(shown).enumerate() {
                if i > 0 {
                    ui.add_space(4.0);
                    chrome::hairline(ui);
                    ui.add_space(4.0);
                }
                ui.push_id(&entry.id, |ui| {
                    render_entry(ui, entry, &mut tab, available, &mut delete);
                });
            }
        });

        match (action, &mut tab.form) {
            (Some(FormAction::Save), Some(form)) => {
                let params = form.params();
                form.save = self.send_assistant_form("memory.save", params);
            }
            (Some(FormAction::Cancel), _) => tab.form = None,
            _ => {}
        }
        self.conv.assistant_panel.memory = tab;
        if let Some(id) = delete {
            self.memory_action("memory.delete", json!({"id": id}));
        }
    }

    fn memory_action(&mut self, method: &str, params: Value) {
        self.route_assistant_action(method, params, "Could not update assistant memory");
    }
}

fn render_entry(
    ui: &mut Ui,
    entry: &MemoryRow,
    tab: &mut MemoryTab,
    available: bool,
    delete: &mut Option<String>,
) {
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if tab.confirm_delete.as_ref() == Some(&entry.id) {
                if let Some(sure) = confirm_delete(ui) {
                    tab.confirm_delete = None;
                    *delete = sure.then(|| entry.id.clone());
                }
            } else {
                let label = |what: &str| format!("{what} \u{201c}{}\u{201d}", entry.key);
                if row_button(ui, ICON_TRASH, "Delete\u{2026}", label("Delete"), available) {
                    tab.confirm_delete = Some(entry.id.clone());
                }
                let can_edit = available && tab.form.is_none();
                if row_button(ui, ICON_PENCIL, "Edit", label("Edit"), can_edit) {
                    tab.form = Some(MemoryForm::of(entry));
                    tab.confirm_delete = None;
                }
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let key = strong_rich(&entry.key, FS_SMALL, c_text_strong());
                ui.add(egui::Label::new(key).truncate());
            });
        });
    });
    let section = RichText::new(entry.section_label()).size(FS_TINY);
    ui.label(section.color(c_text_faint()))
        .on_hover_text(format!("{} \u{00b7} {}", entry.id, entry.source));
    let content = RichText::new(&entry.content).size(FS_SMALL).color(c_text());
    ui.add(egui::Label::new(content).wrap().selectable(true));
}

/// An icon button of a row, whose `name` says which row it acts on.
pub(super) fn row_button(ui: &mut Ui, icon: &str, hint: &str, name: String, enabled: bool) -> bool {
    let button = chrome::icon_button_plain_enabled(ui, icon, 22.0, false, enabled);
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, &name));
    button.on_hover_text(hint).clicked()
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Tab, click, fill, tab_harness};
    use super::*;
    use crate::settings::RightSidebarTab;
    use egui_kittest::kittest::Queryable as _;

    fn memory() -> Tab {
        let entries = json!([
            {"id": "m1", "section": "profile", "key": "Language", "content": "Romanian"},
            {"id": "m2", "section": "open_loop", "key": "Invoices", "content": "Ask on Friday"},
        ]);
        tab_harness(RightSidebarTab::Memory, json!({"memory": entries}))
    }

    #[test]
    fn the_filter_looks_in_names_contents_and_sections() {
        let mut tab = memory();
        tab.get_by_label("Language");
        for needle in ["friday", "open loop", "INVOICES"] {
            tab.state_mut().conv.assistant_panel.memory.filter = needle.into();
            tab.run_steps(3);
            tab.get_by_label("Invoices");
            assert!(tab.query_by_label("Language").is_none(), "{needle}");
        }
        tab.state_mut().conv.assistant_panel.memory.filter = "nothing".into();
        tab.run_steps(3);
        tab.get_by_label("No entries match the filter");
    }

    #[test]
    fn a_save_that_fails_keeps_what_was_typed_and_says_why() {
        let mut tab = memory();
        assert!(tab.query_by_label("New entry").is_none());
        click(&mut tab, "Add a memory entry");
        fill(&mut tab, "Name, e.g. Language", "Tea");
        fill(
            &mut tab,
            "What to remember, in a sentence or two",
            "No sugar",
        );
        click(&mut tab, "Save");
        tab.get_by_label("Not connected to the assistant's server");

        // Another tab and back.
        tab.state_mut()
            .show_right_sidebar_tab(RightSidebarTab::Home);
        tab.run_steps(3);
        tab.state_mut()
            .show_right_sidebar_tab(RightSidebarTab::Memory);
        tab.run_steps(3);
        let form = tab.state().conv.assistant_panel.memory.form.as_ref();
        let params = json!({"section": "profile", "key": "Tea", "content": "No sugar"});
        assert_eq!(form.unwrap().params(), params);
    }

    #[test]
    fn the_form_closes_once_the_server_took_it() {
        let mut tab = memory();
        click(&mut tab, "Edit \u{201c}Language\u{201d}");
        tab.get_by_label("Edit entry");
        let form = |tab: &mut Tab| tab.state_mut().conv.assistant_panel.memory.form.take();
        let mut sent = form(&mut tab).unwrap();
        assert_eq!(sent.params()["id"], "m1");
        sent.save.asked = Some(2);
        tab.state_mut().conv.assistant_panel.memory.form = Some(sent);

        let app = tab.state_mut();
        app.on_assistant_form_saved(1, Ok(Value::Null));
        assert!(app.conv.assistant_panel.memory.form.is_some(), "not its");
        app.on_assistant_form_saved(2, Err("Too long".into()));
        tab.run_steps(3);
        tab.get_by_label("Too long");

        let mut again = form(&mut tab).unwrap();
        again.save.asked = Some(3);
        tab.state_mut().conv.assistant_panel.memory.form = Some(again);
        tab.state_mut().on_assistant_form_saved(3, Ok(Value::Null));
        assert!(form(&mut tab).is_none());
    }

    #[test]
    fn deleting_asks_again() {
        let mut tab = memory();
        click(&mut tab, "Delete \u{201c}Invoices\u{201d}");
        assert!(tab.state().conv.sidebar.notice.is_none());
        click(&mut tab, "Keep");
        assert!(tab.query_by_label("Keep").is_none());
        click(&mut tab, "Delete \u{201c}Invoices\u{201d}");
        click(&mut tab, "Delete");
        let notice = tab.state().conv.sidebar.notice.clone();
        assert!(notice.unwrap().contains("not connected"), "it was sent");
    }
}
