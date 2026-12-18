//! Connected subscription usage indicators in the bottom status bar.
//!
//! Renders one compact concentric-ring badge per connected subscription provider
//! (Claude Code, Codex CLI, GPT Codex, Antigravity) right inside the 24 px status bar,
//! with a hover/pinned popover card showing per-window remaining quota, reset countdowns,
//! account/plan info, manual refresh, and a shortcut to Usage & quota settings.

use eframe::egui::{self, Color32, CornerRadius, Rect, RichText, Sense, Stroke};

use crate::agent::acp::cli_manage::CliAuthState;
use crate::router::quota::{self, QuotaSnapshot, UsageWindow};
use crate::settings::LlmProviderKind;
use crate::theme::*;
use crate::ui::provider_icon::{IconTone, paint_provider_icon};

use super::OxiApp;
use super::composer_helpers::{paint_arc, truncate_label};

/// Subscription providers whose live usage windows `crate::router::quota` can read.
pub(crate) const SUBSCRIPTION_PROVIDERS: [LlmProviderKind; 4] = [
    LlmProviderKind::ClaudeCodeAcp,
    LlmProviderKind::CodexAcp,
    LlmProviderKind::GptCodex,
    LlmProviderKind::AntigravityAcp,
];

/// Popup id for the subscription usage card; tests can open it directly by name.
pub(crate) const SUBSCRIPTION_CARD_ID: &str = "status_bar_subscription_popup";

/// Hover delay before opening the card (matches `chat_status::CARD_HOVER_DELAY`).
const CARD_HOVER_DELAY: f64 = 0.08;
/// Grace window after leaving the badge so the pointer can travel up into the card.
const CARD_LEAVE_GRACE: f64 = 0.30;
/// Square hit-box of one subscription ring badge inside the 24 px status bar.
const BADGE_SIDE: f32 = 20.0;

#[derive(Clone, Copy, Default)]
struct SubCardHover {
    /// Currently hover-opened provider, if any.
    hover_provider: Option<LlmProviderKind>,
    /// Currently click-pinned provider, if any.
    pinned_provider: Option<LlmProviderKind>,
    /// Suppressed after closing by click/Esc while still hovering this badge.
    suppressed: Option<LlmProviderKind>,
    /// Which badge the hover timer is currently counting for.
    pending_provider: Option<LlmProviderKind>,
    hover_since: Option<f64>,
    left_at: Option<f64>,
    /// The popup's rect last frame so hovering inside the card keeps it open.
    rect: Option<Rect>,
}

