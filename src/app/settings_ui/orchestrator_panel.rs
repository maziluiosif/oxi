//! Settings → Providers → Orchestrator: the lead agent the user talks to, the team it may
//! hand work to, and clear `[ Auto | Ask ]` permissions for orchestrator tools.

use super::super::OxiApp;
use super::super::state::SettingsTab;
use super::permissions_panel::render_oxi_tool_confirm_group;
use super::provider_cli::{ProviderDot, paint_provider_badge, provider_display_name};
use crate::settings::{LlmProviderKind, MAX_WORKERS_LIMIT, OXI_TOOLS, OxiToolGroup, WorkerSlot};
use crate::theme::*;
use crate::ui::chrome::{
    card_divider_color, card_frame, field_hint, ghost_button, setting_row, setting_select,
    setting_slider, settings_card_header, settings_section, settings_text_field_width,
};
use crate::ui::select_menu::{SelectMenu, SelectOption};
use eframe::egui::{self, Align, Layout, RichText, Stroke, Ui};

impl OxiApp {
    pub(super) fn render_orchestrator_settings(&mut self, ui: &mut Ui) {
        let agents: Vec<LlmProviderKind> = self
            .cached_configured_providers(ui.ctx())
            .into_iter()
            .filter(|k| !k.is_pseudo())
            .collect();
        self.render_orchestrator_lead_card(ui, &agents);
        self.render_orchestrator_team_card(ui, &agents);
        self.render_orchestrator_confirmations_card(ui);
    }

    fn render_orchestrator_confirmations_card(&mut self, ui: &mut Ui) {
        let mut open_all_permissions = false;
        let orch_tools: Vec<_> = OXI_TOOLS
            .iter()
            .filter(|t| t.group == OxiToolGroup::Orchestrator)
            .collect();
        let ask_count = orch_tools
            .iter()
            .filter(|t| self.conv.settings.oxi_tool_asks(t.name))
            .count();
        let auto_count = orch_tools.len().saturating_sub(ask_count);
        let summary = format!("{ask_count} ask \u{00b7} {auto_count} auto");

        settings_section(
            ui,
            "Tool permissions",
            Some(
                "Choose whether the lead agent runs each orchestrator tool automatically (Auto) or pauses for your approval (Ask). Agents in auto-approve/bypass mode skip these prompts.",
            ),
            |ui| {
                setting_row(ui, "Orchestrator tools", Some(&summary), |ui| {
                    if ghost_button(ui, "All permissions \u{2192}", false)
                        .on_hover_text("Open Settings → Permissions to configure every tool")
                        .clicked()
                    {
                        open_all_permissions = true;
                    }
                });
                render_oxi_tool_confirm_group(
                    ui,
                    &mut self.conv.settings,
                    OxiToolGroup::Orchestrator,
                );
            },
        );

        if open_all_permissions {
            self.conv.settings_page.provider_detail_open = false;
            self.conv.settings_page.tab = SettingsTab::Permissions;
        }
    }

    fn render_orchestrator_lead_card(&mut self, ui: &mut Ui, agents: &[LlmProviderKind]) {
        let mut leads: Vec<LlmProviderKind> =
            agents.iter().copied().filter(|k| k.is_acp()).collect();
        let current = self.conv.settings.orchestrator.lead_provider;
        if !leads.contains(&current) {
            leads.insert(0, current);
        }
        settings_section(
            ui,
            "Lead",
            Some(
                "The agent you talk to. It plans, delegates work to the team below (in parallel work trees when several agents edit at once), follows progress, and merges changes back as uncommitted edits.",
            ),
            |ui| {
                if let Some(i) = setting_select(
                    ui,
                    "orchestrator_lead",
                    "Lead agent",
                    None,
                    provider_display_name(current),
                    || {
                        leads
                            .iter()
                            .map(|k| SelectOption::new(provider_display_name(*k), *k == current))
                            .collect()
                    },
                ) && leads[i] != current
                {
                    let orch = &mut self.conv.settings.orchestrator;
                    orch.lead_provider = leads[i];
                    orch.lead_model.clear();
                }
                let selected = self
                    .conv
                    .settings
                    .provider(self.conv.settings.orchestrator.lead_provider)
                    .model_id
                    .clone();
                setting_row(
                    ui,
                    "Lead model",
                    Some("Empty uses the model selected for that agent."),
                    |ui| {
                        settings_text_field_width(
                            ui,
                            &mut self.conv.settings.orchestrator.lead_model,
                            &selected,
                            200.0,
                        )
                    },
                );
                setting_slider(
                    ui,
                    "Workers at once",
                    Some("Per lead chat. Each worker runs in its own agent session."),
                    &mut self.conv.settings.orchestrator.max_workers,
                    1..=MAX_WORKERS_LIMIT,
                    None,
                    None,
                );
            },
        );
    }

