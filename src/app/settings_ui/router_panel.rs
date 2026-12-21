//! Settings → Providers → Router: which providers it may use and the models starred as
//! preferred, live quota / spend, and the rarely needed rest under Advanced.

use super::super::OxiApp;
use super::provider_cli::{ProviderDot, paint_provider_badge, provider_display_name};
use crate::router::{bench, ledger, models, quota};
use crate::settings::{Billing, LlmProviderKind, RouterStrategy};
use crate::theme::*;
use crate::ui::chrome::{
    card_divider_color, card_frame, draft_number_field, field_hint, ghost_button_icon, setting_row,
    setting_select, setting_slider, setting_switch, settings_disclosure, settings_section,
};
use crate::ui::select_menu::SelectOption;
use eframe::egui::{self, Align, Layout, RichText, Stroke, Ui};

/// Re-probe quota at most this often while the page is open.
const PAGE_REFRESH_SECS: f64 = 120.0;

impl OxiApp {
    pub(super) fn render_router_settings(&mut self, ui: &mut Ui) {
        let configured: Vec<LlmProviderKind> = self
            .cached_configured_providers(ui.ctx())
            .into_iter()
            .filter(|k| !k.is_pseudo())
            .collect();
        self.maybe_auto_refresh_quota(ui.ctx());

        self.render_router_models_card(ui, &configured);
        self.render_router_quota_card(ui, &configured);
        self.render_router_advanced_card(ui, &configured);
    }

    fn render_router_advanced_card(&mut self, ui: &mut Ui, configured: &[LlmProviderKind]) {
        card_frame().show(ui, |ui| {
            settings_disclosure(
                ui,
                "Advanced",
&[],
                |ui| {
                let router_cfg = self.conv.settings.provider_mut(LlmProviderKind::Router);
                let current = RouterStrategy::from_id(&router_cfg.model_id);
                if let Some(i) = setting_select(
                    ui,
                    "router_default_strategy",
                    "Default strategy",
                    Some(current.description()),
                    current.label(),
                    || {
                        RouterStrategy::ALL
                            .iter()
                            .map(|s| {
                                SelectOption::new(s.label(), *s == current).detail(s.description())
                            })
                            .collect()
                    },
                ) {
                    router_cfg.model_id = RouterStrategy::ALL[i].id().to_string();
                }

                let router = &mut self.conv.settings.router;
                setting_slider(
                    ui,
                    "Subscription reserve",
                    Some(
                        "Light and standard tasks leave a subscription once less than this share of its window is left.",
                    ),
                    &mut router.reserve_pct,
                    0..=50,
                    None,
                    Some("%"),
                );
                let budget_help = format!(
                    "Pay-per-use providers are skipped past it; 0 means no cap. Spent this month (est.): ${:.2}.",
                    ledger::spend_this_month()
                );
                setting_row(ui, "Monthly pay-per-use budget", Some(&budget_help), |ui| {
                    draft_number_field(
                        ui,
                        "router_monthly_budget_usd",
                        &mut router.monthly_budget_usd,
                        0.0,
                        0.0,
                        10_000.0,
                        "0",
                        84.0,
                    );
                    ui.label(RichText::new("$").size(FS_SMALL).color(c_text_muted()));
                });
                setting_switch(
                    ui,
                    &mut router.failover,
                    "Continue with another provider when quota is reached",
                    Some(
                        "Router can switch to enabled local or paid models within your budget. A manually selected ACP agent switches only to another enabled ACP agent without an API key. Pending approvals or running tools stop the switch.",
                    ),
                );
                ui.add_enabled_ui(router.failover, |ui| {
                    setting_switch(
                        ui,
                        &mut router.wait_for_quota,
                        "Wait for quota to reset when every provider is out",
                        Some("Wait for the earliest known reset, up to 24 hours in total. Stop cancels the wait."),
                    );
                });
                setting_switch(
                    ui,
                    &mut router.use_jev,
                    "Use Jev to classify tasks",
                    Some(
                        "Multilingual, via your OpenRouter key; billed there and counted in the budget. Without a key, or when unsure, a local fallback decides.",
                    ),
                );
                for &kind in configured {
                    let mut prefs = router.prefs(kind);
                    if !prefs.enabled {
                        continue;
                    }
                    let default = Billing::default_for(kind);
                    let current = prefs.billing.unwrap_or(default);
                    const BILLINGS: [Billing; 3] =
                        [Billing::Subscription, Billing::PayPerUse, Billing::Local];
                    if let Some(i) = setting_select(
                        ui,
                        ("router_billing", kind.slug()),
                        &format!("Billing: {}", provider_display_name(kind)),
                        None,
                        current.label(),
                        || {
                            BILLINGS
                                .iter()
                                .map(|b| SelectOption::new(b.label(), *b == current))
                                .collect()
                        },
                    ) {
                        prefs.billing = (BILLINGS[i] != default).then_some(BILLINGS[i]);
                        *router.prefs_mut(kind) = prefs;
                    }
                }
                },
            );
        });
    }

