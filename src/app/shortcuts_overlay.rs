//! The keyboard shortcuts sheet (⌘? / Ctrl+Shift+/, or Help → Keyboard Shortcuts).
//!
//! Everything in the menus comes straight from the command table ([`super::commands::menus`]),
//! so a new command or a changed key shows up here by itself; only the keys that depend on
//! where focus is (composer, editor gestures) are listed by hand below.

use eframe::egui::{self, Key, Modifiers, RichText, TextEdit, Ui};

use crate::theme::*;

use super::OxiApp;
use super::commands::{Entry, menus, shortcut_label};

/// Keys that aren't menu commands: (section, keys, what they do). `⌘` reads `Ctrl+` off macOS.
fn contextual() -> Vec<(&'static str, String, &'static str)> {
    let mac = cfg!(target_os = "macos");
    let (cmd, shift, alt) = if mac {
        ("⌘", "⇧", "⌥")
    } else {
        ("Ctrl+", "Shift+", "Alt+")
    };
    vec![
        ("Composer", "Enter".into(), "Send the message"),
        ("Composer", format!("{shift}Enter"), "New line"),
        ("Composer", "↑ / ↓".into(), "Previous / next sent message"),
        (
            "Composer",
            format!("{shift}Tab"),
            "Turn plan mode on or off",
        ),
        ("Composer", "@".into(), "Mention a file or folder"),
        (
            "Composer",
            "/".into(),
            "Commands (/plan, /evidence, /compact, /learn…)",
        ),
        (
            "Composer",
            format!("{cmd}Enter"),
            "While the agent answers: queue instead of steering (or the reverse)",
        ),
        (
            "Composer",
            format!("{cmd}{shift}Enter"),
            "Steer the first queued message into the reply",
        ),
        (
            "Composer",
            format!("{alt}↑"),
            "Edit the last queued message",
        ),
        (
            "Composer",
            format!("{cmd}{alt}Enter"),
            "Send, then start another chat",
        ),
        (
            "Composer",
            format!("{cmd}{shift}S"),
            "Stash the draft / bring the last one back",
        ),
        (
            "Composer",
            "Hold Space".into(),
            "Dictate (when voice is on)",
        ),
        (
            "Approvals",
            "Enter / Esc".into(),
            "Allow / deny (risky commands take a click)",
        ),
        (
            "Editor",
            if mac { "⌥ drag" } else { "Alt drag" }.into(),
            "Column selection",
        ),
        (
            "Editor",
            format!("{cmd}= / {cmd}- / {cmd}0"),
            "Editor font size (window zoom elsewhere)",
        ),
        (
            "Servers",
            if mac {
                "⌃⌘1…9"
            } else {
                "Ctrl+Shift+1…9"
            }
            .into(),
            "Switch server (or Settings scope while Settings is open)",
        ),
    ]
}

/// (section, keys, label) for every row of the sheet.
fn rows() -> Vec<(String, String, String)> {
    let mut rows: Vec<(String, String, String)> = contextual()
        .into_iter()
        .map(|(section, keys, label)| (section.to_string(), keys, label.to_string()))
        .collect();
    for menu in menus() {
        for entry in &menu.entries {
            let Entry::Command(command) = entry else {
                continue;
            };
            let Some((modifiers, key)) = command.shortcut else {
                continue;
            };
            let keys = shortcut_label(modifiers, key);
            let label = command.label.trim_end_matches('…').to_string();
            if rows.iter().any(|(_, k, l)| *k == keys && *l == label) {
                continue;
            }
            rows.push((menu.title.to_string(), keys, label));
        }
    }
    rows
}

impl OxiApp {
    pub(crate) fn toggle_shortcuts_sheet(&mut self) {
        self.conv.shortcuts_open = !self.conv.shortcuts_open;
    }

    /// ⌘? (Ctrl+Shift+/) toggles the sheet from anywhere.
    pub(crate) fn handle_shortcuts_sheet_key(&mut self, ctx: &egui::Context) {
        let pressed = ctx.input_mut(|i| {
            let cmd_shift = Modifiers::COMMAND.plus(Modifiers::SHIFT);
            i.consume_key(cmd_shift, Key::Slash) || i.consume_key(cmd_shift, Key::Questionmark)
        });
        if pressed {
            self.toggle_shortcuts_sheet();
        }
    }