struct SubBadgeEntry {
    kind: LlmProviderKind,
    is_active: bool,
    usage_enabled: bool,
    snapshot: Option<QuotaSnapshot>,
    cooldown_left: Option<u64>,
    rings: RingPair,
    alert_dot: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct RingData {
    /// Remaining share `0.0..=1.0` (`1.0` = 100% left, `0.0` = exhausted).
    remaining_frac: f32,
    /// Used percentage `0.0..=100.0`, already zeroed if the window's reset passed.
    used_pct: f64,
    /// Exhausted or rate-limited.
    exhausted: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct RingPair {
    outer: Option<RingData>,
    inner: Option<RingData>,
}

/// Close a hover-opened subscription card (leaving click-pinned cards intact).
pub(super) fn close_hover_subscription_card(ctx: &egui::Context) {
    let state_id = egui::Id::new(SUBSCRIPTION_CARD_ID).with("hover");
    ctx.data_mut(|d| {
        if let Some(st) = d.get_temp::<SubCardHover>(state_id)
            && st.hover_provider.is_some()
        {
            let mut next = st;
            next.hover_provider = None;
            next.pending_provider = None;
            next.hover_since = None;
            next.left_at = None;
            d.insert_temp(state_id, next);
        }
    });
}

impl OxiApp {
    /// Whether subscription usage polling is enabled in settings for `kind` on the active
    /// machine (remote SSH server when viewing one, otherwise this computer).
    pub(super) fn is_subscription_usage_enabled(&self, kind: LlmProviderKind) -> bool {
        let router = &self.effective_provider_settings().router;
        match kind {
            LlmProviderKind::ClaudeCodeAcp => router.read_claude_code_usage,
            LlmProviderKind::CodexAcp => router.read_codex_cli_usage,
            LlmProviderKind::AntigravityAcp => router.read_antigravity_usage,
            LlmProviderKind::GptCodex => true,
            _ => false,
        }
    }

    /// Latest quota snapshot for `kind` on the active machine (remote SSH host when viewing
    /// one, otherwise this computer).
    pub(crate) fn active_quota_snapshot(&self, kind: LlmProviderKind) -> Option<QuotaSnapshot> {
        if let Some(host) = self.active_remote_host() {
            return self
                .remote
                .quotas
                .get(host)
                .and_then(|cache| cache.snapshots.get(&kind))
                .cloned()
                .map(|snap| quota::normalize_snapshot(kind, snap));
        }
        quota::snapshot(kind)
    }

    /// Remaining cooldown seconds for `kind` / `model` on the active machine.
    pub(crate) fn active_quota_cooldown_for(
        &self,
        kind: LlmProviderKind,
        model: &str,
    ) -> Option<u64> {
        if let Some(host) = self.active_remote_host() {
            let now = quota::now_secs();
            return self
                .remote
                .quotas
                .get(host)
                .and_then(|cache| cache.cooldowns.get(&kind))
                .and_then(|list| {
                    list.iter()
                        .filter(|(scope, until)| {
                            *until > now
                                && scope
                                    .as_deref()
                                    .is_none_or(|s| quota::scope_matches(s, model))
                        })
                        .map(|(_, until)| until - now)
                        .max()
                });
        }
        quota::cooldown_for(kind, model)
    }

    /// Whether `kind` / `model` is currently exhausted or cooling down on the active machine.
    pub(crate) fn active_quota_is_exhausted(&self, kind: LlmProviderKind, model: &str) -> bool {
        self.active_quota_cooldown_for(kind, model).is_some()
            || self
                .active_quota_snapshot(kind)
                .is_some_and(|s| s.is_exhausted_for(model, quota::now_secs()))
    }

    /// Whether a quota refresh is currently in flight for the active machine.
    pub(crate) fn active_quota_is_refreshing(&self) -> bool {
        if let Some(host) = self.active_remote_host() {
            return self
                .remote
                .quotas
                .get(host)
                .is_some_and(|cache| cache.refreshing);
        }
        quota::is_refreshing()
    }

    /// Clear a provider's cooldown on the active machine.
    pub(crate) fn active_quota_clear_cooldown(&mut self, kind: LlmProviderKind) {
        if let Some(host) = self.active_remote_host().map(str::to_string) {
            self.remote_clear_quota_cooldown(&host, kind);
        } else {
            quota::clear_cooldown(kind);
        }
    }

    /// Refresh usage limits on the active machine (remote SSH server or local).
    pub(crate) fn refresh_active_quotas(&mut self, ctx: &egui::Context, force: bool, toast: bool) {
        if let Some(host) = self.active_remote_host().map(str::to_string) {
            self.remote_refresh_quota(&host, force);
            if toast {
                crate::ui::chrome::show_toast(ctx, "Refreshing usage limits…");
            }
            return;
        }
        let settings = self.conv.settings.clone();
        let repaint = ctx.clone();
        if let Ok(rt) = crate::runtime::runtime() {
            rt.spawn(async move {
                quota::refresh(&settings, force).await;
                repaint.request_repaint();
            });
            if toast {
                crate::ui::chrome::show_toast(ctx, "Refreshing usage limits…");
            }
        }
    }

    /// Open Settings → Providers → `kind` in the scope of the active machine (remote server's
    /// Server Settings when viewing a remote host, otherwise local).
    pub(super) fn open_subscription_settings(
        &mut self,
        ctx: &egui::Context,
        kind: LlmProviderKind,
        reveal: &'static str,
    ) {
        let scope = if let Some(host) = self.active_remote_host() {
            super::servers::SettingsScope::Server(super::servers::ServerScope::remote(host))
        } else if self.conv.servers.has_remote() {
            super::servers::SettingsScope::Server(super::servers::ServerScope::Local)
        } else {
            super::servers::SettingsScope::App
        };
        self.open_settings_for(scope);
        self.conv.settings_page.tab = super::state::SettingsTab::Providers;
        self.conv.settings_page.provider_tab = kind;
        self.conv.settings_page.provider_detail_open = true;
        crate::ui::chrome::request_settings_reveal(ctx, reveal);
    }

    /// Connected subscription providers to show in the status bar for the active machine
    /// (local computer or connected remote SSH server).
    fn subscription_badge_entries(&self, ctx: &egui::Context) -> Vec<SubBadgeEntry> {
        if self.active_remote_host().is_some() && self.active_remote_settings_cache().is_none() {
            // Wait until the remote server's settings & installed provider list have loaded
            // so we never show local machine providers for a remote server.
            return Vec::new();
        }
        let settings = self.effective_provider_settings();
        let configured = self.cached_configured_providers(ctx);
        let active_config = self.effective_active_config();
        let active = active_config.provider;
        let now = quota::now_secs();
        let mut entries = Vec::new();

        for kind in SUBSCRIPTION_PROVIDERS {
            if !settings.is_provider_enabled(kind) {
                continue;
            }
            let usage_enabled = self.is_subscription_usage_enabled(kind);
            let snapshot = self.active_quota_snapshot(kind);
            let is_active = kind == active;
            let is_configured = configured.contains(&kind);

            if !is_configured && snapshot.is_none() {
                continue;
            }
            if !usage_enabled && !is_active {
                continue;
            }
            // A CLI may be installed on PATH without a signed-in subscription; hide it
            // unless it is the active chat's provider so only connected subscriptions appear.
            if usage_enabled
                && !is_active
                && snapshot.as_ref().is_some_and(is_not_signed_in_snapshot)
            {
                continue;
            }

            let model = if is_active {
                &active_config.model_id
            } else {
                &settings.provider(kind).model_id
            };
            let cooldown_left = self.active_quota_cooldown_for(kind, model);
            let rings = if usage_enabled {
                snapshot
                    .as_ref()
                    .map(|s| extract_rings(s, model, now, cooldown_left.is_some()))
                    .unwrap_or_default()
            } else {
                RingPair::default()
            };
            let alert_dot = cooldown_left.is_some()
                || (usage_enabled
                    && snapshot.as_ref().is_some_and(|s| {
                        s.is_exhausted_for(model, now)
                            || s.used_pct_for(model).is_some_and(|u| u >= 95.0)
                    }));
            entries.push(SubBadgeEntry {
                kind,
                is_active,
                usage_enabled,
                snapshot,
                cooldown_left,
                rings,
                alert_dot,
            });
        }
        entries
    }

    /// Render compact concentric-ring badges for all connected subscriptions in the status bar,
    /// plus a shared hover/click detail card. Returns `true` when at least one badge was drawn.
    pub(super) fn render_subscription_badges(&mut self, ui: &mut egui::Ui) -> bool {
        let entries = self.subscription_badge_entries(ui.ctx());
        if entries.is_empty() {
            return false;
        }
        if entries.iter().any(|e| e.usage_enabled) {
            self.maybe_refresh_quota_in_background(ui.ctx());
        }

        let ctx = ui.ctx().clone();
        let popup_id = egui::Id::new(SUBSCRIPTION_CARD_ID);
        let state_id = popup_id.with("hover");
        let mut st: SubCardHover = ctx.data(|d| d.get_temp(state_id)).unwrap_or_default();

        // Sync with egui's popup memory if another caller (e.g. a test) opened the popup directly.
        if !egui::Popup::is_id_open(&ctx, popup_id) && st.pinned_provider.is_some() {
            st.pinned_provider = None;
        } else if egui::Popup::is_id_open(&ctx, popup_id) && st.pinned_provider.is_none() {
            st.pinned_provider = entries
                .iter()
                .find(|e| e.is_active)
                .or_else(|| entries.first())
                .map(|e| e.kind);
        }

        let displayed_before = st.pinned_provider.or(st.hover_provider);

        let mut hovered_kind: Option<LlmProviderKind> = None;
        let mut clicked_kind: Option<LlmProviderKind> = None;
        let mut badge_rects: Vec<(LlmProviderKind, Rect)> = Vec::with_capacity(entries.len());

        super::chat_status::status_sep(ui);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for entry in &entries {
                let card_for_this = displayed_before == Some(entry.kind);
                let resp = paint_subscription_badge(ui, entry, card_for_this);
                badge_rects.push((entry.kind, resp.rect));
                if resp.hovered() {
                    hovered_kind = Some(entry.kind);
                }
                if resp.clicked() {
                    clicked_kind = Some(entry.kind);
                }
            }
        });

        let now_t = ctx.input(|i| i.time);
        let over_card = displayed_before.is_some()
            && st
                .rect
                .zip(ctx.pointer_hover_pos())
                .is_some_and(|(r, p)| r.expand(4.0).contains(p));

        if let Some(kind) = clicked_kind {
            if st.pinned_provider == Some(kind) {
                st.pinned_provider = None;
                st.hover_provider = None;
                st.suppressed = Some(kind);
            } else {
                st.pinned_provider = Some(kind);
                st.hover_provider = None;
                st.suppressed = None;
            }
        } else if ctx.input(|i| i.pointer.any_click()) {
            if over_card {
                if let Some(kind) = st.hover_provider {
                    st.pinned_provider = Some(kind);
                    st.hover_provider = None;
                }
            } else if hovered_kind.is_none() {
                st.pinned_provider = None;
                st.hover_provider = None;
            }
        }

        if (st.pinned_provider.is_some() || st.hover_provider.is_some())
            && ctx.input(|i| i.key_pressed(egui::Key::Escape))
        {
            st.pinned_provider = None;
            st.hover_provider = None;
            st.suppressed = hovered_kind;
        }

        if let Some(kind) = hovered_kind {
            super::chat_status::close_hover_context_card(&ctx);
            st.left_at = None;
            if st.suppressed != Some(kind) {
                st.suppressed = None;
            }
            if st.pinned_provider.is_some() {
                // Keep the pinned card until clicked elsewhere or another badge is clicked.
            } else if st.hover_provider.is_some() {
                // Already open on hover: switch immediately when sliding across badges.
                st.hover_provider = Some(kind);
                st.pending_provider = None;
                st.hover_since = None;
            } else if st.suppressed != Some(kind) {
                if st.pending_provider != Some(kind) {
                    st.pending_provider = Some(kind);
                    st.hover_since = Some(now_t);
                }
                let since = st.hover_since.unwrap_or(now_t);
                let wait = CARD_HOVER_DELAY - (now_t - since);
                if wait <= 0.0 {
                    st.hover_provider = Some(kind);
                    st.pending_provider = None;
                    st.hover_since = None;
                } else {
                    ctx.request_repaint_after_secs(wait as f32);
                }
            }
        } else {
            st.pending_provider = None;
            st.hover_since = None;
            st.suppressed = None;
            if st.hover_provider.is_some() && st.pinned_provider.is_none() {
                if over_card {
                    st.left_at = None;
                } else {
                    let left = *st.left_at.get_or_insert(now_t);
                    let wait = CARD_LEAVE_GRACE - (now_t - left);
                    if wait <= 0.0 {
                        st.hover_provider = None;
                        st.left_at = None;
                    } else {
                        ctx.request_repaint_after_secs(wait as f32);
                    }
                }
            }
        }

        // Drop stale provider state if that provider disappeared from the bar.
        if st
            .pinned_provider
            .is_some_and(|k| !entries.iter().any(|e| e.kind == k))
        {
            st.pinned_provider = None;
        }
        if st
            .hover_provider
            .is_some_and(|k| !entries.iter().any(|e| e.kind == k))
        {
            st.hover_provider = None;
        }

        let pinned = st.pinned_provider.is_some();
        let was_pinned = egui::Popup::is_id_open(&ctx, popup_id);
        if pinned && !was_pinned {
            egui::Popup::open_id(&ctx, popup_id);
        } else if !pinned && was_pinned {
            egui::Popup::close_id(&ctx, popup_id);
        }

        let target_kind = st.pinned_provider.or(st.hover_provider);
        let mut do_refresh = false;
        let mut open_usage_settings = false;
        let mut open_provider_settings: Option<LlmProviderKind> = None;
        let mut clear_cooldown: Option<LlmProviderKind> = None;

        let is_refreshing = self.active_quota_is_refreshing();
        if let Some(kind) = target_kind
            && let Some(entry) = entries.iter().find(|e| e.kind == kind)
            && let Some((_, anchor)) = badge_rects.iter().find(|(k, _)| *k == kind)
        {
            let account_hint = self.subscription_account_hint(kind, entry.snapshot.as_ref());
            let popup = egui::Popup::new(popup_id, ctx.clone(), *anchor, ui.layer_id())
                .align(egui::RectAlign::TOP_START)
                .gap(6.0)
                .close_behavior(egui::PopupCloseBehavior::IgnoreClicks);
            let popup = if pinned {
                popup.open_memory(None)
            } else {
                popup.open(true)
            };
            let shown = popup.show(|ui| {
                ui.set_min_width(244.0);
                ui.set_max_width(284.0);
                render_subscription_card(
                    ui,
                    entry,
                    account_hint.as_deref(),
                    is_refreshing,
                    &mut do_refresh,
                    &mut open_usage_settings,
                    &mut open_provider_settings,
                    &mut clear_cooldown,
                );
            });
            st.rect = shown.map(|r| r.response.rect);
        } else {
            st.rect = None;
        }

        if open_usage_settings || open_provider_settings.is_some() {
            egui::Popup::close_id(&ctx, popup_id);
            st.pinned_provider = None;
            st.hover_provider = None;
            st.rect = None;
        }
        ctx.data_mut(|d| d.insert_temp(state_id, st));

        if let Some(kind) = clear_cooldown {
            self.active_quota_clear_cooldown(kind);
        }
        if do_refresh {
            self.refresh_active_quotas(&ctx, true, true);
        }
        if let Some(kind) = open_provider_settings {
            self.open_subscription_settings(&ctx, kind, "Read subscription usage");
        } else if open_usage_settings {
            self.open_subscription_settings(&ctx, LlmProviderKind::Router, "Usage & quota");
        }

        true
    }

