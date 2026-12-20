//! The centre's tab strip: the active worktree's chat tabs above the chat.
//!
//! Each tab shows its chat's provider icon and title; the open chat's tab is highlighted. The
//! strip scrolls sideways when the tabs overflow, and "⌄" lists every tab. A tab's ✕, a middle
//! click or its menu's Close closes it (archiving the chat). Its menu also renames the chat (one
//! name for both) or copies its session file's path. Files, diffs and terminals join the strip
//! in later tickets.

use eframe::egui::{self, CornerRadius, FontId, Sense, Ui};

use super::OxiApp;
use super::chat_tabs::ChatTab;
use super::layout::TabId;
use crate::theme::*;
use crate::ui::provider_icon::{IconTone, paint_provider_icon};

const STRIP_H: f32 = 30.0;
const TAB_MAX_W: f32 = 200.0;
const TAB_PAD_X: f32 = 10.0;
const ICON: f32 = 14.0;
const GAP: f32 = 6.0;
const DROPDOWN_W: f32 = 26.0;
const CLOSE_SLOT: f32 = 18.0;

/// What the strip asks for this frame.
enum StripAction {
    Show(usize),
    Close(TabId),
    Rename(usize),
    CopyPath(String),
}

impl OxiApp {
    /// Draws the active worktree's chat tabs, before its chat list has loaded nothing.
    pub(super) fn render_chat_tab_strip(&mut self, ui: &mut Ui) {
        let wi = self.conv.active_workspace;
        let Some(tabs) = self.chat_tabs(wi) else {
            return;
        };
        if tabs.is_empty() {
            return;
        }
        let active_si = self.conv.workspaces[wi].active;
        let shown = self.conv.workspaces[wi].sessions[active_si].chat_id;
        let reveal = self.layouts.strip_shown != Some(shown);
        self.layouts.strip_shown = Some(shown);
        let mut action = None;
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), STRIP_H),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let strip_w = (ui.available_width() - DROPDOWN_W).max(0.0);
                egui::ScrollArea::horizontal()
                    .id_salt("chat_tab_strip")
                    .max_width(strip_w)
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            for tab in &tabs {
                                let active = tab.si == active_si;
                                if let Some(a) = self.chat_tab(ui, wi, *tab, active, reveal) {
                                    action = Some(a);
                                }
                            }
                        });
                    });
                ui.add_space((strip_w - ui.min_rect().width()).max(0.0));
                if let Some(si) = self.tab_dropdown(ui, wi, &tabs, active_si) {
                    action = Some(StripAction::Show(si));
                }
            },
        );
        match action {
            Some(StripAction::Show(si)) => {
                self.select_session_in_workspace(wi, si);
                self.reveal_chat_view();
            }
            Some(StripAction::Close(tab)) => self.close_chat_tab(wi, tab),
            Some(StripAction::Rename(si)) => {
                let session = &self.conv.workspaces[wi].sessions[si];
                self.layouts.renaming = Some((session.chat_id, session.title.clone()));
            }
            Some(StripAction::CopyPath(path)) => ui.ctx().copy_text(path),
            None => {}
        }
    }

    /// One chat tab: provider icon, title and ✕, its menu, and its inline rename field.
    fn chat_tab(
        &mut self,
        ui: &mut Ui,
        wi: usize,
        tab: ChatTab,
        active: bool,
        reveal: bool,
    ) -> Option<StripAction> {
        let session = &self.conv.workspaces[wi].sessions[tab.si];
        let chat = session.chat_id;
        let title = sidebar_session_title_display(&session.title);
        let provider = session
            .config
            .as_ref()
            .map_or(self.conv.settings.active_provider, |c| c.provider);
        let font = FontId::proportional(FS_SMALL);
        let text_color = if active { c_text() } else { c_text_muted() };
        let galley = ui.painter().layout(
            title.clone(),
            font,
            text_color,
            TAB_MAX_W - ICON - GAP - TAB_PAD_X * 2.0,
        );
        let width = TAB_PAD_X * 2.0 + ICON + GAP + galley.size().x.min(TAB_MAX_W) + CLOSE_SLOT;
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, STRIP_H - 4.0), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), active, &title)
        });
        if active && reveal {
            response.scroll_to_me(None);
        }
        let hovered = response.hovered() || response.context_menu_opened();
        let fill = if active {
            c_row_active()
        } else if hovered {
            c_row_hover()
        } else {
            egui::Color32::TRANSPARENT
        };
        let radius = CornerRadius::same(RADIUS_ROW);
        ui.painter().rect_filled(rect, radius, fill);
        if active {
            let bar = egui::Rect::from_min_size(
                egui::pos2(rect.left() + 4.0, rect.bottom() - 2.0),
                egui::vec2(rect.width() - 8.0, 2.0),
            );
            ui.painter()
                .rect_filled(bar, CornerRadius::same(1), c_accent());
        }
        let icon = egui::Rect::from_center_size(
            egui::pos2(rect.left() + TAB_PAD_X + ICON / 2.0, rect.center().y),
            egui::vec2(ICON, ICON),
        );
        let tone = if active {
            IconTone::Active
        } else {
            IconTone::Subtle
        };
        paint_provider_icon(ui.ctx(), ui.painter(), icon, provider, tone);

        if let Some((renaming, draft)) = self.layouts.renaming.as_mut()
            && *renaming == chat
        {
            let field = egui::Rect::from_min_max(
                egui::pos2(icon.right() + GAP, rect.top() + 3.0),
                egui::pos2(rect.right() - 4.0, rect.bottom() - 3.0),
            );
            match super::sidebar::session_rename_field(ui, field, draft) {
                Some(true) => {
                    let title = draft.clone();
                    self.layouts.renaming = None;
                    // Renaming the tab renames the chat.
                    let key = self.session_key(wi, tab.si);
                    self.rename_session(key, title);
                }
                Some(false) => self.layouts.renaming = None,
                None => {}
            }
            return None;
        }
        ui.painter().galley(
            egui::pos2(icon.right() + GAP, rect.center().y - galley.size().y / 2.0),
            galley,
            text_color,
        );
        let close_rect = egui::Rect::from_center_size(
            egui::pos2(
                rect.right() - TAB_PAD_X / 2.0 - CLOSE_SLOT / 2.0,
                rect.center().y,
            ),
            egui::vec2(16.0, 16.0),
        );
        let close = ui.interact(close_rect, response.id.with("close"), Sense::click());
        close.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                ui.is_enabled(),
                format!("Close {title}"),
            )
        });
        if close.hovered() {
            ui.painter().rect_filled(
                close_rect,
                CornerRadius::same(4),
                c_bg_elevated_2().lerp_to_gamma(c_text_faint(), 0.25),
            );
        }
        if hovered || active {
            crate::ui::chrome::paint_close_mark(
                ui.painter(),
                close_rect.center(),
                3.0,
                if close.hovered() {
                    c_text_strong()
                } else if active {
                    c_text_muted()
                } else {
                    c_text_faint()
                },
            );
        }
        let mut action = if close.clicked() || response.middle_clicked() {
            Some(StripAction::Close(tab.tab))
        } else {
            response.clicked().then_some(StripAction::Show(tab.si))
        };
        let file = session.session_file.clone();
        response.context_menu(|ui| {
            if ui.button("Close").clicked() {
                action = Some(StripAction::Close(tab.tab));
                ui.close();
            }
            ui.separator();
            if ui.button("Rename…").clicked() {
                action = Some(StripAction::Rename(tab.si));
                ui.close();
            }
            let copy = ui.add_enabled(file.is_some(), egui::Button::new("Copy Path"));
            if copy.clicked()
                && let Some(file) = &file
            {
                action = Some(StripAction::CopyPath(file.clone()));
                ui.close();
            }
            copy.on_disabled_hover_text("This chat is saved once its first message is sent");
        });
        action
    }

    /// "⌄": every tab of the strip, the open one checked. Returns the row picked.
    fn tab_dropdown(
        &self,
        ui: &mut Ui,
        wi: usize,
        tabs: &[ChatTab],
        active_si: usize,
    ) -> Option<usize> {
        let mut picked = None;
        let button = egui::Button::new(
            egui::RichText::new("⌄")
                .size(FS_SMALL)
                .color(c_text_muted()),
        )
        .frame(false)
        .min_size(egui::vec2(DROPDOWN_W, STRIP_H - 4.0));
        egui::containers::menu::MenuButton::from_button(button)
            .ui(ui, |ui| {
                for tab in tabs {
                    let title = &self.conv.workspaces[wi].sessions[tab.si].title;
                    let title = sidebar_session_title_display(title);
                    if ui
                        .add(egui::Button::selectable(tab.si == active_si, title))
                        .clicked()
                    {
                        picked = Some(tab.si);
                        ui.close();
                    }
                }
            })
            .0
            .on_hover_text("All tabs");
        picked
    }
}

