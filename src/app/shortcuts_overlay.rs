//! The keyboard shortcuts sheet (⌘? / Ctrl+Shift+/, or Help → Keyboard Shortcuts).
//!
//! Everything in the menus comes straight from the command table ([`super::commands::menus`]),
//! so a new command or a changed key shows up here by itself; only the keys that depend on
//! where focus is (composer, editor gestures) are listed by hand below.

use crate::ui::scrollbar::ScrollAreaExt as _;
use eframe::egui::{self, Key, Modifiers, RichText, TextEdit, Ui};

use crate::theme::*;

use super::OxiApp;
use super::commands::{Entry, menus, shortcut_label};

/// Keys that aren't menu commands: (section, keys, what they do). `⌘` reads `Ctrl+` off macOS.
fn contextual(steer_follow_ups: bool) -> Vec<(&'static str, String, &'static str)> {
    let mac = cfg!(target_os = "macos");
    let (cmd, shift, alt) = if mac {
        ("⌘", "⇧", "⌥")
    } else {
        ("Ctrl+", "Shift+", "Alt+")
    };
    let mut rows = vec![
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
            if steer_follow_ups {
                "Queue a follow-up for the next response"
            } else {
                "Send a text follow-up now if supported"
            },
        ),
        (
            "Composer",
            format!("{shift}{cmd}Enter"),
            "Steer the first queued message into the reply",
        ),
        (
            "Composer",
            format!("{alt}↑"),
            "Edit the last queued message",
        ),
        (
            "Composer",
            format!("{alt}{cmd}Enter"),
            "Send, then start another chat",
        ),
        (
            "Composer",
            format!("{shift}{cmd}S"),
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
            "Navigation",
            if mac { "⌘1…9" } else { "Alt+1…9" }.into(),
            "Switch to tab 1…9 (9 is the last)",
        ),
        (
            "Navigation",
            if mac {
                "⇧⌘] / ⇧⌘["
            } else {
                "Ctrl+Tab / Ctrl+Shift+Tab"
            }
            .into(),
            "Next / previous tab",
        ),
        (
            "Editor",
            format!("{cmd}K {cmd}U / {cmd}L"),
            "Convert selection to upper / lower case",
        ),
        (
            "Editor",
            format!("{cmd}K {cmd}0 / 1 / 2"),
            "Unfold all / fold to level 1 or 2",
        ),
        (
            "Navigation",
            if mac { "⌃1…9" } else { "Ctrl+1…9" }.into(),
            "Switch to sidebar project 1…9",
        ),
        ("Settings", format!("{cmd}F"), "Search settings"),
        (
            "Settings",
            "Esc".into(),
            "Clear search, return to providers, or close Settings",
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
    ];
    // The menu lists ⌘T and ⌘W on macOS. Elsewhere Ctrl+T and Ctrl+W mean more than one thing.
    if !mac {
        rows.extend([
            (
                "Terminal",
                "Ctrl+T".into(),
                "New terminal tab (Transpose in the editor, the shell's own in a terminal)",
            ),
            (
                "Terminal",
                "Ctrl+Shift+W".into(),
                "Close the terminal tab (Ctrl+W goes to the shell)",
            ),
        ]);
    }
    rows
}