    /// Account email or plan badge to display next to the provider name in the hover card.
    fn subscription_account_hint(
        &self,
        kind: LlmProviderKind,
        snapshot: Option<&QuotaSnapshot>,
    ) -> Option<String> {
        let probe = if let Some(host) = self.active_remote_host() {
            self.remote
                .settings
                .get(host)
                .and_then(|cache| cache.cli_probes.get(&kind))
        } else {
            self.conv.settings_page.cli_agents.probes.get(&kind)
        };
        if let Some(info) = probe
            && let CliAuthState::SignedIn { detail, short } = &info.auth
        {
            let primary = detail
                .split('·')
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if let Some(text) = primary {
                return Some(truncate_label(text, 22));
            }
            if !short.trim().is_empty() {
                return Some(truncate_label(short.trim(), 22));
            }
        }
        snapshot
            .and_then(|s| s.plan.as_deref())
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(format_plan_name)
    }
}

/// Paint one 20×20 circular concentric-ring provider badge in the status bar.
fn paint_subscription_badge(
    ui: &mut egui::Ui,
    entry: &SubBadgeEntry,
    card_open: bool,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(BADGE_SIDE, ui.available_height().max(BADGE_SIDE)),
        Sense::click(),
    );
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let name = subscription_display_name(entry.kind);
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            ui.is_enabled(),
            format!("{name} subscription usage"),
        )
    });

    let pill = Rect::from_center_size(rect.center(), egui::vec2(BADGE_SIDE, BADGE_SIDE));
    let radius = CornerRadius::same(10);
    let hovered = ui.is_enabled() && (resp.hovered() || resp.has_focus());
    if card_open || entry.is_active {
        ui.painter().rect_filled(pill, radius, c_row_active());
    } else if hovered {
        ui.painter().rect_filled(pill, radius, c_row_hover());
    }
    crate::ui::chrome::keyboard_focus_ring(ui, &resp, radius);

    let center = rect.center();
    let track = ring_track_color();
    let (outer_brand, inner_brand) = provider_ring_colors(entry.kind);

    match (entry.rings.outer, entry.rings.inner) {
        (Some(outer), Some(inner)) => {
            // Dual concentric rings: outer = weekly/secondary, inner = session/primary.
            let outer_r = 8.1;
            let inner_r = 5.8;
            ui.painter()
                .circle_stroke(center, outer_r, Stroke::new(1.45, track));
            paint_arc(
                ui,
                center,
                outer_r,
                -std::f32::consts::FRAC_PI_2,
                std::f32::consts::TAU * outer.remaining_frac,
                Stroke::new(1.45, ring_color(outer, outer_brand)),
            );
            ui.painter()
                .circle_stroke(center, inner_r, Stroke::new(1.3, track));
            paint_arc(
                ui,
                center,
                inner_r,
                -std::f32::consts::FRAC_PI_2,
                std::f32::consts::TAU * inner.remaining_frac,
                Stroke::new(1.3, ring_color(inner, inner_brand)),
            );
            let icon_rect = Rect::from_center_size(center, egui::vec2(7.6, 7.6));
            paint_provider_icon(
                ui.ctx(),
                ui.painter(),
                icon_rect,
                entry.kind,
                IconTone::Active,
            );
        }
        (Some(outer), None) => {
            // Single outer ring with a slightly larger center icon.
            let outer_r = 8.1;
            ui.painter()
                .circle_stroke(center, outer_r, Stroke::new(1.65, track));
            paint_arc(
                ui,
                center,
                outer_r,
                -std::f32::consts::FRAC_PI_2,
                std::f32::consts::TAU * outer.remaining_frac,
                Stroke::new(1.65, ring_color(outer, outer_brand)),
            );
            let icon_rect = Rect::from_center_size(center, egui::vec2(10.0, 10.0));
            paint_provider_icon(
                ui.ctx(),
                ui.painter(),
                icon_rect,
                entry.kind,
                IconTone::Active,
            );
        }
        (None, _) => {
            // Loading, usage off, or no windows reported yet.
            let outer_r = 8.1;
            let stroke_color = if entry.alert_dot { c_error_fg() } else { track };
            ui.painter()
                .circle_stroke(center, outer_r, Stroke::new(1.35, stroke_color));
            let tone = if !entry.usage_enabled {
                IconTone::Muted
            } else {
                IconTone::Subtle
            };
            let icon_rect = Rect::from_center_size(center, egui::vec2(10.0, 10.0));
            paint_provider_icon(ui.ctx(), ui.painter(), icon_rect, entry.kind, tone);
        }
    }

    if entry.alert_dot {
        let dot_pos = egui::pos2(center.x + 6.2, center.y - 6.2);
        ui.painter().circle_filled(dot_pos, 2.0, c_error_fg());
    }

    resp
}