/// Takes ⌘⇧] / ⌘⇧[ (macOS) out of this frame's input: `Some(back)` steps the tabs.
pub(crate) fn take_tab_bracket(input: &mut egui::InputState) -> Option<bool> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let position = input
        .events
        .iter()
        .position(|e| bracket_step(e).is_some())?;
    bracket_step(&input.events.remove(position))
}

fn bracket_step(event: &egui::Event) -> Option<bool> {
    let egui::Event::Key {
        key,
        physical_key,
        pressed: true,
        modifiers,
        ..
    } = event
    else {
        return None;
    };
    if !(modifiers.mac_cmd && modifiers.shift && !modifiers.alt && !modifiers.ctrl) {
        return None;
    }
    // Shift+] arrives as `}` on a US layout; the physical key is still `]`.
    match physical_key.unwrap_or(*key) {
        egui::Key::CloseBracket => Some(false),
        egui::Key::OpenBracket => Some(true),
        _ => None,
    }
}

/// Takes ⌘1–9 (Alt+1–9 elsewhere) out of this frame's input: the tab to select, 9 being the
/// last.
pub(crate) fn take_tab_digit(input: &mut egui::InputState) -> Option<usize> {
    let mac = cfg!(target_os = "macos");
    let position = input
        .events
        .iter()
        .position(|e| tab_digit(e, mac).is_some())?;
    tab_digit(&input.events.remove(position), mac)
}