    fn render_router_quota_card(&mut self, ui: &mut Ui, configured: &[LlmProviderKind]) {
        card_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                // Hand-built header (it shares the row with Refresh), so it hooks into the
                // Settings search reveal itself.
                let flash = ui.painter().add(egui::Shape::Noop);
                let title = ui.label(strong_rich("Usage & quota", FS_H3, c_text_strong()));
                crate::ui::chrome::settings_reveal_flash(ui, "Usage & quota", title.rect, flash);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if self.active_quota_is_refreshing() {
                        crate::theme::small_spinner(ui);
                    } else if ghost_button_icon(ui, ICON_REFRESH, "Refresh", false).clicked() {
                        self.spawn_quota_refresh(ui.ctx(), true);
                    }
                });
            });
            ui.add_space(4.0);
            field_hint(
                ui,
                "Subscription usage reading is enabled by default and can be toggled inside Claude Code, Codex CLI, and Antigravity. GPT Codex and OpenRouter report usage automatically; other providers are tracked from oxi's own history.",
            );
            ui.add_space(8.0);

            let now = quota::now_secs();
            let week_ago = now.saturating_sub(7 * 86_400);
            if configured.is_empty() {
                let y = ui.cursor().top();
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    y,
                    Stroke::new(1.0, card_divider_color()),
                );
                ui.add_space(10.0);
                ui.label(
                    RichText::new(
                        "No providers configured yet. Sign in to a coding agent or add an API key in Providers to see usage here.",
                    )
                    .size(FS_SMALL)
                    .color(c_text_muted()),
                );
                ui.add_space(4.0);
                return;
            }
            for &kind in configured {
                let y = ui.cursor().top();
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    y,
                    Stroke::new(1.0, card_divider_color()),
                );
                ui.add_space(8.0);
                let billing = self.conv.settings.router.billing(kind);
                let model = self.conv.settings.provider(kind).model_id.clone();
                let cooldown = self.active_quota_cooldown_for(kind, &model);
                let dot = if self.active_quota_is_exhausted(kind, &model) {
                    ProviderDot::Warning
                } else {
                    ProviderDot::Ready
                };
                let snap = self.active_quota_snapshot(kind);
                let mut clear_cd = false;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let (badge_rect, _) =
                        ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::hover());
                    paint_provider_badge(ui, badge_rect, kind, true, dot, c_bg_elevated());
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            ui.label(strong_rich(
                                provider_display_name(kind),
                                FS_SMALL,
                                c_text_strong(),
                            ));
                            ui.label(
                                RichText::new(billing.label())
                                    .size(FS_TINY)
                                    .color(c_text_faint()),
                            );
                            if let Some(left) = cooldown {
                                ui.label(
                                    RichText::new(format!(
                                        "cooling down {}",
                                        crate::router::decide::short_duration(left)
                                    ))
                                    .size(FS_TINY)
                                    .color(c_warning_fg()),
                                )
                                .on_hover_text("Skipped after a rate-limit or quota error");
                                if crate::ui::chrome::mini_button(ui, "Clear").clicked() {
                                    clear_cd = true;
                                }
                            }
                        });
                        if let Some(snap) = &snap {
                            let mut parts: Vec<String> =
                                snap.windows.iter().map(|w| w.summary(now)).collect();
                            if snap.unexplained_limit() {
                                parts.push("Usage limit reached".into());
                            }
                            if let Some(c) = snap.credits_left {
                                parts.push(format!("${c:.2} credit left"));
                            }
                            if let Some(plan) = &snap.plan {
                                parts.push(format!("plan: {plan}"));
                            }
                            if !parts.is_empty() {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(parts.join(" \u{00b7} "))
                                            .size(FS_TINY)
                                            .color(c_text_muted()),
                                    )
                                    .wrap(),
                                );
                            }
                            if let Some(err) = &snap.error {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(err).size(FS_TINY).color(c_error_fg()),
                                    )
                                    .wrap(),
                                );
                            } else if !snap.source.is_empty() {
                                ui.label(
                                    RichText::new(format!(
                                        "{} \u{00b7} updated {} ago",
                                        snap.source,
                                        crate::router::decide::short_duration(
                                            now.saturating_sub(snap.updated_at)
                                        )
                                    ))
                                    .size(FS_TINY)
                                    .color(c_text_faint()),
                                );
                            }
                        }
                        if self.active_remote_host().is_none() {
                            let week = ledger::totals(Some(kind), week_ago);
                            if week.requests > 0 {
                                let mut line = format!(
                                    "Last 7 days in oxi: {} requests, {} tokens",
                                    week.requests,
                                    compact_tokens(week.tokens)
                                );
                                if billing == Billing::PayPerUse {
                                    line.push_str(&format!(", ~${:.2}", week.cost));
                                }
                                ui.label(RichText::new(line).size(FS_TINY).color(c_text_faint()));
                            }
                        }
                    });
                });
                if clear_cd {
                    self.active_quota_clear_cooldown(kind);
                }
                ui.add_space(8.0);
            }
        });
    }

    fn render_router_models_card(&mut self, ui: &mut Ui, configured: &[LlmProviderKind]) {
        settings_section(
            ui,
            "Models",
            Some(
                "Router picks the best one for each message and shows why above the reply. Star the models you like: they go first when they are good enough for the task and have quota left.",
            ),
            |ui| {
                if configured.is_empty() {
                    field_hint(
                        ui,
                        "Nothing to choose from yet. Set up at least one provider first.",
                    );
                }
                // Providers the Router skips stay out of the way at the end.
                let (on, off): (Vec<_>, Vec<_>) = configured
                    .iter()
                    .copied()
                    .partition(|k| self.conv.settings.router.prefs(*k).enabled);
                let off_id = egui::Id::new("router_show_off");
                let mut show_off = ui.data(|d| d.get_temp::<bool>(off_id).unwrap_or_default());
                let folded = off.len() > 1 && !show_off;
                for &kind in on.iter().chain(off.iter().filter(|_| !folded)) {
                    let y = ui.cursor().top();
                    ui.painter().hline(
                        ui.max_rect().x_range(),
                        y,
                        Stroke::new(1.0, card_divider_color()),
                    );
                    ui.add_space(10.0);
                    self.render_router_provider(ui, kind);
                    ui.add_space(10.0);
                }
                if off.len() > 1 {
                    let label = if show_off {
                        "Hide providers that are off".to_string()
                    } else {
                        format!("Show {} providers that are off", off.len())
                    };
                    if crate::ui::chrome::mini_button(ui, &label).clicked() {
                        show_off = !show_off;
                        ui.data_mut(|d| d.insert_temp(off_id, show_off));
                    }
                }
            },
        );
    }

    /// One provider: whether the Router may use it, its starred models, and the rest folded.
    fn render_router_provider(&mut self, ui: &mut Ui, kind: LlmProviderKind) {
        // Edit a copy: inserting the defaults while drawing would mark the settings unsaved
        // just for opening this page.
        let mut prefs = self.conv.settings.router.prefs(kind);
        let was_enabled = prefs.enabled;
        let mut offered = models::candidates(&self.conv.settings, kind);
        if self.conv.settings_page.swapped {
            // The list kept on this computer says nothing about what a server offers.
            let selected = self
                .conv
                .settings
                .provider(kind)
                .model_id
                .trim()
                .to_string();
            offered.retain(|m| *m == selected || self.conv.settings.is_starred(kind, m));
        }
        let open_id = egui::Id::new(("router_models_open", kind.slug()));
        let mut open = ui.data(|d| d.get_temp::<bool>(open_id).unwrap_or_default());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let (badge_rect, _) =
                ui.allocate_exact_size(egui::vec2(26.0, 26.0), egui::Sense::hover());
            let dot = if prefs.enabled {
                ProviderDot::Ready
            } else {
                ProviderDot::Muted
            };
            paint_provider_badge(ui, badge_rect, kind, prefs.enabled, dot, c_bg_elevated());
            ui.label(strong_rich(
                provider_display_name(kind),
                FS_SMALL,
                if prefs.enabled {
                    c_text_strong()
                } else {
                    c_text_muted()
                },
            ));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                crate::ui::chrome::toggle(ui, &mut prefs.enabled, "").on_hover_text(
                    if prefs.enabled {
                        "Router may use this provider"
                    } else {
                        "Router skips this provider"
                    },
                );
            });
        });
        if prefs.enabled != was_enabled {
            *self.conv.settings.router.prefs_mut(kind) = prefs;
        }
        if !was_enabled {
            return;
        }
        let names = models::display_names(&self.conv.settings, kind);
        let (starred, others): (Vec<String>, Vec<String>) = offered
            .into_iter()
            .partition(|m| self.conv.settings.is_starred(kind, m));
        // A short list needs no folding.
        let fold = others.len() > 2;
        let mut toggled = None;
        ui.add_space(4.0);
        for (model, on) in starred
            .iter()
            .map(|m| (m, true))
            .chain(others.iter().filter(|_| open || !fold).map(|m| (m, false)))
        {
            let name = names.get(model).unwrap_or(model);
            if model_row(ui, name, model, on) {
                toggled = Some(model.clone());
            }
        }
        if fold {
            ui.horizontal(|ui| {
                ui.add_space(34.0);
                let label = if open {
                    "Show less".to_string()
                } else if starred.is_empty() {
                    format!("Show {} models", others.len())
                } else {
                    format!("Show {} more", others.len())
                };
                if crate::ui::chrome::mini_button(ui, &label).clicked() {
                    open = !open;
                    ui.data_mut(|d| d.insert_temp(open_id, open));
                }
            });
        }
        if let Some(model) = toggled {
            self.conv.settings.toggle_star(kind, &model);
        }
    }

    fn maybe_auto_refresh_quota(&mut self, ctx: &egui::Context) {
        let id = egui::Id::new("router_quota_auto_refresh")
            .with(self.active_remote_host().unwrap_or(""));
        let now = ctx.input(|i| i.time);
        let last = ctx.data(|d| d.get_temp::<f64>(id));
        if last.is_none_or(|t| now - t >= PAGE_REFRESH_SECS) {
            ctx.data_mut(|d| d.insert_temp(id, now));
            self.spawn_quota_refresh(ctx, last.is_none());
        }
    }

    fn spawn_quota_refresh(&mut self, ctx: &egui::Context, force: bool) {
        self.refresh_active_quotas(ctx, force, false);
    }
}