/// Render the subscription usage popover card for `entry`.
#[allow(clippy::too_many_arguments)]
fn render_subscription_card(
    ui: &mut egui::Ui,
    entry: &SubBadgeEntry,
    account_hint: Option<&str>,
    is_refreshing: bool,
    do_refresh: &mut bool,
    open_usage_settings: &mut bool,
    open_provider_settings: &mut Option<LlmProviderKind>,
    clear_cooldown: &mut Option<LlmProviderKind>,
) {
    let now = quota::now_secs();
    let name = subscription_display_name(entry.kind);

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;

        // Header: icon + provider name + account/plan hint + Refresh & Settings icons.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let (icon_rect, _) = ui.allocate_exact_size(egui::vec2(15.0, 15.0), Sense::hover());
            paint_provider_icon(
                ui.ctx(),
                ui.painter(),
                icon_rect,
                entry.kind,
                if entry.usage_enabled {
                    IconTone::Active
                } else {
                    IconTone::Muted
                },
            );
            ui.label(strong_rich(name, FS_SMALL, c_text_strong()));
            if let Some(hint) = account_hint {
                ui.add(
                    egui::Label::new(RichText::new(hint).size(FS_TINY).color(c_text_muted()))
                        .truncate(),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if crate::ui::chrome::icon_button_inline(ui, ICON_SLIDERS, 11.5, c_text_muted())
                    .on_hover_text("Open Usage & quota settings")
                    .clicked()
                {
                    if entry.usage_enabled {
                        *open_usage_settings = true;
                    } else {
                        *open_provider_settings = Some(entry.kind);
                    }
                }
                if entry.usage_enabled {
                    if is_refreshing {
                        ui.add_space(2.0);
                        crate::theme::small_spinner(ui);
                    } else if crate::ui::chrome::icon_button_inline(
                        ui,
                        ICON_REFRESH,
                        11.5,
                        c_text_muted(),
                    )
                    .on_hover_text("Refresh usage limits now")
                    .clicked()
                    {
                        *do_refresh = true;
                    }
                }
            });
        });

        ui.add_space(2.0);

        if let Some(left_secs) = entry.cooldown_left {
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "Cooling down · {}",
                        crate::router::decide::short_duration(left_secs)
                    ))
                    .size(FS_TINY)
                    .color(c_warning_fg()),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::ui::chrome::mini_button(ui, "Clear").clicked() {
                        *clear_cooldown = Some(entry.kind);
                    }
                });
            });
        }

        if !entry.usage_enabled {
            ui.add(
                egui::Label::new(
                    RichText::new("Subscription usage reading is off for this provider.")
                        .size(FS_TINY)
                        .color(c_text_muted()),
                )
                .wrap(),
            );
            ui.add_space(2.0);
            if crate::ui::chrome::ghost_button(ui, "Enable in Settings", false).clicked() {
                *open_provider_settings = Some(entry.kind);
            }
            return;
        }

        let Some(snap) = &entry.snapshot else {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                crate::theme::small_spinner(ui);
                ui.label(
                    RichText::new("Reading subscription usage…")
                        .size(FS_TINY)
                        .color(c_text_muted()),
                );
            });
            return;
        };

        if snap.unexplained_limit() {
            ui.label(
                RichText::new("Usage limit reached")
                    .size(FS_TINY)
                    .color(c_error_fg()),
            );
        }
        if snap.windows.is_empty() && snap.credits_left.is_none() {
            if let Some(err) = &snap.error {
                ui.add(
                    egui::Label::new(RichText::new(err).size(FS_TINY).color(c_error_fg())).wrap(),
                );
            } else {
                ui.label(
                    RichText::new("No usage windows reported yet.")
                        .size(FS_TINY)
                        .color(c_text_muted()),
                );
            }
        } else {
            for (idx, window) in snap.windows.iter().enumerate() {
                let used = window_used_pct(window, now);
                let left = (100.0 - used).clamp(0.0, 100.0);
                let is_limit = used >= 100.0;
                let bar_color = bar_fill_color(left, is_limit, window, idx);
                let pct_color = if is_limit || left <= 10.0 {
                    c_error_fg()
                } else if left <= 25.0 {
                    c_warning_fg()
                } else {
                    c_text_strong()
                };
                let label = friendly_window_label(&window.label);
                let reset_text = window.resets_at.filter(|&r| r > now).map(|r| {
                    format!(
                        "Resets in {}",
                        crate::router::decide::short_duration(r - now)
                    )
                });

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    ui.label(strong_rich(format!("{left:.0}%"), FS_SMALL, pct_color));
                    ui.label(RichText::new(&label).size(FS_TINY).color(c_text_muted()));
                    if let Some(reset) = reset_text {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(reset).size(FS_TINY).color(c_text_faint()));
                        });
                    }
                });
                ui.add_space(-1.0);
                usage_bar(ui, (left / 100.0) as f32, bar_color);
                if idx + 1 < snap.windows.len() {
                    ui.add_space(4.0);
                }
            }
        }

        if let Some(credits) = snap.credits_left {
            ui.add_space(2.0);
            ui.label(
                RichText::new(format!("${credits:.2} credits left"))
                    .size(FS_TINY)
                    .color(c_text_muted()),
            );
        }

        if !snap.windows.is_empty()
            && let Some(err) = &snap.error
        {
            ui.add_space(2.0);
            ui.add(
                egui::Label::new(
                    RichText::new(format!("Last check failed: {err}"))
                        .size(FS_TINY)
                        .color(c_error_fg()),
                )
                .wrap(),
            );
        }

        if snap.updated_at > 0 || entry.is_active {
            ui.add_space(3.0);
            crate::ui::chrome::hairline(ui);
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                if snap.updated_at > 0 {
                    let age = now.saturating_sub(snap.updated_at);
                    let updated = if age < 60 {
                        "Updated just now".to_string()
                    } else {
                        format!("Updated {} ago", crate::router::decide::short_duration(age))
                    };
                    ui.label(RichText::new(updated).size(FS_TINY).color(c_text_faint()));
                }
                if entry.is_active {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new("Active chat").size(FS_TINY).color(c_accent()));
                    });
                }
            });
        }
    });
}