fn tab_digit(event: &egui::Event, mac: bool) -> Option<usize> {
    let egui::Event::Key {
        key,
        physical_key,
        pressed: true,
        modifiers,
        ..
    } = event
    else {
        return None;
    };
    let held = if mac {
        modifiers.mac_cmd && !modifiers.ctrl && !modifiers.alt && !modifiers.shift
    } else {
        modifiers.alt && !modifiers.ctrl && !modifiers.shift
    };
    if !held {
        return None;
    }
    super::file_explorer::digit(physical_key.unwrap_or(*key))
}

#[cfg(test)]
mod tests {
    use super::{bracket_step, tab_digit};
    use eframe::egui::{Event, Key, Modifiers};

    fn press(key: Key, physical: Option<Key>, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: physical,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn tab_keys_leave_the_project_server_and_fold_digits_alone() {
        let cmd = Modifiers::MAC_CMD.plus(Modifiers::COMMAND);
        let mac = |key, modifiers| tab_digit(&press(key, None, modifiers), true);
        assert_eq!(mac(Key::Num3, cmd), Some(3));
        assert_eq!(mac(Key::Num3, Modifiers::CTRL), None, "⌃3 is project 3");
        assert_eq!(
            mac(Key::Num3, cmd.plus(Modifiers::CTRL)),
            None,
            "⌃⌘3 is server 3"
        );
        let other = |key, modifiers| tab_digit(&press(key, None, modifiers), false);
        assert_eq!(other(Key::Num9, Modifiers::ALT), Some(9));
        assert_eq!(other(Key::Num1, Modifiers::CTRL), None, "project 1");
        assert_eq!(
            other(Key::Num1, Modifiers::CTRL.plus(Modifiers::ALT)),
            None,
            "AltGr+1 types a character"
        );
        assert_eq!(
            other(Key::Num1, Modifiers::CTRL.plus(Modifiers::SHIFT)),
            None,
            "server 1"
        );

        let shifted = cmd.plus(Modifiers::SHIFT);
        // Shift+] arrives as `}` on a US layout; the physical key is still `]`.
        assert_eq!(
            bracket_step(&press(
                Key::CloseCurlyBracket,
                Some(Key::CloseBracket),
                shifted
            )),
            Some(false)
        );
        assert_eq!(
            bracket_step(&press(Key::OpenBracket, None, shifted)),
            Some(true)
        );
        assert_eq!(
            bracket_step(&press(Key::CloseBracket, None, cmd)),
            None,
            "⌘] is Indent"
        );
    }
}
