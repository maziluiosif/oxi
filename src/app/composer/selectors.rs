//! The composer's pickers, left to right:
//!
//! - **Model**: one button for provider and model (see [`crate::ui::model_picker`]); under the
//!   Router it picks the strategy, under the Orchestrator the lead agent.
//! - **Thinking**: a brain glyph and the level, with the agent's fast mode as a "Speed" section.
//! - **Permissions**: a lock glyph and the level (Supervised / Auto-accept edits / Auto / Full
//!   access), from the agent's mode option or, for oxi's own agent, the approval settings.
//!
//! Glyphs say what each control is, so "Auto" can't be read as either of them. Any other option
//! an ACP agent advertises still gets its own dropdown or switch, as it lists it.

use std::sync::Arc;

use eframe::egui::{Id, Ui};
use serde_json::{Value, json};

use crate::agent::acp::config_options::{self, AcpConfigKind, AcpConfigOption};
use crate::app::composer_helpers::short_model_label;
use crate::app::task_runner::spawn_async_task;
use crate::model::ChatId;
use crate::settings::{LlmProviderKind, ProviderConfig};
use crate::theme::{
    ICON_ASTERISK, ICON_BOLT, ICON_BRAIN, ICON_LOCK, ICON_LOCK_OPEN, ICON_PENCIL, ICON_SHIELD,
};
use crate::ui::model_picker::{ModelPicker, PickerEvent, PickerModel, PickerProvider};
use crate::ui::select_menu::{SelectMenu, SelectOption, labeled_switch};

use super::super::{OxiApp, SessionKey, composers};
use super::composer_provider_groups;

/// Widest the thinking-level dropdown gets.
const EFFORT_W: f32 = 120.0;
/// Widest the permission dropdown gets ("Auto-accept edits").
const PERMISSION_W: f32 = 150.0;
/// Widest an agent option other than model / effort gets ("Accept edits", "Bypass permissions").
const AGENT_OPTION_W: f32 = 110.0;
/// Compact caps drop the label of the thinking and permission pickers to their glyph + a
/// short word.
const COMPACT_LEVEL_W: f32 = 84.0;
const GAP: f32 = 6.0;
const OVERFLOW_W: f32 = 26.0;
const MODEL_MIN: f32 = 52.0;
/// Widest the model picker gets when nothing else needs the room.
const MODEL_MAX: f32 = 380.0;
pub(super) const MIN_SELECTOR_WIDTH: f32 = MODEL_MIN + GAP + OVERFLOW_W;

/// Size caps for the composer's selectors: roomy when the bar has space, compact otherwise
/// (shorter level labels, narrower model button).
#[derive(Clone, Copy)]
struct SelectorCaps {
    model_w: f32,
}

impl SelectorCaps {
    const ROOMY: Self = Self { model_w: 240.0 };
    const COMPACT: Self = Self { model_w: 150.0 };
}

enum ComposerSelector {
    Agent(usize),
    Effort,
    Permission,
}

/// The id of the dropdown list `control` opens.
fn selector_popup_id(control: &ComposerSelector, agent: &ChatAgent) -> Id {
    crate::ui::select_menu::popup_id(match control {
        ComposerSelector::Agent(index) => agent.option_selector(&agent.options[*index]),
        ComposerSelector::Effort => agent.selector("effort"),
        ComposerSelector::Permission => agent.selector("permission"),
    })
}

/// The agent's fast-mode switch, shown as the thinking picker's "Speed" section.
fn is_fast_switch(option: &AcpConfigOption) -> bool {
    matches!(option.kind, AcpConfigKind::Boolean(_))
        && (option.id == "fast" || option.name.to_ascii_lowercase().contains("fast"))
}

/// Options with a picker of their own; the rest get a generic control each.
fn has_own_picker(option: &AcpConfigOption) -> bool {
    option.is_model()
        || option.is_thought_level()
        || option.is_permission_mode()
        || is_fast_switch(option)
}

/// How one permission level reads in the composer, whichever agent names it: (label, glyph,
/// description). Unknown agent values keep the agent's own name and description.
fn permission_look(value: &str, name: &str, description: &str) -> (String, &'static str, String) {
    let known = |label: &str, icon, text: &str| (label.to_string(), icon, text.to_string());
    match value {
        "default" | "ask" | "supervised" | "untrusted" | "on-request" => known(
            "Supervised",
            ICON_LOCK,
            "Ask before commands and file changes",
        ),
        "acceptEdits" | "accept_edits" | "auto_edit" | "autoEdit" => known(
            "Auto-accept edits",
            ICON_PENCIL,
            "Edits run without asking; commands still ask",
        ),
        "auto" => known(
            "Auto",
            ICON_ASTERISK,
            "A reviewer approves routine actions; risky ones still ask",
        ),
        "bypassPermissions" | "full_access" | "full-access" | "yolo" | "never" => known(
            "Full access",
            ICON_LOCK_OPEN,
            "Commands and edits run without asking",
        ),
        _ => (
            if name.is_empty() {
                value.to_string()
            } else {
                name.to_string()
            },
            ICON_SHIELD,
            description.to_string(),
        ),
    }
}

/// oxi's own agent (API and local models) has no mode option: its permission level is the two
/// approval settings. (files ask, shell ask) → index into [`OXI_PERMISSION_LEVELS`].
const OXI_PERMISSION_LEVELS: [(&str, bool, bool); 3] = [
    ("default", true, true),
    ("acceptEdits", false, true),
    ("bypassPermissions", false, false),
];

/// Synthetic values in the composer's Permissions dropdown for oxi's per-provider "Allow all"
/// override (skips all tool, command, MCP, and built-in oxi approvals; keeps interactive
/// questions and plan mode) and for ACP agents that expose no permission mode option.
const OXI_ALLOW_ALL_VALUE: &str = "__oxi_allow_all__";
const OXI_DEFAULT_VALUE: &str = "__oxi_default__";
const OXI_ALLOW_ALL_DETAIL: &str =
    "Auto-approve all commands, edits, MCP, and oxi tools; questions still ask";

/// Native bypass/full-access value advertised by an ACP/CLI agent's permission mode option,
/// so selecting "Allow all" can also switch the agent itself out of prompting/sandboxing.
fn native_bypass_value(option: &AcpConfigOption) -> Option<String> {
    let AcpConfigKind::Select { values, .. } = &option.kind else {
        return None;
    };
    values.iter().find_map(|v| {
        let mode = v
            .value
            .rsplit_once('#')
            .map_or(v.value.as_str(), |(_, f)| f);
        matches!(
            mode,
            "bypassPermissions" | "full_access" | "full-access" | "yolo" | "never"
        )
        .then(|| v.value.clone())
    })
}

/// Where a failed agent-option change of `chat` leaves its error for the UI thread.
fn option_error_id(chat: ChatId) -> Id {
    Id::new(("composer_agent_option_error", chat))
}

