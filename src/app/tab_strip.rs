//! The centre's tab strip: the active worktree's chat and terminal tabs above the chat.
//!
//! Each chat tab shows its chat's provider icon, status glyph and title, each terminal tab what
//! runs in it; the tab in front is highlighted. The strip scrolls sideways when the tabs
//! overflow, "+" opens a new chat or terminal, and "⌄" lists every tab. A tab's ✕, a middle
//! click or its menu's Close closes it; a closed chat is stopped and archived. A chat tab's menu
//! also renames the chat (one name for both) or copies its session file's path. Files and diffs
//! join the strip in later tickets.

use eframe::egui::{self, CornerRadius, FontId, Sense, Ui};

use super::OxiApp;
use super::agent_status::{GLYPH, paint_status_glyph};
use super::chat_tabs::ChatTab;
use super::layout::{ChatStatus, TabId, TabKey};
use crate::theme::*;
use crate::ui::provider_icon::{IconTone, paint_provider_icon};

const STRIP_H: f32 = 30.0;
const TAB_MAX_W: f32 = 200.0;
const TAB_PAD_X: f32 = 10.0;
const ICON: f32 = 14.0;
const GAP: f32 = 6.0;
const DROPDOWN_W: f32 = 26.0;
const CLOSE_W: f32 = 16.0;

/// A tab of the strip.
#[derive(Clone, Copy)]
enum StripTab {
    Chat(ChatTab),
    /// A terminal tab, and its place among the strip's terminals (for "Shell n").
    Terminal(TabId, usize),
}

impl StripTab {
    fn id(&self) -> TabId {
        match self {
            Self::Chat(chat) => chat.tab,
            Self::Terminal(tab, _) => *tab,
        }
    }
}

/// What the strip asks for this frame.
enum StripAction {
    Show(usize),
    ShowTerminal(TabId),
    Close(TabId),
    Rename(usize),
    CopyPath(String),
    NewChat,
    NewTerminal,
}

impl OxiApp {
    /// Worktree `wi`'s chat and terminal tabs, left group first, each group in strip order.
    /// `None` until its chat list has loaded.
    fn strip_tabs(&self, wi: usize) -> Option<Vec<StripTab>> {
        let chats = self.chat_tabs(wi)?;
        let root = self.layout_root(wi);
        let layout = self.layouts.store.layout(&root)?;
        let mut tabs = Vec::new();
        let mut terminals = 0;
        for group in layout.groups() {
            for &tab in layout.group(group).map_or(&[][..], |g| g.tabs()) {
                if let Some(chat) = chats.iter().find(|chat| chat.tab == tab) {
                    tabs.push(StripTab::Chat(*chat));
                } else if layout
                    .tab(tab)
                    .is_some_and(|t| t.key() == &TabKey::Terminal)
                {
                    tabs.push(StripTab::Terminal(tab, terminals));
                    terminals += 1;
                }
            }
        }
        Some(tabs)
    }

