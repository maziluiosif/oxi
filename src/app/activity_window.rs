//! Activity window: a floating inspector over [`crate::agent::activity_log`] — raw provider
//! requests and response streams, retries/errors, tool calls, and ACP/MCP traffic. Opened from
//! the status bar; recording is a persisted opt-in switch inside the window.

use eframe::egui::{self, Align, Layout, RichText, ScrollArea};

use crate::agent::activity_log::{self, ActivityEntry, ActivityKind};
use crate::theme::*;
use crate::ui::scrollbar::ScrollAreaExt as _;

use super::OxiApp;

/// View state that only lives as long as the app runs (not persisted).
#[derive(Clone)]
struct ActivityView {
    open: bool,
    query: String,
    hidden: Vec<ActivityKind>,
    selected: Option<u64>,
    follow: bool,
}

impl Default for ActivityView {
    fn default() -> Self {
        Self {
            open: false,
            query: String::new(),
            hidden: Vec::new(),
            selected: None,
            follow: true,
        }
    }
}

fn view_id() -> egui::Id {
    egui::Id::new("oxi_activity_window")
}

fn load_view(ctx: &egui::Context) -> ActivityView {
    ctx.data(|d| d.get_temp::<ActivityView>(view_id()))
        .unwrap_or_default()
}

fn store_view(ctx: &egui::Context, view: ActivityView) {
    ctx.data_mut(|d| d.insert_temp(view_id(), view));
}

pub(crate) fn activity_window_open(ctx: &egui::Context) -> bool {
    load_view(ctx).open
}

pub(crate) fn toggle_activity_window(ctx: &egui::Context) {
    let mut view = load_view(ctx);
    view.open = !view.open;
    store_view(ctx, view);
}

fn kind_color(kind: ActivityKind) -> egui::Color32 {
    match kind {
        ActivityKind::Request => c_accent(),
        ActivityKind::Response => c_text(),
        ActivityKind::Retry => c_warning_fg(),
        ActivityKind::Error => c_error_fg(),
        ActivityKind::Tool | ActivityKind::Acp | ActivityKind::Mcp => c_text_muted(),
    }
}

fn entry_matches(entry: &ActivityEntry, view: &ActivityView, query: &str) -> bool {
    if view.hidden.contains(&entry.kind) {
        return false;
    }
    query.is_empty()
        || entry.title.to_lowercase().contains(query)
        || entry.body.to_lowercase().contains(query)
}

fn entry_as_text(entry: &ActivityEntry) -> String {
    format!(
        "[{}] {} · {}\n{}\n",
        entry.at.format("%H:%M:%S%.3f"),
        entry.kind.label(),
        entry.title,
        entry.body
    )
}