    fn render_orchestrator_team_card(&mut self, ui: &mut Ui, agents: &[LlmProviderKind]) {
        card_frame().show(ui, |ui| {
            settings_card_header(
                ui,
                "Team",
                Some(
                    "Agents the lead may spawn as workers. Add notes to guide which agent handles what, or pin a model. The lead checks quota and falls back to other enabled members when one runs out.",
                ),
            );
            let now = crate::router::quota::now_secs();
            let selected_models: Vec<String> = self
                .conv
                .settings
                .orchestrator
                .workers
                .iter()
                .map(|slot| {
                    let m = if slot.model.trim().is_empty() {
                        self.conv.settings.provider(slot.provider).model_id.trim()
                    } else {
                        slot.model.trim()
                    };
                    if m == "default" {
                        String::new()
                    } else {
                        m.to_string()
                    }
                })
                .collect();
            let orch = &mut self.conv.settings.orchestrator;
            if orch.workers.is_empty() {
                let y = ui.cursor().top();
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    y,
                    Stroke::new(1.0, card_divider_color()),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(
                            "Using every configured coding agent with its selected model.",
                        )
                        .size(FS_SMALL)
                        .color(c_text_muted()),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ghost_button(ui, "Customize team", false).clicked() {
                            orch.workers = agents
                                .iter()
                                .copied()
                                .filter(|k| k.is_acp())
                                .map(|provider| WorkerSlot {
                                    provider,
                                    model: String::new(),
                                    note: String::new(),
                                    enabled: true,
                                })
                                .collect();
                        }
                    });
                });
                ui.add_space(4.0);
                return;
            }
            let mut remove = None;
            for (i, slot) in orch.workers.iter_mut().enumerate() {
                let y = ui.cursor().top();
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    y,
                    Stroke::new(1.0, card_divider_color()),
                );
                ui.add_space(10.0);
                ui.push_id(("orchestrator_slot", i), |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let (badge_rect, _) =
                            ui.allocate_exact_size(egui::vec2(26.0, 26.0), egui::Sense::hover());
                        let dot = if slot.enabled {
                            ProviderDot::Ready
                        } else {
                            ProviderDot::Muted
                        };
                        paint_provider_badge(
                            ui,
                            badge_rect,
                            slot.provider,
                            slot.enabled,
                            dot,
                            c_bg_elevated(),
                        );
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.label(strong_rich(
                                provider_display_name(slot.provider),
                                FS_SMALL,
                                if slot.enabled {
                                    c_text_strong()
                                } else {
                                    c_text_muted()
                                },
                            ));
                            if slot.enabled {
                                if let Some((text, color, hover)) =
                                    slot_quota_badge(slot.provider, &selected_models[i], now)
                                {
                                    ui.label(RichText::new(text).size(FS_TINY).color(color))
                                        .on_hover_text(hover);
                                } else {
                                    ui.label(
                                        RichText::new("Included in team")
                                            .size(FS_TINY)
                                            .color(c_text_muted()),
                                    );
                                }
                            } else {
                                ui.label(
                                    RichText::new("Paused \u{00b7} won't be assigned work")
                                        .size(FS_TINY)
                                        .color(c_text_faint()),
                                );
                            }
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if crate::ui::chrome::dismiss_button(ui)
                                .on_hover_text("Remove from the team")
                                .clicked()
                            {
                                remove = Some(i);
                            }
                            crate::ui::chrome::toggle(ui, &mut slot.enabled, "").on_hover_text(
                                if slot.enabled {
                                    "Pause this agent (keep its note without assigning work)"
                                } else {
                                    "Include this agent in the orchestrator team"
                                },
                            );
                        });
                    });
                    if slot.enabled {
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.add_space(36.0);
                            ui.spacing_mut().item_spacing.x = 8.0;
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new("Model override")
                                        .size(FS_TINY)
                                        .color(c_text_muted()),
                                );
                                settings_text_field_width(
                                    ui,
                                    &mut slot.model,
                                    "default (selected)",
                                    170.0,
                                );
                            });
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new("Strengths / note for the lead")
                                        .size(FS_TINY)
                                        .color(c_text_muted()),
                                );
                                let width = (ui.available_width() - 8.0).clamp(160.0, 380.0);
                                settings_text_field_width(
                                    ui,
                                    &mut slot.note,
                                    "e.g. backend, tests, reviews",
                                    width,
                                );
                            });
                        });
                    }
                });
                ui.add_space(10.0);
            }
            if let Some(i) = remove {
                orch.workers.remove(i);
            }
            let y = ui.cursor().top();
            ui.painter().hline(
                ui.max_rect().x_range(),
                y,
                Stroke::new(1.0, card_divider_color()),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let picked = SelectMenu::new("orchestrator_add_agent", "Add agent\u{2026}")
                    .framed(180.0)
                    .show(ui, || {
                        agents
                            .iter()
                            .map(|k| SelectOption::new(provider_display_name(*k), false))
                            .collect()
                    });
                if let Some(i) = picked {
                    self.conv.settings.orchestrator.workers.push(WorkerSlot {
                        provider: agents[i],
                        model: String::new(),
                        note: String::new(),
                        enabled: true,
                    });
                }
                if ghost_button(ui, "Use every agent", false)
                    .on_hover_text("Reset to every configured agent with its selected model")
                    .clicked()
                {
                    self.conv.settings.orchestrator.workers.clear();
                }
            });
            field_hint(
                ui,
                "Add an agent twice to offer it with two models (e.g. a fast one and a strong one).",
            );
            ui.add_space(2.0);
        });
    }
}

