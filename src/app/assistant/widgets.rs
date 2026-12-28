//! The pieces the assistant's tabs share: their scrolling list, the buttons of its rows, and the
//! forms with the state of their save.

use eframe::egui::{ScrollArea, scroll_area::ScrollBarVisibility};

use super::*;
use crate::app::right_sidebar::PADDING;
use crate::ui::scrollbar::ScrollAreaExt as _;

/// Where a form's save stands. The form keeps its text until the server took it.
#[derive(Default)]
pub(super) struct SaveState {
    /// The save that is on its way.
    pub asked: Option<u64>,
    /// Why the last one did not work.
    pub error: Option<String>,
}

impl SaveState {
    /// Takes the answer to save `id`, for the form in `slot`, which closes once the server has
    /// what it holds. False when the answer is not for it.
    pub fn settle<F>(
        slot: &mut Option<F>,
        save: impl Fn(&mut F) -> &mut SaveState,
        id: u64,
        result: &Result<Value, String>,
    ) -> bool {
        let Some(form) = slot.as_mut().map(save).filter(|s| s.asked == Some(id)) else {
            return false;
        };
        match result {
            Ok(_) => *slot = None,
            Err(error) => {
                form.asked = None;
                form.error = Some(error.clone());
            }
        }
        true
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

/// What a form's buttons ask for.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum FormAction {
    Save,
    Cancel,
}

/// A form of the assistant's tabs: its fields, the server's error and its buttons. `blocked` says
/// what keeps it from being saved.
pub(super) fn form_card(
    ui: &mut Ui,
    title: &str,
    save: &SaveState,
    blocked: Option<&str>,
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
                .add_enabled(!saving && blocked.is_none(), button)
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_disabled_hover_text(blocked.unwrap_or("Saving\u{2026}"));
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
pub(super) fn confirm_delete(ui: &mut Ui, enabled: bool) -> Option<bool> {
    let keep = chrome::mini_button(ui, "Keep").clicked();
    let delete = chrome::mini_button_icon_danger(ui, ICON_TRASH, "Delete", enabled).clicked();
    (keep || delete).then_some(delete)
}

/// The button that opens a tab's empty form.
pub(super) fn add_button(ui: &mut Ui, label: &str, enabled: bool) -> bool {
    let button = chrome::mini_button_icon_enabled(ui, ICON_PLUS, "Add", enabled);
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    button.on_hover_text(label).clicked()
}

/// An icon button of a row, whose `name` says which row it acts on.
pub(super) fn row_button(ui: &mut Ui, icon: &str, hint: &str, name: String, enabled: bool) -> bool {
    let button = chrome::icon_button_plain_enabled(ui, icon, 22.0, false, enabled);
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, &name));
    button.on_hover_text(hint).clicked()
}