/// (section, keys, label) for every row of the sheet.
fn rows(steer_follow_ups: bool) -> Vec<(String, String, String)> {
    let mut rows: Vec<(String, String, String)> = contextual(steer_follow_ups)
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
        self.conv.shortcuts_query = self.conv.shortcuts_query.is_none().then(String::new);
    }

    /// Take Escape here, before Settings, chat find or the composer can act on it.
    pub(crate) fn handle_shortcuts_sheet_key(&mut self, ctx: &egui::Context) {
        let pressed = ctx.input_mut(|i| {
            let cmd_shift = Modifiers::COMMAND.plus(Modifiers::SHIFT);
            i.consume_key(cmd_shift, Key::Slash)
                || i.consume_key(cmd_shift, Key::Questionmark)
                || (self.conv.shortcuts_query.is_some()
                    && i.consume_key(Modifiers::NONE, Key::Escape))
        });
        if pressed {
            self.toggle_shortcuts_sheet();
        }
    }

    pub(crate) fn render_shortcuts_sheet(&mut self, ctx: &egui::Context) {
        let Some(query) = &mut self.conv.shortcuts_query else {
            return;
        };
        let mut close = crate::ui::chrome::modal_backdrop(ctx, "shortcuts_sheet_backdrop");
        let screen = ctx.content_rect();
        egui::Area::new(egui::Id::new("shortcuts_sheet"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                crate::ui::chrome::modal_frame(ui).show(ui, |ui| {
                    let width = (screen.width() - 64.0).clamp(0.0, 760.0);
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
                    let search_id = egui::Id::new("shortcuts_sheet_search");
                    let focused = ui.ctx().memory(|m| m.has_focus(search_id));
                    let mut clear_clicked = false;
                    let search = egui::Frame::new()
                        .fill(c_bg_input())
                        .stroke(egui::Stroke::new(
                            1.0,
                            if focused {
                                c_composer_focus_border()
                            } else {
                                c_border_subtle()
                            },
                        ))
                        .corner_radius(RADIUS_BUTTON)
                        .inner_margin(egui::Margin::symmetric(8, 4))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                ui.label(crate::ui::chrome::icon_glyph_rich(
                                    ICON_SEARCH,
                                    FS_TINY,
                                    c_text_faint(),
                                ));
                                let has_text = !query.is_empty();
                                let field_w = (ui.available_width()
                                    - if has_text { 20.0 } else { 0.0 })
                                .max(60.0);
                                let resp = ui.add(
                                    TextEdit::singleline(query)
                                        .id(search_id)
                                        .frame(egui::Frame::NONE)
                                        .margin(egui::Margin::symmetric(1, 0))
                                        .font(egui::FontId::proportional(FS_SMALL))
                                        .hint_text("Search shortcuts…")
                                        .desired_width(field_w),
                                );
                                if has_text
                                    && crate::ui::chrome::icon_button_inline(
                                        ui,
                                        ICON_CLOSE,
                                        FS_TINY,
                                        c_text_muted(),
                                    )
                                    .on_hover_text("Clear search")
                                    .clicked()
                                {
                                    clear_clicked = true;
                                }
                                resp
                            })
                            .inner
                        })
                        .inner;
                    if clear_clicked {
                        query.clear();
                    }
                    if !search.has_focus() {
                        search.request_focus();
                    }
                    ui.add_space(8.0);
                    render_rows(
                        ui,
                        query,
                        (screen.height() - 220.0).clamp(80.0, 560.0),
                        search.changed() || search.gained_focus(),
                        self.conv.settings.steer_follow_ups,
                    );
                });
            });
        if close {
            self.conv.shortcuts_query = None;
        }
    }
}

type Section = (String, Vec<(String, String)>);

/// Keep sections together, with enough room in each column for the keys and a label.
fn column_break(sections: &[Section], width: f32) -> usize {
    if width < 640.0 || sections.len() < 2 {
        return sections.len();
    }
    // Allow two rows for each section's heading and spacing.
    let total: usize = sections.iter().map(|(_, rows)| rows.len() + 2).sum();
    let mut left = 0usize;
    let mut best = sections.len();
    let mut imbalance = total;
    for (index, (_, rows)) in sections.iter().enumerate() {
        left += rows.len() + 2;
        let gap = left.abs_diff(total - left);
        if gap < imbalance {
            imbalance = gap;
            best = index + 1;
        }
    }
    best
}