    pub(crate) fn render_shortcuts_sheet(&mut self, ctx: &egui::Context) {
        if !self.conv.shortcuts_open {
            return;
        }
        let query_id = egui::Id::new("shortcuts_sheet_query");
        let mut query: String = ctx.data(|d| d.get_temp(query_id)).unwrap_or_default();
        let mut close = crate::ui::chrome::modal_backdrop(ctx, "shortcuts_sheet_backdrop");
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            close = true;
        }
        let screen = ctx.content_rect();
        egui::Area::new(egui::Id::new("shortcuts_sheet"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                crate::ui::chrome::modal_frame(ui).show(ui, |ui| {
                    let width = 760.0_f32.min(screen.width() - 64.0);
                    ui.set_width(width);
                    ui.horizontal(|ui| {
                        ui.label(crate::ui::chrome::icon_glyph_rich(
                            ICON_KEYBOARD,
                            FS_BODY,
                            c_text_muted(),
                        ));
                        crate::ui::chrome::modal_title(ui, "Keyboard shortcuts");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if crate::ui::chrome::icon_button_plain(ui, ICON_CLOSE, 18.0, false)
                                .on_hover_text("Close (Esc)")
                                .clicked()
                            {
                                close = true;
                            }
                        });
                    });
                    ui.add_space(8.0);
                    let search = ui.add(
                        TextEdit::singleline(&mut query)
                            .hint_text("Search shortcuts…")
                            .desired_width(f32::INFINITY),
                    );
                    if !search.has_focus() {
                        search.request_focus();
                    }
                    ui.add_space(8.0);
                    render_rows(ui, &query, (screen.height() - 220.0).clamp(200.0, 560.0));
                });
            });
        ctx.data_mut(|d| d.insert_temp(query_id, query));
        if close {
            self.conv.shortcuts_open = false;
            ctx.data_mut(|d| d.remove::<String>(query_id));
        }
    }
}

fn render_rows(ui: &mut Ui, query: &str, max_h: f32) {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let rows: Vec<_> = rows()
        .into_iter()
        .filter(|(section, keys, label)| {
            let hay = format!("{section} {keys} {label}").to_lowercase();
            words.iter().all(|w| hay.contains(w))
        })
        .collect();
    egui::ScrollArea::vertical()
        .max_height(max_h)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            if rows.is_empty() {
                ui.label(
                    RichText::new("No shortcut matches")
                        .size(FS_SMALL)
                        .color(c_text_faint()),
                );
                return;
            }
            // Two columns of sections, filled in order.
            let mut sections: Vec<(String, Vec<(String, String)>)> = Vec::new();
            for (section, keys, label) in rows {
                match sections.iter_mut().find(|(s, _)| *s == section) {
                    Some((_, list)) => list.push((keys, label)),
                    None => sections.push((section, vec![(keys, label)])),
                }
            }
            let total: usize = sections.iter().map(|(_, l)| l.len() + 2).sum();
            let mut left_count = 0;
            let split = sections
                .iter()
                .position(|(_, l)| {
                    left_count += l.len() + 2;
                    left_count * 2 >= total
                })
                .map_or(sections.len(), |i| i + 1);
            let (left, right) = sections.split_at(split);
            ui.columns(2, |columns| {
                for (column, half) in columns.iter_mut().zip([left, right]) {
                    for (section, list) in half {
                        column.label(strong_rich(section, FS_SMALL, c_text_strong()));
                        column.add_space(2.0);
                        for (keys, label) in list {
                            column.horizontal(|ui| {
                                egui::Frame::new()
                                    .fill(c_bg_main())
                                    .stroke(egui::Stroke::new(
                                        1.0,
                                        crate::ui::chrome::card_divider_color(),
                                    ))
                                    .corner_radius(egui::CornerRadius::same(5))
                                    .inner_margin(egui::Margin::symmetric(6, 2))
                                    .show(ui, |ui| {
                                        ui.label(crate::ui::chrome::shortcut_job(
                                            keys,
                                            FS_TINY,
                                            c_text(),
                                        ));
                                    });
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(label).size(FS_TINY).color(c_text_muted()),
                                    )
                                    .wrap(),
                                );
                            });
                        }
                        column.add_space(10.0);
                    }
                }
            });
        });
}

#[cfg(test)]
mod tests {
    #[test]
    fn sheet_lists_menu_commands_and_composer_keys() {
        let rows = super::rows();
        assert!(rows.iter().any(|(_, _, l)| l == "Send the message"));
        assert!(rows.iter().any(|(s, _, _)| s == "Chat"));
        // No row twice.
        for (i, row) in rows.iter().enumerate() {
            assert!(!rows[i + 1..].contains(row), "{row:?} listed twice");
        }
    }
}
