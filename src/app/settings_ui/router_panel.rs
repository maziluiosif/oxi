//! Settings → Providers → Router: strategy, guard rails, live quota / spend, and the per-provider
//! candidate setup the router picks from.

use super::super::OxiApp;
use super::provider_cli::{ProviderDot, paint_provider_badge, provider_display_name};
use crate::router::{ledger, quota};
use crate::settings::{Billing, LlmProviderKind, RouterStrategy};
use crate::theme::*;
use crate::ui::chrome::{
    card_divider_color, card_frame, draft_number_field, field_hint, ghost_button_icon, setting_row,
    setting_select, setting_slider, setting_switch, settings_card_header, settings_disclosure,
    settings_section, settings_text_field_width,
};
use crate::ui::select_menu::{SelectMenu, SelectOption};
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

        self.render_router_strategy_card(ui);
        self.render_router_quota_card(ui, &configured);
        self.render_router_candidates_card(ui, &configured);
    }

    fn render_router_strategy_card(&mut self, ui: &mut Ui) {
        settings_section(
            ui,
            "How it decides",
            Some(
                "Each turn is rated light, standard, or heavy, then candidates are scored on quality, quota left, cost, and prompt caching. The choice and why show above every reply.",
            ),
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
                settings_disclosure(
                    ui,
                    "Task classification",
                    &["Use Jev to classify tasks", "Jev"],
                    |ui| {
                        setting_switch(
                            ui,
                            &mut router.use_jev,
                            "Use Jev to classify tasks",
                            Some(
                                "Multilingual, via your OpenRouter key; billed there and counted in the budget. Without a key, or when unsure, a local fallback decides.",
                            ),
                        );
                    },
                );
            },
        );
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

    fn render_router_candidates_card(&mut self, ui: &mut Ui, configured: &[LlmProviderKind]) {
        card_frame().show(ui, |ui| {
            settings_card_header(
                ui,
                "Candidates",
                Some(
                    "Providers the router may pick from, how each is billed, and which model to run per task tier. Empty tiers use the provider's selected model.",
                ),
            );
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
                        "No candidate providers available yet. Configure at least one provider first.",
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
                ui.add_space(10.0);
                let selected_model = self.conv.settings.provider(kind).model_id.clone();
                let default_billing = Billing::default_for(kind);
                // Edit a copy: inserting the defaults while drawing would mark the settings
                // unsaved just for opening this tab.
                let mut prefs = self.conv.settings.router.prefs(kind);
                let before = prefs.clone();
                'prefs: {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let (badge_rect, _) =
                            ui.allocate_exact_size(egui::vec2(26.0, 26.0), egui::Sense::hover());
                        let dot = if prefs.enabled {
                            ProviderDot::Ready
                        } else {
                            ProviderDot::Muted
                        };
                        paint_provider_badge(
                            ui,
                            badge_rect,
                            kind,
                            prefs.enabled,
                            dot,
                            c_bg_elevated(),
                        );
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.label(strong_rich(
                                provider_display_name(kind),
                                FS_SMALL,
                                if prefs.enabled {
                                    c_text_strong()
                                } else {
                                    c_text_muted()
                                },
                            ));
                            ui.label(
                                RichText::new(if prefs.enabled {
                                    "Included in routing"
                                } else {
                                    "Excluded from routing"
                                })
                                .size(FS_TINY)
                                .color(if prefs.enabled {
                                    c_text_muted()
                                } else {
                                    c_text_faint()
                                }),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            crate::ui::chrome::toggle(ui, &mut prefs.enabled, "").on_hover_text(
                                if prefs.enabled {
                                    "Exclude this provider from automatic routing"
                                } else {
                                    "Include this provider in automatic routing"
                                },
                            );
                            if prefs.enabled {
                                let current = prefs.billing.unwrap_or(default_billing);
                                const BILLINGS: [Billing; 3] =
                                    [Billing::Subscription, Billing::PayPerUse, Billing::Local];
                                if let Some(i) = SelectMenu::new(
                                    ("router_billing", kind.slug()),
                                    current.label(),
                                )
                                .framed(136.0)
                                .show(ui, || {
                                    BILLINGS
                                        .iter()
                                        .map(|b| SelectOption::new(b.label(), *b == current))
                                        .collect()
                                }) {
                                    let b = BILLINGS[i];
                                    prefs.billing = (b != default_billing).then_some(b);
                                }
                            }
                        });
                    });
                    if !prefs.enabled {
                        break 'prefs;
                    }
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.add_space(36.0);
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let width = ((ui.available_width() - 100.0) / 3.0).clamp(110.0, 190.0);
                        for (label, field) in [
                            ("Light", &mut prefs.light_model),
                            ("Standard", &mut prefs.standard_model),
                            ("Heavy", &mut prefs.heavy_model),
                        ] {
                            ui.vertical(|ui| {
                                ui.label(RichText::new(label).size(FS_TINY).color(c_text_muted()));
                                settings_text_field_width(ui, field, &selected_model, width);
                            });
                        }
                    });
                    let q = |m: &str| {
                        let m = if m.trim().is_empty() {
                            &selected_model
                        } else {
                            m
                        };
                        crate::router::catalog::quality(m)
                    };
                    ui.horizontal(|ui| {
                        ui.add_space(36.0);
                        ui.label(
                            RichText::new(format!(
                                "Estimated quality (1\u{2013}5): light {} \u{00b7} standard {} \u{00b7} heavy {}",
                                q(&prefs.light_model),
                                q(&prefs.standard_model),
                                q(&prefs.heavy_model)
                            ))
                            .size(FS_TINY)
                            .color(c_text_faint()),
                        );
                    });
                }
                if prefs != before {
                    *self.conv.settings.router.prefs_mut(kind) = prefs;
                }
                ui.add_space(10.0);
            }
        });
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

fn compact_tokens(n: u64) -> String {
    match n {
        n if n >= 1_000_000 => format!("{:.1}M", n as f64 / 1e6),
        n if n >= 1_000 => format!("{:.1}k", n as f64 / 1e3),
        n => n.to_string(),
    }
}