/// A model with its star; the whole row toggles it. Returns whether it was clicked.
fn model_row(ui: &mut Ui, name: &str, id: &str, starred: bool) -> bool {
    const INDENT: f32 = 34.0;
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), egui::Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, starred, name)
    });
    let row = rect.with_min_x(rect.left() + INDENT - 6.0);
    let hot = resp.hovered() || resp.has_focus();
    if hot {
        ui.painter().rect_filled(row, RADIUS_ROW, c_row_hover());
    }
    crate::ui::chrome::keyboard_focus_ring(ui, &resp, egui::CornerRadius::same(RADIUS_ROW));
    let y = rect.center().y;
    ui.painter().text(
        egui::pos2(rect.left() + INDENT + 7.0, y),
        egui::Align2::CENTER_CENTER,
        if starred {
            ICON_STAR
        } else {
            ICON_STAR_OUTLINE
        },
        egui::FontId::new(FS_H3, icon_font()),
        if starred {
            c_accent()
        } else if hot {
            c_text_strong()
        } else {
            c_text_faint()
        },
    );
    let strengths = bench::strengths(id);
    let mut right = row.right() - 8.0;
    if !strengths.is_empty() {
        let text = if strengths.len() == bench::TaskKind::ALL.len() {
            "Strong at everything".to_string()
        } else {
            format!("Strong at {}", strengths.join(", "))
        };
        let galley =
            ui.painter()
                .layout_no_wrap(text, egui::FontId::proportional(FS_TINY), c_text_faint());
        right -= galley.size().x;
        ui.painter().galley(
            egui::pos2(right, y - galley.size().y / 2.0),
            galley,
            c_text_faint(),
        );
        right -= 12.0;
    }
    let left = rect.left() + INDENT + 24.0;
    let mut text = egui::text::LayoutJob::single_section(
        name.to_string(),
        egui::TextFormat::simple(egui::FontId::proportional(FS_SMALL), c_text()),
    );
    text.wrap = egui::text::TextWrapping::truncate_at_width((right - left).max(40.0));
    let galley = ui.painter().layout_job(text);
    ui.painter().galley(
        egui::pos2(left, y - galley.size().y / 2.0),
        galley,
        c_text(),
    );
    let hint = if starred {
        "Remove star"
    } else {
        "Prefer this model"
    };
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!("{hint}\n{id}"))
        .clicked()
}

fn compact_tokens(n: u64) -> String {
    match n {
        n if n >= 1_000_000 => format!("{:.1}M", n as f64 / 1e6),
        n if n >= 1_000 => format!("{:.1}k", n as f64 / 1e3),
        n => n.to_string(),
    }
}