/// The agent option that holds its plan mode, which oxi drives through its own plan toggle.
fn is_plan_switch(option: &AcpConfigOption) -> bool {
    let kind = if option.category.is_empty() {
        option.id.as_str()
    } else {
        option.category.as_str()
    };
    matches!(kind, "mode" | "collaboration_mode")
        && matches!(&option.kind, AcpConfigKind::Select { values, .. } if values.iter().any(|v| config_options::is_plan_value(&v.value)))
}

fn agent_option_width(option: &AcpConfigOption, model_w: f32) -> f32 {
    if option.is_model() {
        model_w
    } else {
        AGENT_OPTION_W
    }
}

fn agent_option_label(option: &AcpConfigOption, plan_on: bool) -> String {
    let AcpConfigKind::Select { current, values } = &option.kind else {
        return option.name.clone();
    };
    let current = if plan_on && is_plan_switch(option) {
        "plan"
    } else {
        current.as_str()
    };
    values
        .iter()
        .find(|value| value.value == current)
        .map(|value| value.name.clone())
        .unwrap_or_else(|| short_model_label(current, 18))
}

/// Show `value` as the current choice of the option `is_option` matches, when the agent offers
/// it — the launch sets it the same way (`set_matching_config_option`).
fn with_launch_choice(
    options: &mut Arc<Vec<AcpConfigOption>>,
    is_option: fn(&AcpConfigOption) -> bool,
    value: &str,
) {
    let value = value.trim();
    let Some(i) = options.iter().position(|o| {
        is_option(o)
            && matches!(&o.kind, AcpConfigKind::Select { current, values }
                if current != value && values.iter().any(|v| v.value == value))
    }) else {
        return;
    };
    if let AcpConfigKind::Select { current, .. } = &mut Arc::make_mut(options)[i].kind {
        *current = value.to_owned();
    }
}

/// What the ids of the dropdowns in `chat`'s composer start from.
pub(in crate::app) fn selectors_id(chat: ChatId) -> Id {
    composers::input_id(chat).with("selectors")
}

/// The agent of the chat a composer is drawn for: what its selectors show.
struct ChatAgent {
    key: SessionKey,
    kind: LlmProviderKind,
    /// The provider's settings, with the chat's own model and effort.
    config: ProviderConfig,
    /// What the agent offers to set; empty for other providers.
    options: Arc<Vec<AcpConfigOption>>,
    /// Its dropdowns' ids come from this: two composers can be on screen.
    selectors: Id,
}

impl ChatAgent {
    fn selector(&self, name: &str) -> Id {
        self.selectors.with(name)
    }

    fn option_selector(&self, option: &AcpConfigOption) -> Id {
        self.selectors.with(("agent_option", &option.id))
    }
}

impl OxiApp {
    fn chat_agent(&self, key: SessionKey) -> ChatAgent {
        let config = self.chat_provider_config(key);
        ChatAgent {
            key,
            kind: config.provider,
            options: self.agent_options(key, &config).unwrap_or_default(),
            config,
            selectors: selectors_id(self.session_by_key(key).chat_id),
        }
    }

    /// Config options the ACP agent of the chat at `key` advertised, once it has been started.
    fn agent_options(
        &self,
        key: SessionKey,
        cfg: &ProviderConfig,
    ) -> Option<Arc<Vec<AcpConfigOption>>> {
        if !cfg.is_acp() {
            return None;
        }
        let session_key = self.acp_session_key(key);
        let command_line = cfg.effective_acp_command();
        config_options::options(&session_key, &command_line)
            .or_else(|| {
                // Until the agent is up, what it offered last time, with the model and effort
                // it will be launched with.
                let mut options = config_options::before_launch(&session_key, &command_line)?;
                with_launch_choice(&mut options, AcpConfigOption::is_model, &cfg.model_id);
                let effort = if cfg.effort.trim().is_empty() {
                    "default"
                } else {
                    cfg.effort.trim()
                };
                with_launch_choice(&mut options, AcpConfigOption::is_thought_level, effort);
                Some(options)
            })
            .filter(|options| !options.is_empty())
    }

    /// The model picker (provider and model in one), then thinking level, permissions and any
    /// other option the agent offers. Each hugs its label up to a cap; when the bar is too
    /// narrow the least important ones move into a `···` menu, and the model picker truncates.
    pub(super) fn render_model_selector(&mut self, ui: &mut Ui, key: SessionKey) {
        let chat = self.session_by_key(key).chat_id;
        if let Some(error) = ui
            .ctx()
            .data_mut(|d| d.remove_temp::<String>(option_error_id(chat)))
        {
            self.notify_chat(key, error);
        }
        let budget = ui.available_width();
        if budget < 24.0 {
            return;
        }
        let agent = self.chat_agent(key);
        let model_label = self.model_button_label(&agent);
        let roomy = SelectorCaps::ROOMY;
        let mut caps = SelectorCaps::COMPACT;
        let mut controls = self.selector_controls(ui, &agent, roomy);
        let roomy_model_w = crate::ui::model_picker::button_width(ui, &model_label, roomy.model_w);
        if controls
            .iter()
            .map(|(_, width, _)| width + GAP)
            .sum::<f32>()
            + roomy_model_w
            <= budget
        {
            caps = roomy;
        } else {
            controls = self.selector_controls(ui, &agent, caps);
        }
        let model_min = budget.min(MODEL_MIN);
        let mut hidden_controls = Vec::new();
        while controls
            .iter()
            .map(|(_, width, _)| width + GAP)
            .sum::<f32>()
            + if hidden_controls.is_empty() {
                0.0
            } else {
                OVERFLOW_W + GAP
            }
            + model_min
            > budget
        {
            let Some(index) = controls
                .iter()
                .enumerate()
                .min_by_key(|(_, (_, _, priority))| *priority)
                .map(|(index, _)| index)
            else {
                break;
            };
            let (hidden, width, _) = controls.remove(index);
            hidden_controls.push((hidden, width));
        }
        let overflow_reserve = if hidden_controls.is_empty() {
            0.0
        } else {
            OVERFLOW_W + GAP
        };
        let model_width = (budget
            - controls
                .iter()
                .map(|(_, width, _)| width + GAP)
                .sum::<f32>()
            - overflow_reserve)
            .clamp(
                MODEL_MIN,
                // With everything shown in full and room to spare, a long model name uses it
                // instead of ending in "…" next to empty space.
                if caps.model_w >= roomy.model_w {
                    MODEL_MAX
                } else {
                    caps.model_w
                },
            );
        self.render_model_picker(ui, &agent, &model_label, model_width);
        let compact = caps.model_w < roomy.model_w;
        for (control, width, _) in controls {
            match control {
                ComposerSelector::Agent(index) => {
                    self.render_agent_option(ui, &agent, &agent.options[index], width)
                }
                ComposerSelector::Effort => self.render_effort_selector(ui, &agent, compact),
                ComposerSelector::Permission => {
                    self.render_permission_selector(ui, &agent, compact)
                }
            }
        }
        if hidden_controls.is_empty() {
            return;
        }
        let child_popups: Vec<Id> = hidden_controls
            .iter()
            .map(|(control, _)| selector_popup_id(control, &agent))
            .collect();
        crate::ui::select_menu::overflow_menu(
            ui,
            ui.id().with("composer_selectors_overflow"),
            OVERFLOW_W,
            "More model & agent options",
            &child_popups,
            |ui| {
                for (control, width) in hidden_controls.into_iter().rev() {
                    match control {
                        ComposerSelector::Agent(index) => self.render_agent_option(
                            ui,
                            &agent,
                            &agent.options[index],
                            width.max(120.0),
                        ),
                        ComposerSelector::Effort => self.render_effort_selector(ui, &agent, false),
                        ComposerSelector::Permission => {
                            self.render_permission_selector(ui, &agent, false)
                        }
                    }
                }
            },
        );
    }