fn render_rows(ui: &mut Ui, query: &str, max_h: f32, reset_scroll: bool, steer_follow_ups: bool) {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let rows: Vec<_> = rows(steer_follow_ups)
        .into_iter()
        .filter(|(section, keys, label)| {
            let hay = format!("{section} {keys} {label}").to_lowercase();
            words.iter().all(|w| hay.contains(w))
        })
        .collect();
    let mut scroll = egui::ScrollArea::vertical();
    if reset_scroll {
        scroll = scroll.vertical_scroll_offset(0.0);
    }
    scroll
        .max_height(max_h)
        .auto_shrink([false, true])
        .show_in_padding(ui, crate::ui::chrome::MODAL_PADDING, |ui| {
            if rows.is_empty() {
                ui.label(
                    RichText::new("No shortcut matches")
                        .size(FS_SMALL)
                        .color(c_text_faint()),
                );
                return;
            }
            let mut sections: Vec<Section> = Vec::new();
            for (section, keys, label) in rows {
                match sections.iter_mut().find(|(s, _)| *s == section) {
                    Some((_, list)) => list.push((keys, label)),
                    None => sections.push((section, vec![(keys, label)])),
                }
            }
            let split = column_break(&sections, ui.available_width());
            let (left, right) = sections.split_at(split);
            // Keep the keys clear of the scroll bar, and the left column's keys clear of the
            // right column's labels.
            ui.set_max_width(ui.available_width() - 14.0);
            let spacing = ui.spacing().item_spacing.x;
            ui.spacing_mut().item_spacing.x = 32.0;
            ui.columns(if right.is_empty() { 1 } else { 2 }, |columns| {
                for (column, half) in columns.iter_mut().zip([left, right]) {
                    column.spacing_mut().item_spacing.x = spacing;
                    for (section, list) in half {
                        column.label(strong_rich(section, FS_SMALL, c_text_strong()));
                        column.add_space(4.0);
                        for (i, (keys, label)) in list.iter().enumerate() {
                            if i > 0 {
                                let y = column.cursor().top();
                                column.painter().hline(
                                    column.max_rect().x_range(),
                                    y,
                                    egui::Stroke::new(1.0, crate::ui::chrome::card_divider_color()),
                                );
                            }
                            column.add_space(3.0);
                            column.horizontal(|ui| {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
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
                                        ui.with_layout(
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(label)
                                                            .size(FS_TINY)
                                                            .color(c_text_muted()),
                                                    )
                                                    .wrap(),
                                                );
                                            },
                                        );
                                    },
                                );
                            });
                            column.add_space(3.0);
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
    fn columns_adapt_to_width_and_matching_sections() {
        let section = |n| (String::new(), vec![(String::new(), String::new()); n]);
        let sections = [section(2), section(10), section(6)];
        assert_eq!(super::column_break(&sections, 500.0), 3);
        assert_eq!(super::column_break(&sections[..1], 760.0), 1);
        assert_eq!(super::column_break(&sections[..2], 760.0), 1);
        assert_eq!(super::column_break(&sections, 760.0), 2);
    }

    #[test]
    fn sheet_lists_menu_commands_and_composer_keys() {
        let rows = super::rows(true);
        assert!(
            rows.iter()
                .any(|(_, _, l)| l.starts_with("Queue a follow-up"))
        );
        assert!(
            super::rows(false)
                .iter()
                .any(|(_, _, l)| l.starts_with("Send a text follow-up"))
        );
        assert!(rows.iter().any(|(_, _, l)| l == "Send the message"));
        assert!(rows.iter().any(|(s, _, _)| s == "Chat"));
        let add_to_chat = rows.iter().filter(|(_, _, l)| l.ends_with("to Chat"));
        let add_to_chat: Vec<_> = add_to_chat.map(|(_, _, l)| l.as_str()).collect();
        assert_eq!(add_to_chat, ["Go to Chat", "Add to Chat"]);
        // No row twice.
        for (i, row) in rows.iter().enumerate() {
            assert!(!rows[i + 1..].contains(row), "{row:?} listed twice");
        }
    }
}