impl OxiApp {
    /// Render the Activity window when it is open. Call once per frame from the top-level `ui`.
    pub(crate) fn render_activity_window(&mut self, ctx: &egui::Context) {
        let mut view = load_view(ctx);
        if !view.open {
            return;
        }
        let mut open = true;
        let mut recording = self.conv.settings.activity_log_enabled;
        let entries = activity_log::snapshot();
        let query = view.query.trim().to_lowercase();
        let visible: Vec<_> = entries
            .iter()
            .filter(|e| entry_matches(e, &view, &query))
            .cloned()
            .collect();

        let screen = ctx.content_rect();
        let size = egui::vec2(
            (screen.width() * 0.7).min(980.0),
            (screen.height() * 0.7).min(720.0),
        );
        egui::Window::new(crate::ui::chrome::window_title("Activity"))
            .id(view_id())
            .default_pos(crate::ui::chrome::window_default_pos(ctx, size))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size(size)
            .min_size(egui::vec2(420.0, 260.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    crate::ui::chrome::toggle(ui, &mut recording, "Record").on_hover_text(
                        "Capture raw provider requests/responses, tool calls and ACP/MCP \
                             traffic. Credentials are redacted. Kept in memory only.",
                    );
                    crate::ui::chrome::toggle(ui, &mut view.follow, "Follow")
                        .on_hover_text("Keep the newest entry in view");
                    crate::ui::chrome::settings_text_field_width(
                        ui,
                        &mut view.query,
                        "Filter…",
                        180.0,
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if crate::ui::chrome::ghost_button(ui, "Clear", false).clicked() {
                            activity_log::clear();
                            view.selected = None;
                        }
                        let copy = ui.add_enabled_ui(!visible.is_empty(), |ui| {
                            crate::ui::chrome::ghost_button(ui, "Copy shown", false)
                        });
                        if copy.inner.clicked() {
                            let all: String = visible.iter().map(|e| entry_as_text(e)).collect();
                            ui.ctx().copy_text(all);
                            crate::ui::chrome::show_toast(ui.ctx(), "Activity log copied");
                        }
                    });
                });
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    for kind in ActivityKind::ALL {
                        let shown = !view.hidden.contains(&kind);
                        let count = entries.iter().filter(|e| e.kind == kind).count();
                        let label = format!("{} {count}", kind.label());
                        if crate::ui::chrome::pill_tab(ui, &label, shown) {
                            if shown {
                                view.hidden.push(kind);
                            } else {
                                view.hidden.retain(|k| *k != kind);
                            }
                        }
                    }
                });
                ui.add_space(4.0);
                crate::ui::chrome::hairline(ui);
                ui.add_space(4.0);

                if entries.is_empty() {
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new(if recording {
                            "Recording. Send a message and the traffic shows up here."
                        } else {
                            "Recording is off. Turn on Record to capture what oxi sends to \
                             providers and agents, and what comes back."
                        })
                        .color(c_text_muted()),
                    );
                    return;
                }

                let list_h = (ui.available_height() * 0.42).max(120.0);
                let row_h = ui.spacing().interact_size.y;
                let selected = view.selected;
                let follow = view.follow;
                ScrollArea::vertical()
                    .id_salt("activity_list")
                    .max_height(list_h)
                    .auto_shrink([false, false])
                    .stick_to_bottom(follow)
                    .show_rows(ui, row_h, visible.len(), |ui, range| {
                        for entry in &visible[range] {
                            let text = RichText::new(format!(
                                "{}  {:<8}  {}",
                                entry.at.format("%H:%M:%S%.3f"),
                                entry.kind.label(),
                                entry.title
                            ))
                            .monospace()
                            .size(FS_SMALL)
                            .color(kind_color(entry.kind));
                            let resp = ui.add_sized(
                                [ui.available_width(), row_h],
                                egui::Button::selectable(selected == Some(entry.id), text)
                                    .right_text(()),
                            );
                            if resp.clicked() {
                                view.selected = Some(entry.id);
                                view.follow = false;
                            }
                        }
                    });
                ui.add_space(4.0);
                crate::ui::chrome::hairline(ui);
                ui.add_space(4.0);

                let detail = view
                    .selected
                    .and_then(|id| visible.iter().find(|e| e.id == id))
                    .or(visible.last());
                if let Some(entry) = detail {
                    ui.horizontal(|ui| {
                        ui.label(strong_rich(
                            format!("{} · {}", entry.kind.label(), entry.title),
                            FS_SMALL,
                            c_text_strong(),
                        ));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if crate::ui::chrome::ghost_button_icon(ui, ICON_COPY, "Copy", false)
                                .clicked()
                            {
                                ui.ctx().copy_text(entry.body.clone());
                                crate::ui::chrome::show_toast(ui.ctx(), "Entry copied");
                            }
                        });
                    });
                    ScrollArea::both()
                        .id_salt(("activity_detail", entry.id))
                        .auto_shrink([false, false])
                        .show_both_ways(ui, |ui, _| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(if entry.body.is_empty() {
                                        "(empty)"
                                    } else {
                                        entry.body.as_str()
                                    })
                                    .monospace()
                                    .size(FS_SMALL),
                                )
                                .selectable(true)
                                .extend(),
                            );
                        });
                }
            });

        if recording != self.conv.settings.activity_log_enabled {
            self.conv.settings.activity_log_enabled = recording;
            activity_log::set_enabled(recording);
            self.save_settings_quietly();
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            open = false;
        }
        view.open = open;
        store_view(ctx, view);
        if recording {
            // New entries arrive from background threads; keep the list live while it's shown.
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
    }
}