    /// Every selector after the model picker, with its width under `caps` and its priority
    /// (lower is hidden into the overflow menu first).
    fn selector_controls(
        &self,
        ui: &Ui,
        agent: &ChatAgent,
        caps: SelectorCaps,
    ) -> Vec<(ComposerSelector, f32, u8)> {
        let compact = caps.model_w < SelectorCaps::ROOMY.model_w;
        let mut controls = Vec::new();
        if let Some((label, _, _)) = self.permission_state(agent) {
            let label = if compact { short_level(&label) } else { label };
            let width = crate::ui::select_menu::select_button_width_with_icon(
                ui,
                &label,
                if compact {
                    COMPACT_LEVEL_W
                } else {
                    PERMISSION_W
                },
            );
            controls.push((ComposerSelector::Permission, width, 3));
        }
        if let Some(label) = self.effort_label(agent) {
            let label = if compact { short_level(&label) } else { label };
            let width = crate::ui::select_menu::select_button_width_with_icon(
                ui,
                &label,
                if compact { COMPACT_LEVEL_W } else { EFFORT_W },
            );
            controls.push((ComposerSelector::Effort, width, 2));
        }
        for (index, option) in agent.options.iter().enumerate() {
            if has_own_picker(option) {
                continue;
            }
            let width = match &option.kind {
                AcpConfigKind::Select { .. } => crate::ui::select_menu::select_button_width(
                    ui,
                    &agent_option_label(option, self.plan_mode_on(agent.key)),
                    agent_option_width(option, caps.model_w),
                ),
                AcpConfigKind::Boolean(_) => {
                    ui.painter()
                        .layout_no_wrap(
                            option.name.clone(),
                            eframe::egui::FontId::proportional(crate::theme::FS_SMALL),
                            crate::theme::c_text_muted(),
                        )
                        .size()
                        .x
                        + 34.0
                        + 2.0 * ui.spacing().button_padding.x
                }
            };
            controls.push((ComposerSelector::Agent(index), width, 0));
        }
        controls
    }

    // ── Model picker ─────────────────────────────────────────────────────────────────────

    /// What the model button says: the model's display name, the Router's strategy or the
    /// Orchestrator's lead.
    fn model_button_label(&self, agent: &ChatAgent) -> String {
        let id = &agent.config.model_id;
        match agent.kind {
            LlmProviderKind::Router => format!(
                "Router \u{00b7} {}",
                crate::settings::RouterStrategy::from_id(id).label()
            ),
            LlmProviderKind::Orchestrator => format!(
                "Lead \u{00b7} {}",
                super::composer_provider_label(self.conv.settings.orchestrator.lead_provider)
            ),
            kind => {
                if let Some(option) = agent.options.iter().find(|o| o.is_model()) {
                    agent_option_label(option, false)
                } else if id.trim().is_empty() {
                    super::composer_provider_label(kind).to_string()
                } else {
                    short_model_label(id, 64)
                }
            }
        }
    }

    /// The providers in the picker's rail: the configured ones in Settings order, plus the
    /// `active` one, which the chat uses.
    fn picker_providers(
        &self,
        ctx: &eframe::egui::Context,
        active: LlmProviderKind,
    ) -> Vec<LlmProviderKind> {
        let configured = self.cached_configured_providers(ctx);
        let mut kinds: Vec<LlmProviderKind> = composer_provider_groups(&configured)
            .into_iter()
            .flat_map(|(_, providers)| providers)
            .collect();
        if !kinds.contains(&active) {
            kinds.insert(0, active);
        }
        kinds
    }

    /// (id, name, detail, can favorite) for every model `kind` offers right now.
    fn picker_models_for(
        &self,
        kind: LlmProviderKind,
        agent: &ChatAgent,
    ) -> Vec<(String, String, String, bool)> {
        let settings = self.effective_provider_settings();
        // The chat's own agent has the chat's model, whatever the settings have.
        let config = if kind == agent.kind {
            &agent.config
        } else {
            settings.provider(kind)
        };
        match kind {
            LlmProviderKind::Router => {
                return crate::settings::RouterStrategy::ALL
                    .iter()
                    .map(|s| {
                        (
                            s.id().to_string(),
                            format!("{} strategy", s.label()),
                            s.description().to_string(),
                            false,
                        )
                    })
                    .collect();
            }
            LlmProviderKind::Orchestrator => {
                let mut leads: Vec<LlmProviderKind> = self
                    .picker_providers(&self.conv.git_ctx, agent.kind)
                    .into_iter()
                    .filter(|k| k.is_acp())
                    .collect();
                let current = settings.orchestrator.lead_provider;
                if !leads.contains(&current) && !current.is_pseudo() {
                    leads.insert(0, current);
                }
                return leads
                    .into_iter()
                    .map(|k| {
                        (
                            k.slug().to_string(),
                            format!("Lead: {}", k.label()),
                            "Talks to you and hands work to your other agents".to_string(),
                            false,
                        )
                    })
                    .collect();
            }
            LlmProviderKind::LocalHf | LlmProviderKind::RemoteHf => {
                let downloaded = if kind == LlmProviderKind::RemoteHf {
                    &self.conv.local_models.remote_downloaded
                } else {
                    &self.conv.local_models.downloaded
                };
                let mut list: Vec<_> = downloaded
                    .iter()
                    .map(|m| (m.id.clone(), m.id.clone(), String::new(), true))
                    .collect();
                let current = &config.model_id;
                if list.is_empty() && !current.is_empty() {
                    list.push((current.clone(), current.clone(), String::new(), true));
                }
                return list;
            }
            _ => {}
        }
        if config.is_acp() {
            // The chat's agent can differ from the server default. Only its own tab
            // may reuse the options that supplied the composer label.
            let other_options;
            let options = if kind == agent.kind {
                agent.options.as_slice()
            } else {
                let session_key = self.acp_session_key(agent.key);
                // Remote options are registered under the local command for this provider.
                let command = self.conv.settings.provider(kind).effective_acp_command();
                other_options = config_options::options(&session_key, &command).or_else(|| {
                    config_options::before_launch(&session_key, &config.effective_acp_command())
                });
                other_options
                    .as_deref()
                    .map(Vec::as_slice)
                    .unwrap_or_default()
            };
            if let Some(model) = options.iter().find(|o| o.is_model())
                && let AcpConfigKind::Select { values, .. } = &model.kind
                && !values.is_empty()
            {
                return values
                    .iter()
                    .map(|v| (v.value.clone(), v.name.clone(), v.description.clone(), true))
                    .collect();
            }
        }
        let mut list: Vec<_> = self
            .conv
            .fetched_models
            .get(&kind)
            .map(|f| f.models.clone())
            .unwrap_or_default()
            .into_iter()
            .map(|id| (id.clone(), id, String::new(), true))
            .collect();
        if list.is_empty() && !config.model_id.trim().is_empty() {
            list.push((
                config.model_id.clone(),
                config.model_id.clone(),
                String::new(),
                true,
            ));
        }
        list
    }