fn slot_quota_badge(
    provider: LlmProviderKind,
    effective_model: &str,
    now: u64,
) -> Option<(String, egui::Color32, String)> {
    let snap = crate::router::quota::snapshot(provider);
    let cooldown = crate::router::quota::cooldown_for(provider, effective_model);
    let snap_exhausted = snap
        .as_ref()
        .is_some_and(|s| s.is_exhausted_for(effective_model, now));
    if cooldown.is_some() || snap_exhausted {
        let mut hover_parts: Vec<String> = Vec::new();
        if let Some(secs) = cooldown {
            hover_parts.push(format!(
                "Cooling down ({} left)",
                crate::router::decide::short_duration(secs)
            ));
        }
        if let Some(snap) = &snap {
            if let Some(secs) = snap.reset_in(effective_model, now) {
                hover_parts.push(format!(
                    "Resets in {}",
                    crate::router::decide::short_duration(secs)
                ));
            }
            let applicable: Vec<&crate::router::quota::UsageWindow> = snap
                .windows
                .iter()
                .filter(|w| w.applies_to(effective_model))
                .collect();
            let windows = if applicable.is_empty() {
                snap.windows.iter().collect::<Vec<_>>()
            } else {
                applicable
            };
            for w in windows {
                hover_parts.push(w.summary(now));
            }
            if let Some(c) = snap.credits_left
                && c <= 0.0
            {
                hover_parts.push("$0.00 credit left".into());
            }
        }
        let hover = if hover_parts.is_empty() {
            "Out of quota \u{2014} oxi will fall back to another enabled team member".to_string()
        } else {
            hover_parts.join(" \u{00b7} ")
        };
        return Some(("Out of quota".to_string(), c_error_fg(), hover));
    }

    let snap = snap?;
    if snap.windows.is_empty() {
        return None;
    }
    let applicable: Vec<&crate::router::quota::UsageWindow> = snap
        .windows
        .iter()
        .filter(|w| w.applies_to(effective_model))
        .collect();
    let windows = if applicable.is_empty() {
        snap.windows.iter().collect::<Vec<_>>()
    } else {
        applicable
    };
    let mut parts = Vec::with_capacity(windows.len());
    let mut hover_parts = Vec::with_capacity(windows.len());
    let mut max_used = 0.0_f64;
    for w in &windows {
        let used = match w.resets_at {
            Some(t) if t <= now => 0.0,
            _ => w.used_pct,
        };
        if used > max_used {
            max_used = used;
        }
        parts.push(format!("{} {:.0}%", w.label, used));
        hover_parts.push(w.summary(now));
    }
    let color = if max_used >= 75.0 {
        c_warning_fg()
    } else {
        c_text_muted()
    };
    Some((parts.join(" \u{00b7} "), color, hover_parts.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::router::quota::{QuotaSnapshot, TEST_LOCK, UsageWindow};

    #[test]
    fn slot_quota_badge_tracks_scoped_cooldown_and_overlapping_resets() {
        let _guard = TEST_LOCK.blocking_lock();
        let agy = LlmProviderKind::AntigravityAcp;
        let claude = LlmProviderKind::ClaudeCodeAcp;
        let now = crate::router::quota::now_secs();
        crate::router::quota::clear_cooldown(agy);
        crate::router::quota::clear_snapshot_for_tests(agy);
        crate::router::quota::clear_cooldown(claude);
        crate::router::quota::clear_snapshot_for_tests(claude);

        // Model-scoped cooldown hits Antigravity's Claude/GPT pool only, leaving Gemini available.
        crate::router::quota::start_cooldown(
            agy,
            "claude-opus-4-6",
            "rate limit",
            std::time::Duration::from_secs(600),
        );
        let agy_claude = slot_quota_badge(agy, "claude-opus-4-6", now);
        let agy_gemini = slot_quota_badge(agy, "gemini-2.5-pro", now);
        assert_eq!(
            agy_claude.as_ref().map(|b| b.0.as_str()),
            Some("Out of quota")
        );
        assert!(
            agy_gemini.is_none(),
            "gemini pool should not show claude|gpt cooldown"
        );
        crate::router::quota::clear_cooldown(agy);

        // Overlapping exhausted windows report the latest blocking reset (7d, not 5h),
        // while a 99% window is not treated as exhausted.
        crate::router::quota::set_snapshot_for_tests(
            claude,
            QuotaSnapshot {
                windows: vec![
                    UsageWindow {
                        label: "5h".into(),
                        used_pct: 100.0,
                        resets_at: Some(now + 3_600),
                        model_scope: None,
                    },
                    UsageWindow {
                        label: "7d".into(),
                        used_pct: 100.0,
                        resets_at: Some(now + 3 * 86_400),
                        model_scope: None,
                    },
                ],
                updated_at: now,
                ..Default::default()
            },
        );
        let badge = slot_quota_badge(claude, "claude-sonnet-4-6", now).unwrap();
        assert_eq!(badge.0, "Out of quota");
        assert!(
            badge.2.contains("Resets in 3d"),
            "expected latest overlapping reset in hover, got: {}",
            badge.2
        );

        crate::router::quota::set_snapshot_for_tests(
            claude,
            QuotaSnapshot {
                windows: vec![UsageWindow {
                    label: "5h".into(),
                    used_pct: 99.0,
                    resets_at: Some(now + 3_600),
                    model_scope: None,
                }],
                updated_at: now,
                ..Default::default()
            },
        );
        let nearly = slot_quota_badge(claude, "claude-sonnet-4-6", now).unwrap();
        assert_eq!(nearly.0, "5h 99%");

        crate::router::quota::clear_snapshot_for_tests(claude);
    }
}