fn usage_bar(ui: &mut egui::Ui, remaining_frac: f32, color: Color32) {
    let frac = remaining_frac.clamp(0.0, 1.0);
    let (bar_rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 4.5), Sense::hover());
    let r = CornerRadius::same(2);
    ui.painter().rect_filled(bar_rect, r, c_border_subtle());
    if frac > 0.0 {
        let w = (bar_rect.width() * frac).max(3.0);
        ui.painter().rect_filled(
            Rect::from_min_size(bar_rect.min, egui::vec2(w, bar_rect.height())),
            r,
            color,
        );
    }
}

fn subscription_display_name(kind: LlmProviderKind) -> &'static str {
    match kind {
        LlmProviderKind::ClaudeCodeAcp => "Claude Code",
        LlmProviderKind::CodexAcp => "Codex",
        LlmProviderKind::GptCodex => "GPT Codex",
        LlmProviderKind::AntigravityAcp => "Antigravity",
        other => other.label(),
    }
}

fn format_plan_name(plan: &str) -> String {
    let mut chars = plan.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

fn window_used_pct(window: &UsageWindow, now: u64) -> f64 {
    match window.resets_at {
        Some(reset) if reset <= now => 0.0,
        _ => window.used_pct.clamp(0.0, 100.0),
    }
}

fn is_not_signed_in_snapshot(snap: &QuotaSnapshot) -> bool {
    if !snap.windows.is_empty() || snap.credits_left.is_some() {
        return false;
    }
    snap.error.as_deref().is_some_and(|err| {
        let lower = err.to_ascii_lowercase();
        lower.contains("not signed in")
            || lower.contains("not logged in")
            || lower.contains("unauthenticated")
    })
}

fn is_short_window(label: &str) -> bool {
    let lower = label.trim().to_ascii_lowercase();
    lower == "5h"
        || lower.ends_with(" 5h")
        || lower.contains("session")
        || (lower.ends_with('h') && !lower.contains('d'))
        || lower.ends_with('m')
}

fn is_long_window(label: &str) -> bool {
    let lower = label.trim().to_ascii_lowercase();
    lower == "7d"
        || lower.ends_with(" 7d")
        || lower.contains("week")
        || lower.ends_with('d')
        || lower.contains("7d ")
}

/// Map a snapshot's windows onto `(outer, inner)` rings:
/// - `outer` = weekly / longer window (or the tightest window when single-tier)
/// - `inner` = session / shorter window (when a distinct shorter window exists, or second pool)
fn extract_rings(snap: &QuotaSnapshot, model: &str, now: u64, cooling_down: bool) -> RingPair {
    if snap.windows.is_empty() {
        return RingPair::default();
    }
    let pool: Vec<_> = snap
        .windows
        .iter()
        .filter(|w| w.applies_to(model))
        .collect();

    let make_ring = |w: &UsageWindow| -> RingData {
        let used = window_used_pct(w, now);
        let remaining = ((100.0 - used) / 100.0).clamp(0.0, 1.0) as f32;
        let exhausted = cooling_down || snap.unexplained_limit() || used >= 90.0;
        RingData {
            remaining_frac: remaining,
            used_pct: used,
            exhausted,
        }
    };

    let pick_tightest = |pred: fn(&str) -> bool| -> Option<&UsageWindow> {
        pool.iter()
            .copied()
            .filter(|w| pred(&w.label))
            .max_by(|a, b| {
                window_used_pct(a, now)
                    .partial_cmp(&window_used_pct(b, now))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    };

    let short = pick_tightest(is_short_window);
    let long = pick_tightest(is_long_window);

    match (long, short) {
        (Some(l), Some(s)) if !std::ptr::eq(l, s) => RingPair {
            outer: Some(make_ring(l)),
            inner: Some(make_ring(s)),
        },
        (Some(l), _) => RingPair {
            outer: Some(make_ring(l)),
            inner: None,
        },
        (None, Some(s)) => RingPair {
            outer: Some(make_ring(s)),
            inner: None,
        },
        (None, None) => {
            if pool.len() >= 2 {
                RingPair {
                    outer: Some(make_ring(pool[0])),
                    inner: Some(make_ring(pool[1])),
                }
            } else {
                RingPair {
                    outer: pool.first().map(|w| make_ring(w)),
                    inner: None,
                }
            }
        }
    }
}

fn friendly_window_label(raw: &str) -> String {
    let trimmed = raw.trim();
    match trimmed {
        "5h" => "Session left".to_string(),
        "7d" => "Weekly left".to_string(),
        "7d Opus" => "Opus weekly left".to_string(),
        "7d Sonnet" => "Sonnet weekly left".to_string(),
        _ => {
            if let Some(prefix) = trimmed.strip_suffix(" 5h") {
                format!("{prefix} session left")
            } else if let Some(prefix) = trimmed.strip_suffix(" 7d") {
                format!("{prefix} weekly left")
            } else if trimmed.is_empty() {
                "Quota left".to_string()
            } else {
                format!("{trimmed} left")
            }
        }
    }
}

fn bar_fill_color(left_pct: f64, limit_reached: bool, window: &UsageWindow, idx: usize) -> Color32 {
    if limit_reached || left_pct <= 10.0 {
        c_error_fg()
    } else if left_pct <= 25.0 {
        c_warning_fg()
    } else if is_short_window(&window.label) || (idx == 0 && !is_long_window(&window.label)) {
        c_success()
    } else {
        c_accent()
    }
}

fn ring_track_color() -> Color32 {
    let b = c_border_subtle();
    if active_palette().dark_base {
        Color32::from_rgba_unmultiplied(
            b.r().saturating_add(22),
            b.g().saturating_add(22),
            b.b().saturating_add(26),
            160,
        )
    } else {
        Color32::from_rgba_unmultiplied(b.r(), b.g(), b.b(), 180)
    }
}

/// `(outer_ring, inner_ring)` brand accent colors tuned for dark and light themes.
fn provider_ring_colors(kind: LlmProviderKind) -> (Color32, Color32) {
    let dark = active_palette().dark_base;
    match kind {
        LlmProviderKind::ClaudeCodeAcp => {
            if dark {
                (
                    Color32::from_rgb(217, 119, 87),
                    Color32::from_rgb(238, 154, 120),
                )
            } else {
                (
                    Color32::from_rgb(194, 88, 54),
                    Color32::from_rgb(217, 119, 87),
                )
            }
        }
        LlmProviderKind::CodexAcp => {
            if dark {
                (
                    Color32::from_rgb(165, 148, 255),
                    Color32::from_rgb(122, 162, 255),
                )
            } else {
                (
                    Color32::from_rgb(109, 90, 224),
                    Color32::from_rgb(76, 118, 230),
                )
            }
        }
        LlmProviderKind::GptCodex => {
            if dark {
                (
                    Color32::from_rgb(16, 185, 129),
                    Color32::from_rgb(52, 211, 153),
                )
            } else {
                (
                    Color32::from_rgb(13, 148, 114),
                    Color32::from_rgb(16, 163, 127),
                )
            }
        }
        LlmProviderKind::AntigravityAcp => {
            if dark {
                (
                    Color32::from_rgb(52, 211, 153),
                    Color32::from_rgb(96, 165, 250),
                )
            } else {
                (
                    Color32::from_rgb(22, 163, 74),
                    Color32::from_rgb(37, 99, 235),
                )
            }
        }
        _ => (c_accent(), c_success()),
    }
}

fn ring_color(ring: RingData, healthy: Color32) -> Color32 {
    if ring.exhausted || ring.used_pct >= 90.0 {
        c_error_fg()
    } else if ring.used_pct >= 75.0 {
        c_warning_fg()
    } else {
        healthy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(
        label: &str,
        used_pct: f64,
        resets_at: Option<u64>,
        scope: Option<&str>,
    ) -> UsageWindow {
        UsageWindow {
            label: label.to_string(),
            used_pct,
            resets_at,
            model_scope: scope.map(str::to_string),
        }
    }

    #[test]
    fn extract_rings_maps_weekly_outer_and_session_inner() {
        let now = 1_000;
        let snap = QuotaSnapshot {
            windows: vec![
                window("5h", 21.0, Some(now + 4_800), None),
                window("7d", 11.0, Some(now + 17_400), None),
                window("7d Opus", 80.0, Some(now + 17_400), Some("opus")),
            ],
            updated_at: now,
            ..Default::default()
        };
        let rings = extract_rings(&snap, "sonnet", now, false);
        let outer = rings.outer.expect("outer ring");
        let inner = rings.inner.expect("inner ring");
        // Unscoped 7d (11% used -> 89% left) wins over scoped 7d Opus for the outer ring.
        assert!((outer.remaining_frac - 0.89).abs() < 0.001);
        assert!((inner.remaining_frac - 0.79).abs() < 0.001);
        assert!(!outer.exhausted && !inner.exhausted);
    }

    #[test]
    fn extract_rings_zeros_expired_windows() {
        let now = 5_000;
        let snap = QuotaSnapshot {
            windows: vec![
                window("5h", 100.0, Some(now - 10), None),
                window("7d", 40.0, Some(now + 3_600), None),
            ],
            limit_reached: true,
            updated_at: now - 100,
            ..Default::default()
        };
        let rings = extract_rings(&snap, "sonnet", now, false);
        assert!(!rings.outer.unwrap().exhausted && !rings.inner.unwrap().exhausted);
        assert!((rings.inner.unwrap().remaining_frac - 1.0).abs() < 0.001);
        assert!((rings.outer.unwrap().remaining_frac - 0.60).abs() < 0.001);
    }

    #[test]
    fn extract_rings_handles_model_pool_windows() {
        let now = 2_000;
        let snap = QuotaSnapshot {
            windows: vec![
                window("Gemini 5h", 30.0, Some(now + 3_600), Some("gemini")),
                window("Gemini 7d", 10.0, Some(now + 86_400), Some("gemini")),
                window("Claude/GPT 5h", 60.0, Some(now + 3_600), Some("claude|gpt")),
            ],
            updated_at: now,
            ..Default::default()
        };
        let rings = extract_rings(&snap, "default", now, false);
        // Default uses Gemini only. A GPT model uses the shared Claude/GPT pool.
        let gpt = extract_rings(&snap, "gpt-5", now, false);
        assert!((gpt.outer.unwrap().remaining_frac - 0.40).abs() < 0.001);
        assert!(gpt.inner.is_none());
        assert!((rings.inner.unwrap().remaining_frac - 0.70).abs() < 0.001);
        assert!((rings.outer.unwrap().remaining_frac - 0.90).abs() < 0.001);
    }

    #[test]
    fn friendly_labels_format_session_weekly_and_pools() {
        assert_eq!(friendly_window_label("5h"), "Session left");
        assert_eq!(friendly_window_label("7d"), "Weekly left");
        assert_eq!(friendly_window_label("7d Opus"), "Opus weekly left");
        assert_eq!(friendly_window_label("7d Sonnet"), "Sonnet weekly left");
        assert_eq!(friendly_window_label("Gemini 5h"), "Gemini session left");
        assert_eq!(friendly_window_label("Gemini 7d"), "Gemini weekly left");
        assert_eq!(friendly_window_label("Gemini"), "Gemini left");
    }

    #[test]
    fn not_signed_in_errors_are_detected_only_when_empty() {
        let mut snap = QuotaSnapshot {
            error: Some("Codex CLI is not signed in (no ~/.codex/auth.json)".into()),
            ..Default::default()
        };
        assert!(is_not_signed_in_snapshot(&snap));
        snap.windows.push(window("5h", 10.0, None, None));
        assert!(!is_not_signed_in_snapshot(&snap));
    }

    #[test]
    fn remote_subscription_badges_only_show_providers_installed_on_remote_host() {
        use super::super::remote::{RemoteQuotaCache, RemoteSettingsCache, RemoteSettingsStatus};
        use super::super::servers::ServerScope;
        use serde_json::json;

        let _guard = crate::router::quota::TEST_LOCK.blocking_lock();
        let now = quota::now_secs();

        // Populate local quota snapshots for all three subscription CLIs to ensure none leak
        // into the remote host's status bar.
        quota::set_snapshot_for_tests(
            LlmProviderKind::ClaudeCodeAcp,
            QuotaSnapshot {
                windows: vec![window("5h", 90.0, Some(now + 3_600), None)],
                updated_at: now,
                ..Default::default()
            },
        );
        quota::set_snapshot_for_tests(
            LlmProviderKind::AntigravityAcp,
            QuotaSnapshot {
                windows: vec![window("Gemini 5h", 50.0, Some(now + 3_600), Some("gemini"))],
                updated_at: now,
                ..Default::default()
            },
        );

        let ctx = egui::Context::default();
        let mut app = OxiApp::new();
        app.conn.no_session = true;
        app.conv.no_workspace = true;
        app.conv.settings = crate::settings::AppSettings::default();
        app.conv.settings.active_provider = LlmProviderKind::ClaudeCodeAcp;
        app.conv.servers.active = ServerScope::remote("devbox");

        // Before remote settings arrive, nothing is shown (local providers must not flash).
        assert!(app.subscription_badge_entries(&ctx).is_empty());

        // Remote server has ONLY Claude Code and Codex installed (not Antigravity or GPT Codex).
        let remote_settings = crate::settings::AppSettings::default();
        app.remote.settings.insert(
            "devbox".into(),
            RemoteSettingsCache {
                status: RemoteSettingsStatus::Ready,
                current: remote_settings.clone(),
                original: remote_settings,
                meta: json!({
                    "providers": [
                        { "id": "claudecodeacp", "configured": true },
                        { "id": "codexacp", "configured": true },
                        { "id": "antigravityacp", "configured": false },
                        { "id": "gptcodex", "configured": false },
                    ]
                }),
                stale: false,
                saving: false,
                fetching: false,
                cli_probes: std::collections::HashMap::new(),
                cli_probing: false,
                cli_checked_at: None,
                cli_unsupported: false,
            },
        );

        let mut remote_quota = RemoteQuotaCache::default();
        remote_quota.snapshots.insert(
            LlmProviderKind::ClaudeCodeAcp,
            QuotaSnapshot {
                windows: vec![window("5h", 25.0, Some(now + 3_600), None)],
                plan: Some("max".into()),
                updated_at: now,
                ..Default::default()
            },
        );
        remote_quota.snapshots.insert(
            LlmProviderKind::CodexAcp,
            QuotaSnapshot {
                windows: vec![window("5h", 40.0, Some(now + 3_600), None)],
                plan: Some("pro".into()),
                updated_at: now,
                ..Default::default()
            },
        );
        remote_quota
            .cooldowns
            .insert(LlmProviderKind::CodexAcp, vec![(None, now + 180)]);
        app.remote.quotas.insert("devbox".into(), remote_quota);

        let entries = app.subscription_badge_entries(&ctx);
        let kinds: Vec<_> = entries.iter().map(|e| e.kind).collect();
        assert_eq!(
            kinds,
            vec![LlmProviderKind::ClaudeCodeAcp, LlmProviderKind::CodexAcp]
        );
        // Uses remote snapshot (25% used -> 75% remaining), NOT local (90% used).
        let claude_outer = entries[0].rings.outer.expect("claude ring");
        assert!((claude_outer.remaining_frac - 0.75).abs() < 0.01);
        // Picks up remote cooldown on Codex.
        assert!(entries[1].cooldown_left.is_some());
        assert!(entries[1].alert_dot);

        // If Codex on the remote server is installed but not signed in (and not active), hide it.
        app.remote
            .quotas
            .get_mut("devbox")
            .unwrap()
            .snapshots
            .insert(
                LlmProviderKind::CodexAcp,
                QuotaSnapshot {
                    error: Some("Codex CLI is not signed in".into()),
                    ..Default::default()
                },
            );
        let entries = app.subscription_badge_entries(&ctx);
        let kinds: Vec<_> = entries.iter().map(|e| e.kind).collect();
        assert_eq!(kinds, vec![LlmProviderKind::ClaudeCodeAcp]);

        // Disabling usage reading on the remote server hides non-active providers even if local
        // has usage reading on.
        app.conv.settings.active_provider = LlmProviderKind::OpenAi;
        app.remote
            .settings
            .get_mut("devbox")
            .unwrap()
            .current
            .router
            .read_claude_code_usage = false;
        assert!(app.subscription_badge_entries(&ctx).is_empty());

        for kind in SUBSCRIPTION_PROVIDERS {
            quota::clear_snapshot_for_tests(kind);
        }
    }

    #[test]
    #[ignore = "UI review artifact; run with --ignored"]
    fn render_subscription_status_bar_review() {
        let _guard = crate::router::quota::TEST_LOCK.blocking_lock();
        crate::secrets::use_mock_store();
        let now = quota::now_secs();
        quota::set_snapshot_for_tests(
            LlmProviderKind::ClaudeCodeAcp,
            QuotaSnapshot {
                windows: vec![
                    window("5h", 21.0, Some(now + 4_800), None),
                    window("7d", 11.0, Some(now + 17_400), None),
                ],
                plan: Some("max".into()),
                source: "Claude usage (Claude Code CLI)".into(),
                updated_at: now.saturating_sub(90),
                ..Default::default()
            },
        );
        quota::set_snapshot_for_tests(
            LlmProviderKind::CodexAcp,
            QuotaSnapshot {
                windows: vec![
                    window("5h", 96.0, Some(now + 2_100), None),
                    window("7d", 42.0, Some(now + 180_000), None),
                ],
                plan: Some("pro".into()),
                source: "ChatGPT usage (Codex CLI login)".into(),
                updated_at: now.saturating_sub(120),
                ..Default::default()
            },
        );
        quota::set_snapshot_for_tests(
            LlmProviderKind::AntigravityAcp,
            QuotaSnapshot {
                windows: vec![
                    window("Gemini 5h", 18.0, Some(now + 7_200), Some("gemini")),
                    window("Gemini 7d", 8.0, Some(now + 432_000), Some("gemini")),
                ],
                plan: Some("pro".into()),
                source: "Antigravity usage (agy CLI)".into(),
                updated_at: now.saturating_sub(30),
                ..Default::default()
            },
        );

        for theme_id in ["dark", "light"] {
            let mut app = OxiApp::new();
            app.conn.no_session = true;
            app.conv.settings = crate::settings::AppSettings::default();
            app.conv.settings.active_provider = LlmProviderKind::ClaudeCodeAcp;
            let mut setup_done = false;
            let mut harness = egui_kittest::Harness::builder()
                .with_size(egui::vec2(780.0, 260.0))
                .with_pixels_per_point(2.0)
                .wgpu()
                .build_ui(move |ui| {
                    if !setup_done {
                        crate::theme::apply_theme(ui.ctx(), theme_id);
                        egui_extras::install_image_loaders(ui.ctx());
                        egui::Popup::open_id(ui.ctx(), egui::Id::new(SUBSCRIPTION_CARD_ID));
                        setup_done = true;
                        return;
                    }
                    app.render_status_bar(ui);
                    egui::CentralPanel::default()
                        .frame(egui::Frame::new().fill(c_bg_main()))
                        .show(ui, |_ui| {});
                });
            harness.run_steps(4);
            harness
                .render()
                .unwrap()
                .save(format!("/tmp/oxi-sub-status-{theme_id}.png"))
                .unwrap();
        }

        for kind in SUBSCRIPTION_PROVIDERS {
            quota::clear_snapshot_for_tests(kind);
        }
    }
}