    /// The model the chat uses now, as the id [`Self::picker_models_for`] lists it under.
    fn picker_current_id(&self, agent: &ChatAgent) -> String {
        match agent.kind {
            LlmProviderKind::Router => {
                crate::settings::RouterStrategy::from_id(&agent.config.model_id)
                    .id()
                    .to_string()
            }
            LlmProviderKind::Orchestrator => {
                let lead = self.conv.settings.orchestrator.lead_provider;
                lead.slug().to_string()
            }
            _ => agent
                .options
                .iter()
                .find(|o| o.is_model())
                .and_then(|o| match &o.kind {
                    AcpConfigKind::Select { current, .. } => Some(current.clone()),
                    AcpConfigKind::Boolean(_) => None,
                })
                .unwrap_or_else(|| agent.config.model_id.clone()),
        }
    }

    fn render_model_picker(&mut self, ui: &mut Ui, agent: &ChatAgent, label: &str, width: f32) {
        let active = agent.kind;
        let kinds = self.picker_providers(ui.ctx(), active);
        let active_index = kinds.iter().position(|k| *k == active).unwrap_or(0);
        let providers: Vec<PickerProvider> = kinds
            .iter()
            .map(|kind| PickerProvider {
                kind: *kind,
                label: kind.label().to_string(),
                loading: self
                    .conv
                    .fetched_models
                    .get(kind)
                    .is_some_and(|f| f.loading),
            })
            .collect();
        let hover = format!(
            "{} \u{00b7} {}\nSwitch model or provider",
            active.label(),
            self.picker_current_id(agent)
        );
        let mut entries: Vec<(LlmProviderKind, String)> = Vec::new();
        let events = ModelPicker::new(agent.selector("model"), label, active)
            .hover(&hover)
            .max_width(width)
            .show(ui, active_index, &providers, || {
                let mut models = Vec::new();
                for (p, kind) in kinds.iter().enumerate() {
                    let current = (*kind == active).then(|| self.picker_current_id(agent));
                    for (id, name, detail, can_favorite) in self.picker_models_for(*kind, agent) {
                        let favorite = can_favorite
                            && self.effective_provider_settings().is_starred(*kind, &id);
                        models.push(PickerModel {
                            provider: p,
                            name,
                            detail,
                            selected: current.as_deref() == Some(id.as_str()),
                            favorite,
                            can_favorite,
                        });
                        entries.push((*kind, id));
                    }
                }
                models
            });
        for event in events {
            match event {
                PickerEvent::Picked(i) => {
                    if let Some((kind, id)) = entries.get(i).cloned() {
                        self.act_in(agent.key, |app| app.pick_model(ui.ctx(), kind, &id));
                    }
                }
                PickerEvent::ToggleFavorite(i) => {
                    if let Some((kind, id)) = entries.get(i) {
                        if let Some(host) = self.active_remote_host().map(str::to_string)
                            && let Some(cache) = self.remote.settings.get_mut(&host)
                            && cache.status == crate::app::remote::RemoteSettingsStatus::Ready
                        {
                            let before = cache.original.clone();
                            cache.current.toggle_star(*kind, id);
                            let updated = cache.current.favorite_models.clone();
                            cache.original.favorite_models = updated.clone();
                            let _ = self.remote_save_settings_patch(
                                &host,
                                json!({"favorite_models": updated}),
                                before,
                            );
                        } else {
                            self.conv.settings.toggle_star(*kind, id);
                            self.save_settings_quietly();
                        }
                    }
                }
                PickerEvent::ShowProvider(p) => {
                    let Some(&kind) = kinds.get(p) else {
                        continue;
                    };
                    let empty = self.picker_models_for(kind, agent).len() <= 1;
                    let loading = self
                        .conv
                        .fetched_models
                        .get(&kind)
                        .is_some_and(|f| f.loading);
                    if empty && !loading && !kind.is_pseudo() && kind != active {
                        if matches!(kind, LlmProviderKind::LocalHf | LlmProviderKind::RemoteHf) {
                            self.refresh_local_hf_model_choices();
                        } else {
                            self.spawn_model_fetch(ui.ctx(), kind);
                        }
                    }
                }
            }
        }
    }

    /// Switch the current chat to `kind` (when it isn't already) and its model to `id`.
    fn pick_model(&mut self, ctx: &eframe::egui::Context, kind: LlmProviderKind, id: &str) {
        let switching = kind != self.conv.settings.active_provider;
        if switching {
            self.set_active_session_provider(kind);
        }
        match kind {
            LlmProviderKind::Router => {
                self.set_active_session_model(id.to_string());
            }
            LlmProviderKind::Orchestrator => {
                if let Some(lead) = LlmProviderKind::ALL.iter().find(|k| k.slug() == id) {
                    let orch = &mut self.conv.settings.orchestrator;
                    if orch.lead_provider != *lead {
                        orch.lead_provider = *lead;
                        orch.lead_model.clear();
                    }
                }
            }
            LlmProviderKind::LocalHf | LlmProviderKind::RemoteHf => {
                self.refresh_local_hf_model_choices();
                if self.conv.settings.provider(kind).model_id != id {
                    // Starting another GGUF is a runtime operation; the id changes once
                    // llama-server reports the new model healthy.
                    self.start_selected_local_hf_model(ctx, id);
                }
            }
            _ => {
                let agent = self.chat_agent(self.active_session_key());
                let model_option = agent.options.iter().find(|o| o.is_model()).cloned();
                match model_option {
                    Some(option) => self.set_agent_option(ctx, &option, json!(id)),
                    None => self.set_active_session_model(id.to_string()),
                }
            }
        }
        self.save_settings_quietly();
        if switching
            && !kind.is_pseudo()
            && !matches!(kind, LlmProviderKind::LocalHf | LlmProviderKind::RemoteHf)
        {
            self.spawn_model_fetch(ctx, kind);
        }
    }