    /// Draws the active worktree's tabs, before its chat list has loaded nothing.
    pub(super) fn render_chat_tab_strip(&mut self, ui: &mut Ui) {
        let wi = self.conv.active_workspace;
        let Some(tabs) = self.strip_tabs(wi) else {
            return;
        };
        if tabs.is_empty() {
            return;
        }
        let root = self.layout_root(wi);
        let active = self
            .layouts
            .store
            .layout(&root)
            .and_then(|layout| layout.active_tab());
        let shown = active.map(|tab| (root, tab));
        let reveal = self.layouts.strip_shown != shown;
        self.layouts.strip_shown = shown;
        let mut action = None;
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), STRIP_H),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let strip_w = (ui.available_width() - 2.0 * DROPDOWN_W).max(0.0);
                egui::ScrollArea::horizontal()
                    .id_salt("chat_tab_strip")
                    .max_width(strip_w)
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            for tab in &tabs {
                                let front = active == Some(tab.id());
                                let clicked = match *tab {
                                    StripTab::Chat(chat) => {
                                        self.chat_tab(ui, wi, chat, front, reveal)
                                    }
                                    StripTab::Terminal(id, n) => {
                                        self.terminal_tab(ui, wi, id, n, front, reveal)
                                    }
                                };
                                if let Some(a) = clicked {
                                    action = Some(a);
                                }
                            }
                        });
                    });
                ui.add_space((strip_w - ui.min_rect().width()).max(0.0));
                if let Some(a) = new_tab_menu(ui) {
                    action = Some(a);
                }
                if let Some(a) = self.tab_dropdown(ui, wi, &tabs, active) {
                    action = Some(a);
                }
            },
        );
        match action {
            Some(StripAction::Show(si)) => {
                self.select_session_in_workspace(wi, si);
                self.reveal_chat_view();
            }
            Some(StripAction::ShowTerminal(tab)) => self.show_terminal_tab(tab),
            Some(StripAction::Close(tab)) => {
                self.close_tabs(wi, super::layout::Command::close(tab));
            }
            Some(StripAction::Rename(si)) => {
                let session = &self.conv.workspaces[wi].sessions[si];
                self.layouts.renaming = Some((session.chat_id, session.title.clone()));
            }
            Some(StripAction::CopyPath(path)) => ui.ctx().copy_text(path),
            Some(StripAction::NewChat) => {
                self.new_chat();
                self.reveal_chat_view();
            }
            Some(StripAction::NewTerminal) => self.open_terminal_tab(),
            None => {}
        }
    }

    /// One terminal tab: a terminal glyph, what runs in it, and ✕. A middle click closes it too.
    fn terminal_tab(
        &self,
        ui: &mut Ui,
        wi: usize,
        tab: TabId,
        n: usize,
        active: bool,
        reveal: bool,
    ) -> Option<StripAction> {
        let title = self.terminal_tab_title(wi, tab, n);
        let font = FontId::proportional(FS_SMALL);
        let text_color = if active { c_text() } else { c_text_muted() };
        let galley = ui.painter().layout(
            title.clone(),
            font,
            text_color,
            TAB_MAX_W - ICON - GAP - CLOSE_W - TAB_PAD_X * 2.0,
        );
        let width = TAB_PAD_X * 2.0 + ICON + GAP + galley.size().x.min(TAB_MAX_W) + CLOSE_W;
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
        ui.painter()
            .rect_filled(rect, CornerRadius::same(RADIUS_ROW), fill);
        if active {
            let bar = egui::Rect::from_min_size(
                egui::pos2(rect.left() + 4.0, rect.bottom() - 2.0),
                egui::vec2(rect.width() - 8.0, 2.0),
            );
            ui.painter()
                .rect_filled(bar, CornerRadius::same(1), c_accent());
        }
        let icon = egui::pos2(rect.left() + TAB_PAD_X + ICON / 2.0, rect.center().y);
        crate::ui::chrome::paint_icon_glyph(
            ui.painter(),
            icon,
            ICON_TERMINAL,
            FS_SMALL,
            text_color,
        );
        ui.painter().galley(
            egui::pos2(
                icon.x + ICON / 2.0 + GAP,
                rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            text_color,
        );
        let close_rect = egui::Rect::from_center_size(
            egui::pos2(
                rect.right() - TAB_PAD_X / 2.0 - CLOSE_W / 2.0,
                rect.center().y,
            ),
            egui::vec2(CLOSE_W, CLOSE_W),
        );
        let close = ui.interact(close_rect, response.id.with("close"), Sense::click());
        close.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), "Close")
        });
        if active || hovered || close.hovered() {
            let color = if close.hovered() {
                c_text()
            } else {
                c_text_muted()
            };
            crate::ui::chrome::paint_icon_glyph(
                ui.painter(),
                close_rect.center(),
                ICON_CLOSE,
                FS_SMALL,
                color,
            );
        }
        let mut action = if close.clicked() || response.middle_clicked() {
            Some(StripAction::Close(tab))
        } else {
            response.clicked().then_some(StripAction::ShowTerminal(tab))
        };
        response.context_menu(|ui| {
            if ui.button("Close").clicked() {
                action = Some(StripAction::Close(tab));
                ui.close();
            }
        });
        action
    }

    /// One chat tab: provider icon, status glyph, title and ✕, its menu, and its inline rename
    /// field. A middle click closes it too.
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
        let status = self.chat_status(wi, tab.si);
        let glyph_w = if status == ChatStatus::Idle {
            0.0
        } else {
            GLYPH + GAP
        };
        let font = FontId::proportional(FS_SMALL);
        let text_color = if active { c_text() } else { c_text_muted() };
        let galley = ui.painter().layout(
            title.clone(),
            font,
            text_color,
            TAB_MAX_W - ICON - GAP - glyph_w - CLOSE_W - TAB_PAD_X * 2.0,
        );
        let width =
            TAB_PAD_X * 2.0 + ICON + GAP + glyph_w + galley.size().x.min(TAB_MAX_W) + CLOSE_W;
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
        if glyph_w > 0.0 {
            let glyph = egui::Rect::from_center_size(
                egui::pos2(icon.right() + GAP + GLYPH / 2.0, rect.center().y),
                egui::vec2(GLYPH, GLYPH),
            );
            let response = ui.interact(glyph, ui.id().with(("tab_status", chat)), Sense::hover());
            paint_status_glyph(ui, response, status);
        }
        let text_left = icon.right() + GAP + glyph_w;

        if let Some((renaming, draft)) = self.layouts.renaming.as_mut()
            && *renaming == chat
        {
            let field = egui::Rect::from_min_max(
                egui::pos2(text_left, rect.top() + 3.0),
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
            egui::pos2(text_left, rect.center().y - galley.size().y / 2.0),
            galley,
            text_color,
        );
        let close_rect = egui::Rect::from_center_size(
            egui::pos2(
                rect.right() - TAB_PAD_X / 2.0 - CLOSE_W / 2.0,
                rect.center().y,
            ),
            egui::vec2(CLOSE_W, CLOSE_W),
        );
        let close = ui.interact(close_rect, response.id.with("close"), Sense::click());
        close.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                ui.is_enabled(),
                format!("Close {title}"),
            )
        });
        if active || hovered || close.hovered() {
            let color = if close.hovered() {
                c_text()
            } else {
                c_text_muted()
            };
            crate::ui::chrome::paint_icon_glyph(
                ui.painter(),
                close_rect.center(),
                ICON_CLOSE,
                FS_SMALL,
                color,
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

    /// "⌄": every tab of the strip, the one in front checked. Returns the tab picked.
    fn tab_dropdown(
        &self,
        ui: &mut Ui,
        wi: usize,
        tabs: &[StripTab],
        active: Option<TabId>,
    ) -> Option<StripAction> {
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
                    let (title, pick) = match *tab {
                        StripTab::Chat(chat) => {
                            let title = &self.conv.workspaces[wi].sessions[chat.si].title;
                            (
                                sidebar_session_title_display(title),
                                StripAction::Show(chat.si),
                            )
                        }
                        StripTab::Terminal(id, n) => (
                            self.terminal_tab_title(wi, id, n),
                            StripAction::ShowTerminal(id),
                        ),
                    };
                    if ui
                        .add(egui::Button::selectable(active == Some(tab.id()), title))
                        .clicked()
                    {
                        picked = Some(pick);
                        ui.close();
                    }
                }
            })
            .0
            .on_hover_text("All tabs");
        picked
    }
}

/// "+": a new chat or terminal tab.
fn new_tab_menu(ui: &mut Ui) -> Option<StripAction> {
    let mut picked = None;
    let button = egui::Button::new(
        egui::RichText::new("+")
            .size(FS_SMALL)
            .color(c_text_muted()),
    )
    .frame(false)
    .min_size(egui::vec2(DROPDOWN_W, STRIP_H - 4.0));
    let shortcut = |key| super::commands::shortcut_label(eframe::egui::Modifiers::COMMAND, key);
    egui::containers::menu::MenuButton::from_button(button)
        .ui(ui, |ui| {
            let chat = egui::Button::new("Chat").shortcut_text(shortcut(egui::Key::N));
            if ui.add(chat).clicked() {
                picked = Some(StripAction::NewChat);
                ui.close();
            }
            let terminal = egui::Button::new("Terminal").shortcut_text(shortcut(egui::Key::T));
            if ui.add(terminal).clicked() {
                picked = Some(StripAction::NewTerminal);
                ui.close();
            }
        })
        .0
        .on_hover_text("New tab");
    picked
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
