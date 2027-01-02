//! The landing view: the centre of a worktree with no tabs, a starting point instead of
//! a blank screen. And the start screen, the centre with no project open.

use eframe::egui::{self, Ui};

use super::OxiApp;
use super::commands::shortcut_label;
use crate::theme::{
    FS_H2, FS_SMALL, ICON_FILE, ICON_GLOBE, ICON_PLUS, ICON_TERMINAL, c_text_faint, c_text_muted,
    format_relative_time, sidebar_session_title_display, workspace_short_label,
};
use crate::ui::chrome::{ghost_button, primary_button};

/// How many recently archived chats the landing view lists.
const RECENT_ARCHIVED: usize = 8;
const COLUMN_W: f32 = 380.0;

enum Pick {
    NewChat,
    NewTerminal,
    NewBrowserTab,
    OpenFile,
    Chat(usize),
}

impl OxiApp {
    /// New Chat (⌘N), New Terminal (⌘T), New Browser Tab (⌥⇧⌘B) and Open File (⌘P), then the worktree's recently
    /// archived chats; a click on one brings it back as a tab.
    pub(crate) fn render_landing_view(&mut self, ui: &mut Ui) {
        let wi = self.conv.active_workspace;
        let Some(ws) = self.conv.workspaces.get(wi) else {
            return;
        };
        let name = if ws.worktree.is_some() {
            self.worktree_name(wi)
        } else {
            workspace_short_label(&ws.root_path)
        };
        let recent: Vec<(usize, String, String)> = self
            .recently_archived_chats(wi)
            .into_iter()
            .map(|si| {
                let session = &ws.sessions[si];
                (
                    si,
                    sidebar_session_title_display(&session.title),
                    format_relative_time(session.modified),
                )
            })
            .collect();
        let cmd = egui::Modifiers::COMMAND;
        let mut pick = None;

        let width = ui.available_width().min(COLUMN_W);
        let top = (ui.available_height() * 0.22).clamp(24.0, 160.0);
        ui.vertical_centered(|ui| {
            ui.add_space(top);
            ui.label(egui::RichText::new(name).size(FS_H2).color(c_text_muted()));
            ui.add_space(18.0);
            ui.allocate_ui(egui::vec2(width, ui.available_height()), |ui| {
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let row = |ui: &mut Ui, icon, label, modifiers, key| {
                        crate::ui::chrome::menu_item_row(
                            ui,
                            Some(icon),
                            label,
                            Some(&shortcut_label(modifiers, key)),
                            false,
                            false,
                        )
                    };
                    if row(ui, ICON_PLUS, "New Chat", cmd, egui::Key::N).clicked() {
                        pick = Some(Pick::NewChat);
                    }
                    if row(ui, ICON_TERMINAL, "New Terminal", cmd, egui::Key::T).clicked() {
                        pick = Some(Pick::NewTerminal);
                    }
                    let browser = cmd.plus(egui::Modifiers::ALT).plus(egui::Modifiers::SHIFT);
                    if row(ui, ICON_GLOBE, "New Browser Tab", browser, egui::Key::B).clicked() {
                        pick = Some(Pick::NewBrowserTab);
                    }
                    if row(ui, ICON_FILE, "Open File", cmd, egui::Key::P).clicked() {
                        pick = Some(Pick::OpenFile);
                    }
                    if recent.is_empty() {
                        return;
                    }
                    ui.add_space(20.0);
                    ui.label(
                        egui::RichText::new("Recently archived")
                            .size(FS_SMALL)
                            .color(c_text_faint()),
                    );
                    ui.add_space(4.0);
                    for (si, title, age) in &recent {
                        let row = crate::ui::chrome::menu_item_row(
                            ui,
                            None,
                            title,
                            Some(age),
                            false,
                            false,
                        );
                        if row.on_hover_text("Reopen as a tab").clicked() {
                            pick = Some(Pick::Chat(*si));
                        }
                    }
                });
            });
        });

        match pick {
            Some(Pick::NewChat) => self.new_chat(),
            Some(Pick::NewTerminal) => self.open_terminal_tab(),
            Some(Pick::NewBrowserTab) => self.new_browser_tab(),
            Some(Pick::OpenFile) => self.open_file_picker(),
            Some(Pick::Chat(si)) => self.select_session_in_workspace(wi, si),
            None => {}
        }
    }

    /// The centre with no project open: open a folder, or chat about nothing in particular.
    pub(crate) fn render_start_screen(&mut self, ui: &mut Ui) {
        let mut open_folder = false;
        let mut general_chat = false;
        // There is no composer to show it.
        let notice = self.composer_notice(self.active_session_key());
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.3).clamp(24.0, 220.0));
            ui.label(
                egui::RichText::new("No project open")
                    .size(FS_H2)
                    .color(c_text_muted()),
            );
            ui.add_space(18.0);
            open_folder = primary_button(ui, "Open folder…").clicked();
            ui.add_space(6.0);
            general_chat = ghost_button(ui, "Start a general chat", false)
                .on_hover_text("A chat that isn't about any project, run in ~/oxi-general")
                .clicked();
            if let Some(notice) = notice {
                ui.add_space(14.0);
                ui.label(
                    egui::RichText::new(notice)
                        .size(FS_SMALL)
                        .color(c_text_muted()),
                );
            }
        });
        if open_folder {
            self.open_workspace_folder();
        } else if general_chat {
            self.new_general_chat();
        }
    }

    /// Worktree `wi`'s archived chats, last archived first (then last changed), leaving out
    /// the ones a lead owns: they open from their lead.
    pub(crate) fn recently_archived_chats(&self, wi: usize) -> Vec<usize> {
        let ws = &self.conv.workspaces[wi];
        let mut chats: Vec<(usize, Option<u64>)> = ws
            .sessions
            .iter()
            .enumerate()
            .filter_map(|(si, session)| {
                let file = session.session_file.as_ref()?;
                if !ws.archived.contains(file) || self.chat_owner(wi, si).is_some() {
                    return None;
                }
                let at = self
                    .layouts
                    .meta
                    .archived_at
                    .get(std::path::Path::new(file))
                    .copied();
                Some((si, at))
            })
            .collect();
        chats.sort_by(|(a, a_at), (b, b_at)| {
            b_at.cmp(a_at)
                .then_with(|| ws.sessions[*b].modified.cmp(&ws.sessions[*a].modified))
        });
        chats
            .into_iter()
            .map(|(si, _)| si)
            .take(RECENT_ARCHIVED)
            .collect()
    }
}