    // ── Thinking level ───────────────────────────────────────────────────────────────────

    /// The thinking button's label ("Medium", "Auto · Fast"), `None` when there is no level to
    /// pick.
    fn effort_label(&self, agent: &ChatAgent) -> Option<String> {
        let options = &agent.options;
        if matches!(
            agent.kind,
            LlmProviderKind::Router | LlmProviderKind::Orchestrator
        ) {
            return None;
        }
        let fast = options
            .iter()
            .find(|o| is_fast_switch(o))
            .is_some_and(|o| matches!(o.kind, AcpConfigKind::Boolean(true)));
        let level = if let Some(option) = options.iter().find(|o| o.is_thought_level()) {
            let AcpConfigKind::Select { current, values } = &option.kind else {
                return None;
            };
            values
                .iter()
                .find(|v| v.value == *current)
                .map(|v| level_name(&v.value, &v.name))
                .unwrap_or_else(|| level_name(current, current))
        } else if let Some(levels) = http_effort_levels(agent.kind) {
            if options.iter().any(|o| o.is_thought_level()) {
                return None;
            }
            let current = agent.config.effort.clone();
            levels
                .iter()
                .find(|(value, _)| *value == current)
                .map(|(_, label)| (*label).to_string())
                .unwrap_or_else(|| "Auto".to_string())
        } else if options.iter().any(is_fast_switch) {
            "Standard".to_string()
        } else {
            return None;
        };
        Some(if fast {
            format!("{level} \u{00b7} Fast")
        } else {
            level
        })
    }

    /// Thinking level, plus the agent's fast mode as a "Speed" section.
    fn render_effort_selector(&mut self, ui: &mut Ui, agent: &ChatAgent, compact: bool) {
        let options = &agent.options;
        let Some(label) = self.effort_label(agent) else {
            return;
        };
        let label = if compact { short_level(&label) } else { label };
        let thought = options.iter().find(|o| o.is_thought_level()).cloned();
        let fast = options.iter().find(|o| is_fast_switch(o)).cloned();
        // (what picking it does) per row, parallel to the options built below.
        enum Pick {
            AgentLevel(String),
            HttpLevel(&'static str),
            Fast(bool),
        }
        let mut picks: Vec<Pick> = Vec::new();
        let http_levels = if thought.is_none() {
            http_effort_levels(agent.kind)
        } else {
            None
        };
        let http_current = agent.config.effort.clone();
        let picked = SelectMenu::new(agent.selector("effort"), &label)
            .icon(ICON_BRAIN)
            .hover("Thinking level: how long the model reasons before it answers")
            .max_width(if compact { COMPACT_LEVEL_W } else { EFFORT_W })
            .min_popup_width(220.0)
            .searchable(false)
            .show(ui, || {
                let mut rows = Vec::new();
                let reasoning = Some("Reasoning".to_string());
                if let Some(option) = &thought
                    && let AcpConfigKind::Select { current, values } = &option.kind
                {
                    for v in values {
                        let mut row =
                            SelectOption::new(level_name(&v.value, &v.name), v.value == *current)
                                .group(reasoning.clone());
                        if v.value == "default" {
                            row = row.badge("Default").detail("The model decides");
                        }
                        rows.push(row);
                        picks.push(Pick::AgentLevel(v.value.clone()));
                    }
                } else if let Some(levels) = http_levels {
                    for (value, name) in levels {
                        let mut row = SelectOption::new(*name, *value == http_current)
                            .group(reasoning.clone());
                        if value.is_empty() {
                            row = row.badge("Default").detail("The model decides");
                        }
                        rows.push(row);
                        picks.push(Pick::HttpLevel(value));
                    }
                }
                if let Some(option) = &fast
                    && let AcpConfigKind::Boolean(on) = option.kind
                {
                    let speed = Some("Speed".to_string());
                    rows.push(
                        SelectOption::new("Standard", !on)
                            .group(speed.clone())
                            .badge("Default"),
                    );
                    picks.push(Pick::Fast(false));
                    rows.push(
                        SelectOption::new("Fast", on)
                            .group(speed)
                            .icon(ICON_BOLT)
                            .detail(if option.description.is_empty() {
                                "Faster output where the plan allows it".to_string()
                            } else {
                                option.description.clone()
                            }),
                    );
                    picks.push(Pick::Fast(true));
                }
                rows
            });
        let Some(pick) = picked.and_then(|i| picks.into_iter().nth(i)) else {
            return;
        };
        match pick {
            Pick::AgentLevel(value) => {
                if let Some(option) = &thought {
                    self.pick_agent_option(ui.ctx(), agent.key, option, json!(value));
                }
            }
            Pick::HttpLevel(value) => {
                self.act_in(agent.key, |app| {
                    app.set_active_session_effort(value.to_string());
                    app.save_settings_quietly();
                });
            }
            Pick::Fast(on) => {
                if let Some(option) = &fast
                    && option.kind != AcpConfigKind::Boolean(on)
                {
                    self.pick_agent_option(ui.ctx(), agent.key, option, json!(on));
                }
            }
        }
    }

    // ── Permissions ──────────────────────────────────────────────────────────────────────

    fn assistant_permissions(&self, agent: &ChatAgent) -> bool {
        self.is_assistant_workspace(agent.key.workspace_idx)
            && agent.kind != LlmProviderKind::Orchestrator
            && self
                .session_by_key(agent.key)
                .config
                .as_ref()
                .is_none_or(|cfg| cfg.lead.is_none())
    }

    /// (label, glyph, agent option) of the permission level in force; `None` where there is
    /// no level to pick (Router, Orchestrator).
    fn permission_state(
        &self,
        agent: &ChatAgent,
    ) -> Option<(String, &'static str, Option<AcpConfigOption>)> {
        if self.assistant_permissions(agent) {
            return Some(("Allow all".to_string(), ICON_LOCK_OPEN, None));
        }
        let kind = agent.kind;
        if kind.is_pseudo() {
            return None;
        }
        let option = agent
            .options
            .iter()
            .find(|o| o.is_permission_mode())
            .cloned();
        let settings = self.effective_provider_settings();
        if settings.provider(kind).allow_all_permissions {
            return Some(("Allow all".to_string(), ICON_LOCK_OPEN, option));
        }
        if let Some(option) = option {
            let AcpConfigKind::Select { current, values } = &option.kind else {
                return None;
            };
            // In plan mode the agent's mode is "plan"; the level shown is the one it returns to.
            let current = if config_options::is_plan_value(current) {
                values
                    .iter()
                    .find(|v| !config_options::is_plan_value(&v.value))
                    .map(|v| v.value.as_str())
                    .unwrap_or("default")
            } else {
                current.as_str()
            };
            let value = values.iter().find(|v| v.value == current);
            let (label, icon, _) = permission_look(
                current,
                value.map_or("", |v| v.name.as_str()),
                value.map_or("", |v| v.description.as_str()),
            );
            return Some((label, icon, Some(option)));
        }
        if agent.config.is_acp() {
            return Some(("Default".to_string(), ICON_SHIELD, None));
        }
        let files = settings.require_write_edit_approval;
        let shell = settings.require_bash_approval;
        match OXI_PERMISSION_LEVELS
            .iter()
            .find(|(_, f, s)| *f == files && *s == shell)
        {
            Some((value, _, _)) => {
                let (label, icon, _) = permission_look(value, "", "");
                Some((label, icon, None))
            }
            None => Some(("Custom".to_string(), ICON_SHIELD, None)),
        }
    }

    fn set_active_provider_allow_all(&mut self, allow_all: bool) {
        let kind = self.conv.settings.active_provider;
        let remote_host = self.active_remote_host().map(str::to_string);
        let remote_before = remote_host.as_deref().and_then(|host| {
            let cache = self.remote.settings.get_mut(host)?;
            if cache.status != crate::app::remote::RemoteSettingsStatus::Ready {
                return None;
            }
            let before = cache.current.clone();
            cache.current.provider_mut(kind).allow_all_permissions = allow_all;
            Some(before)
        });
        if let (Some(host), Some(before)) = (remote_host, remote_before) {
            self.remote_save_settings_patch(
                &host,
                json!({ "providers": { kind.slug(): { "allow_all_permissions": allow_all } } }),
                before,
            );
        } else {
            self.conv.settings.provider_mut(kind).allow_all_permissions = allow_all;
            self.save_settings_quietly();
        }
    }

    fn render_permission_selector(&mut self, ui: &mut Ui, agent: &ChatAgent, compact: bool) {
        let Some((label, icon, option)) = self.permission_state(agent) else {
            return;
        };
        if self.assistant_permissions(agent) {
            let label = if compact { short_level(&label) } else { label };
            ui.label(crate::ui::chrome::icon_label_job(
                icon,
                &label,
                crate::theme::FS_SMALL,
                crate::theme::c_text_muted(),
            ))
            .on_hover_text(
                "The assistant always runs tools without approval, including scheduled tasks.",
            );
            return;
        }
        let kind = agent.kind;
        let is_acp = agent.config.is_acp();
        let allow_all = self
            .effective_provider_settings()
            .provider(kind)
            .allow_all_permissions;
        let label = if compact { short_level(&label) } else { label };
        let mut values: Vec<String> = Vec::new();
        let picked = SelectMenu::new(agent.selector("permission"), &label)
            .icon(icon)
            .hover("Permissions: what runs without asking you first")
            .max_width(if compact {
                COMPACT_LEVEL_W
            } else {
                PERMISSION_W
            })
            .min_popup_width(320.0)
            .searchable(false)
            .show(ui, || {
                let mut rows = Vec::new();
                match &option {
                    Some(option) => {
                        if let AcpConfigKind::Select {
                            current,
                            values: list,
                        } = &option.kind
                        {
                            for v in list
                                .iter()
                                .filter(|v| !config_options::is_plan_value(&v.value))
                            {
                                let (name, icon, description) =
                                    permission_look(&v.value, &v.name, &v.description);
                                rows.push(
                                    SelectOption::new(name, !allow_all && v.value == *current)
                                        .icon(icon)
                                        .detail(description),
                                );
                                values.push(v.value.clone());
                            }
                        }
                        rows.push(
                            SelectOption::new("Allow all", allow_all)
                                .icon(ICON_LOCK_OPEN)
                                .detail(OXI_ALLOW_ALL_DETAIL)
                                .group(Some("Override".to_string())),
                        );
                        values.push(OXI_ALLOW_ALL_VALUE.to_string());
                    }
                    None if is_acp => {
                        rows.push(
                            SelectOption::new("Default", !allow_all)
                                .icon(ICON_SHIELD)
                                .detail("Follow the agent and Settings \u{2192} Permissions"),
                        );
                        values.push(OXI_DEFAULT_VALUE.to_string());
                        rows.push(
                            SelectOption::new("Allow all", allow_all)
                                .icon(ICON_LOCK_OPEN)
                                .detail(OXI_ALLOW_ALL_DETAIL)
                                .group(Some("Override".to_string())),
                        );
                        values.push(OXI_ALLOW_ALL_VALUE.to_string());
                    }
                    None => {
                        let settings = self.effective_provider_settings();
                        let files = settings.require_write_edit_approval;
                        let shell = settings.require_bash_approval;
                        for (value, f, s) in OXI_PERMISSION_LEVELS {
                            let (name, icon, description) = permission_look(value, "", "");
                            rows.push(
                                SelectOption::new(name, !allow_all && f == files && s == shell)
                                    .icon(icon)
                                    .detail(description),
                            );
                            values.push(value.to_string());
                        }
                        rows.push(
                            SelectOption::new("Allow all", allow_all)
                                .icon(ICON_LOCK_OPEN)
                                .detail(OXI_ALLOW_ALL_DETAIL)
                                .group(Some("Override".to_string())),
                        );
                        values.push(OXI_ALLOW_ALL_VALUE.to_string());
                    }
                }
                rows
            });
        if let Some(value) = picked.and_then(|i| values.get(i).cloned()) {
            self.act_in(agent.key, |app| {
                app.pick_permission(ui.ctx(), kind, option, value, allow_all)
            });
        }
    }

    /// Apply the permission level picked for the current chat, whose provider is `kind` and
    /// whose agent has `option` for it.
    fn pick_permission(
        &mut self,
        ctx: &eframe::egui::Context,
        kind: LlmProviderKind,
        option: Option<AcpConfigOption>,
        value: String,
        allow_all: bool,
    ) {
        let plan_on = self.plan_mode_on(self.active_session_key());
        if value == OXI_ALLOW_ALL_VALUE {
            self.set_active_provider_allow_all(true);
            if let Some(option) = option
                && let Some(bypass) = native_bypass_value(&option)
            {
                let already_bypass = matches!(
                    &option.kind,
                    AcpConfigKind::Select { current, .. } if *current == bypass
                );
                if !already_bypass || plan_on {
                    self.set_agent_option(ctx, &option, json!(bypass));
                }
            }
            return;
        }
        if value == OXI_DEFAULT_VALUE {
            self.set_active_provider_allow_all(false);
            return;
        }
        match option {
            Some(option) => {
                if allow_all {
                    self.set_active_provider_allow_all(false);
                }
                let unchanged = matches!(
                    &option.kind,
                    AcpConfigKind::Select { current, .. } if *current == value
                );
                if !unchanged || plan_on {
                    self.set_agent_option(ctx, &option, json!(value));
                }
            }
            None => {
                if let Some((_, files, shell)) =
                    OXI_PERMISSION_LEVELS.iter().find(|(v, _, _)| *v == value)
                {
                    let remote_host = self.active_remote_host().map(str::to_string);
                    let remote_before = remote_host.as_deref().and_then(|host| {
                        let cache = self.remote.settings.get_mut(host)?;
                        if cache.status != crate::app::remote::RemoteSettingsStatus::Ready {
                            return None;
                        }
                        let before = cache.current.clone();
                        cache.current.require_write_edit_approval = *files;
                        cache.current.require_bash_approval = *shell;
                        cache.current.provider_mut(kind).allow_all_permissions = false;
                        Some(before)
                    });
                    if let (Some(host), Some(before)) = (remote_host, remote_before) {
                        self.remote_save_settings_patch(
                            &host,
                            json!({
                                "require_write_edit_approval": *files,
                                "require_bash_approval": *shell,
                                "providers": { kind.slug(): { "allow_all_permissions": false } },
                            }),
                            before,
                        );
                    } else {
                        self.conv.settings.require_write_edit_approval = *files;
                        self.conv.settings.require_bash_approval = *shell;
                        self.conv.settings.provider_mut(kind).allow_all_permissions = false;
                        self.save_settings_quietly();
                    }
                }
            }
        }
    }

    /// The control for `option`, `width` wide at most: a dropdown for a select, a switch for a
    /// boolean.
    fn render_agent_option(
        &mut self,
        ui: &mut Ui,
        agent: &ChatAgent,
        option: &AcpConfigOption,
        width: f32,
    ) {
        let plan_on = self.plan_mode_on(agent.key);
        let mut picked = None;
        match &option.kind {
            AcpConfigKind::Select { current, values } => {
                let hover = if option.description.is_empty() {
                    option.name.clone()
                } else {
                    format!("{} — {}", option.name, option.description)
                };
                // oxi's plan mode puts the agent in plan for the next turn; show that.
                let current = if plan_on && is_plan_switch(option) {
                    "plan"
                } else {
                    current.as_str()
                };
                let label = agent_option_label(option, plan_on);
                let choice = SelectMenu::new(agent.option_selector(option), &label)
                    .hover(&hover)
                    .max_width(width)
                    .show(ui, || {
                        values
                            .iter()
                            .map(|v| {
                                SelectOption::new(v.name.clone(), v.value == current)
                                    .detail(v.description.clone())
                                    .group(v.group.clone())
                            })
                            .collect()
                    });
                if let Some(value) = choice.map(|i| &values[i].value)
                    && value != current
                {
                    picked = Some(json!(value));
                }
            }
            AcpConfigKind::Boolean(on) => {
                if let Some(on) = labeled_switch(ui, &option.name, *on, &option.description) {
                    picked = Some(json!(on));
                }
            }
        }
        if let Some(value) = picked {
            self.pick_agent_option(ui.ctx(), agent.key, option, value);
        }
    }

    /// [`Self::set_agent_option`] for an option picked in `key`'s composer.
    fn pick_agent_option(
        &mut self,
        ctx: &eframe::egui::Context,
        key: SessionKey,
        option: &AcpConfigOption,
        value: Value,
    ) {
        self.act_in(key, |app| app.set_agent_option(ctx, option, value));
    }

    /// Apply a value picked for one of the options of the current chat's agent: on the running agent right
    /// away, and in oxi's settings for the model and effort so a relaunch keeps them.
    fn set_agent_option(
        &mut self,
        ctx: &eframe::egui::Context,
        option: &AcpConfigOption,
        value: Value,
    ) {
        let key = self.active_session_key();
        let chat = self.session_by_key(key).chat_id;
        if is_plan_switch(option) {
            // Plan goes through oxi's plan mode (the agent switches at the next turn, and the
            // plan gets its "Implement" bar); any other mode ends it.
            let plan = value.as_str().is_some_and(config_options::is_plan_value);
            if plan || self.plan_mode_on(key) {
                self.run_state_mut(key).plan_mode = plan;
                self.save_settings_quietly();
            }
            if plan {
                return;
            }
        }
        let mut model = None;
        let mut effort = None;
        if option.is_model()
            && let Some(id) = value.as_str()
        {
            self.set_active_session_model(id.to_string());
            model = Some(id.to_string());
        } else if option.is_thought_level()
            && let Some(level) = value.as_str()
        {
            // oxi spells the agent's "default" level as an empty effort.
            let level = if level == "default" { "" } else { level };
            self.set_active_session_effort(level.to_string());
            effort = Some(level.to_string());
        }
        if model.is_some() || effort.is_some() {
            self.save_settings_quietly();
        }

        let session_key = self.acp_session_key(key);
        let command_line = self.conv.settings.active_config().effective_acp_command();
        config_options::set_local(&session_key, &command_line, &option.id, &value);
        if option.is_permission_mode() {
            config_options::remember_preferred(&command_line, &option.id, &value);
        }
        if self.is_daemon_key(key) {
            // The agent runs in the daemon. The model and effort travel with each prompt.
            if model.is_none() && effort.is_none() {
                self.remote_set_agent_option(key, &option.id, &value);
            }
            return;
        }
        let req = crate::agent::acp::AcpSetOption {
            session_key,
            command_line,
            config_id: option.id.clone(),
            value,
            model,
            effort,
        };
        let acp = self.acp.clone();
        let ctx = ctx.clone();
        let option_name = option.name.clone();
        spawn_async_task(
            |e| log::warn!("could not set an ACP agent option: {e}"),
            move |rt| {
                let name = option_name;
                if let Err(e) = rt.block_on(acp.set_option(req)) {
                    log::warn!("could not set ACP agent option {name}: {e}");
                    // Shown under the composer by the next frame (e.g. fast mode refused by
                    // the account's plan).
                    ctx.data_mut(|d| {
                        d.insert_temp(option_error_id(chat), format!("Could not set {name}: {e}"))
                    });
                }
                ctx.request_repaint();
            },
        );
    }
}

/// The levels oxi offers HTTP providers that take an effort: (value, label).
fn http_effort_levels(kind: LlmProviderKind) -> Option<&'static [(&'static str, &'static str)]> {
    if !supports_effort(kind) {
        return None;
    }
    Some(
        if matches!(
            kind,
            LlmProviderKind::CustomAnthropic
                | LlmProviderKind::ClaudeCodeAcp
                | LlmProviderKind::AntigravityAcp
        ) {
            &[
                ("", "Auto"),
                ("low", "Low"),
                ("medium", "Medium"),
                ("high", "High"),
                ("xhigh", "Extra high"),
                ("max", "Max"),
            ]
        } else {
            &[
                ("", "Auto"),
                ("low", "Low"),
                ("medium", "Medium"),
                ("high", "High"),
            ]
        },
    )
}

/// Whether `kind` takes a thinking level: ACP adapters through `session/set_config_option`, HTTP
/// providers in their native effort field.
fn supports_effort(kind: LlmProviderKind) -> bool {
    matches!(
        kind,
        LlmProviderKind::CustomAnthropic
            | LlmProviderKind::ClaudeCodeAcp
            | LlmProviderKind::OpenAi
            | LlmProviderKind::GptCodex
            | LlmProviderKind::OpenCodeGo
            | LlmProviderKind::AzureOpenAi
            | LlmProviderKind::CodexAcp
            | LlmProviderKind::CursorAcp
            | LlmProviderKind::MuseCodeAcp
            | LlmProviderKind::AntigravityAcp
    )
}

/// "Xhigh" and "xhigh" read as "Extra high"; the agent's "Default" reads as "Auto".
fn level_name(value: &str, name: &str) -> String {
    match value {
        "default" | "" => "Auto".to_string(),
        "xhigh" => "Extra high".to_string(),
        _ if name.is_empty() => value.to_string(),
        _ => name.to_string(),
    }
}

/// A level's label for the compact bar: "Auto-accept edits" → "Edits", "Supervised" → "Ask".
fn short_level(label: &str) -> String {
    let base = label.split(" \u{00b7} ").next().unwrap_or(label);
    let fast = label.contains(" \u{00b7} Fast");
    let short = match base {
        "Supervised" => "Ask",
        "Auto-accept edits" => "Edits",
        "Full access" => "Full",
        "Allow all" => "All",
        "Extra high" => "XHigh",
        other => other,
    };
    if fast {
        format!("{short} \u{26a1}")
    } else {
        short.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::remote::{RemoteSettingsCache, RemoteSettingsStatus};
    use crate::settings::LlmProviderKind::{ClaudeCodeAcp, CodexAcp};

    /// [`OxiApp::permission_state`] of the current chat, had its agent advertised `options`.
    fn permission(
        app: &OxiApp,
        options: &[AcpConfigOption],
    ) -> Option<(String, &'static str, Option<AcpConfigOption>)> {
        let mut agent = app.chat_agent(app.active_session_key());
        agent.options = Arc::new(options.to_vec());
        app.permission_state(&agent)
    }

    #[test]
    fn picker_keeps_provider_models_separate_before_selection() {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        app.conv.settings_page.open = false;
        app.conv.no_workspace = false;
        let key = app.active_session_key();
        let mut server = app.conv.settings.clone();
        server.active_provider = CodexAcp;
        app.remote.settings.insert(
            "devbox".into(),
            RemoteSettingsCache {
                status: RemoteSettingsStatus::Ready,
                current: server.clone(),
                original: server,
                meta: Value::Null,
                stale: false,
                saving: false,
                fetching: false,
                cli_probes: Default::default(),
                cli_probing: false,
                cli_checked_at: None,
                cli_unsupported: false,
            },
        );

        for root in ["/project", "ssh://devbox/project"] {
            app.active_workspace_mut().root_path = root.into();
            app.session_mut_by_key(key).session_file = Some(format!("{root}/picker-test"));
            let session = app.acp_session_key(key);
            for (kind, model) in [(ClaudeCodeAcp, "sonnet"), (CodexAcp, "gpt-test")] {
                let command = app.conv.settings.provider(kind).effective_acp_command();
                config_options::show(
                    &session,
                    &command,
                    config_options::parse(&json!([{
                        "id": "model", "name": "Model", "type": "select", "currentValue": model,
                        "options": [{"value": model, "name": model}]
                    }])),
                );
            }
            for active in [ClaudeCodeAcp, CodexAcp] {
                app.conv.settings.active_provider = active;
                let agent = app.chat_agent(key);
                assert!(!agent.options.is_empty());
                let ids = |kind| {
                    app.picker_models_for(kind, &agent)
                        .into_iter()
                        .map(|m| m.0)
                        .collect::<Vec<_>>()
                };
                assert_eq!(ids(CodexAcp), ["gpt-test"]);
                assert_eq!(ids(ClaudeCodeAcp), ["sonnet"]);
            }
        }
    }

    #[test]
    fn assistant_permissions_are_fixed_across_providers() {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        app.active_workspace_mut().root_path =
            crate::assistant::chats_dir().to_string_lossy().into_owned();
        for kind in [
            LlmProviderKind::Router,
            ClaudeCodeAcp,
            LlmProviderKind::OpenAi,
        ] {
            app.conv.settings.active_provider = kind;
            assert_eq!(permission(&app, &[]).unwrap().0, "Allow all");
            assert!(!app.conv.settings.provider(kind).allow_all_permissions);
        }
    }

    #[test]
    fn permission_state_supports_per_provider_allow_all_and_acp_without_mode() {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        app.conv.settings_page.open = false;
        app.conv.no_workspace = false;

        // ACP agent with no mode option still exposes Default / Allow all.
        app.conv.settings.active_provider = LlmProviderKind::OpenCodeAcp;
        assert_eq!(
            permission(&app, &[]).map(|(label, _, opt)| (label, opt.is_none())),
            Some(("Default".to_string(), true))
        );
        app.conv
            .settings
            .provider_mut(LlmProviderKind::OpenCodeAcp)
            .allow_all_permissions = true;
        assert_eq!(
            permission(&app, &[]).map(|(label, _, _)| label),
            Some("Allow all".to_string())
        );

        // Per-provider: another provider stays on its own mode.
        app.conv.settings.active_provider = ClaudeCodeAcp;
        let mode_opt = config_options::parse(&json!([{
            "id": "mode", "name": "Mode", "category": "mode", "type": "select",
            "currentValue": "default",
            "options": [
                {"value": "default", "name": "Ask permissions"},
                {"value": "bypassPermissions", "name": "Bypass permissions"}
            ]
        }]));
        assert_eq!(
            permission(&app, &mode_opt).map(|(label, _, _)| label),
            Some("Supervised".to_string())
        );
        assert_eq!(
            native_bypass_value(&mode_opt[0]).as_deref(),
            Some("bypassPermissions")
        );

        let copilot = config_options::parse(&json!([{
            "id": "mode", "name": "Mode", "category": "mode", "type": "select",
            "currentValue": "https://agentclientprotocol.com/protocol/session-modes#agent",
            "options": [
                {"value": "https://agentclientprotocol.com/protocol/session-modes#agent", "name": "Agent"},
                {"value": "https://agentclientprotocol.com/protocol/session-modes#yolo", "name": "Yolo"}
            ]
        }]));
        assert_eq!(
            native_bypass_value(&copilot[0]).as_deref(),
            Some("https://agentclientprotocol.com/protocol/session-modes#yolo")
        );

        app.conv
            .settings
            .provider_mut(ClaudeCodeAcp)
            .allow_all_permissions = true;
        assert_eq!(
            permission(&app, &mode_opt).map(|(label, _, opt)| (label, opt.is_some())),
            Some(("Allow all".to_string(), true))
        );
        assert_eq!(short_level("Allow all"), "All");
    }
}
