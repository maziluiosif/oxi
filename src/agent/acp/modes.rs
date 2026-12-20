//! Session modes: putting the agent into its own plan mode for oxi's plan-mode turns.
//!
//! Agents expose plan mode differently: Claude Code as a `plan` value of its `mode` config
//! option, Codex as a `plan` value of its `collaboration_mode` option, Copilot CLI as a mode URL
//! ending in `#plan`, older adapters through the legacy `modes` / `session/set_mode` pair. Whichever is advertised is switched; when none
//! is, the caller falls back to asking for a plan in the prompt.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::process::ChildStdin;
use tokio::sync::Mutex as AsyncMutex;

use super::{Pending, request};

const PLAN: &str = "plan";

/// `plan`, or a mode URL whose fragment is `plan` (Copilot CLI's
/// `https://agentclientprotocol.com/protocol/session-modes#plan`).
pub(super) fn is_plan(value: &str) -> bool {
    value == PLAN || value.rsplit_once('#').is_some_and(|(_, mode)| mode == PLAN)
}

/// Mode state as the agent last reported it. Shared with the reader task, which applies
/// `config_option_update` / `current_mode_update` notifications.
#[derive(Default)]
pub(super) struct ModeState {
    /// Latest `configOptions` array.
    config_options: Value,
    /// Legacy `modes` object (`currentModeId`, `availableModes`).
    modes: Value,
    /// Value oxi replaced when it switched the agent into plan mode, restored on the next
    /// regular turn.
    restore: Option<String>,
    /// The user put the agent into plan mode themselves (an agent slash command), so regular
    /// turns leave it there.
    user_plan: bool,
    /// (oxi session key, launch command) the options are published under for the composer.
    owner: Option<(String, String)>,
}

pub(super) type SharedModes = Arc<Mutex<ModeState>>;

/// Where an agent's plan mode lives.
#[derive(Debug, PartialEq)]
enum PlanSwitch {
    Config {
        id: String,
        current: String,
        values: Vec<String>,
    },
    Legacy {
        current: String,
        ids: Vec<String>,
    },
}

/// The agent's own spelling of its plan value.
fn plan_value(values: &[String]) -> Option<&str> {
    values.iter().map(String::as_str).find(|v| is_plan(v))
}

impl PlanSwitch {
    fn current(&self) -> &str {
        match self {
            Self::Config { current, .. } | Self::Legacy { current, .. } => current,
        }
    }

    fn values(&self) -> &[String] {
        match self {
            Self::Config { values, .. } => values,
            Self::Legacy { ids, .. } => ids,
        }
    }

    fn in_plan(&self) -> bool {
        is_plan(self.current())
    }

    /// Where a regular turn goes back to when nothing was recorded: `default` when offered,
    /// else the first non-plan value.
    fn fallback(&self) -> Option<String> {
        let values = self.values();
        values
            .iter()
            .find(|v| *v == "default")
            .or_else(|| values.iter().find(|v| !is_plan(v)))
            .cloned()
    }
}

impl ModeState {
    pub(super) fn new(config_options: Value, modes: Value) -> Self {
        Self {
            config_options,
            modes,
            ..Self::default()
        }
    }

    /// Publish the options for the composer under this session, now and on every change.
    pub(super) fn published_as(mut self, session_key: &str, command_line: &str) -> Self {
        self.owner = Some((session_key.to_owned(), command_line.to_owned()));
        self.publish();
        self
    }

    fn publish(&self) {
        if let Some((key, command_line)) = &self.owner {
            let options = with_legacy_mode_option(&self.config_options, &self.modes);
            super::config_options::publish(key, command_line, &options);
        }
    }

    /// Active permission mode reported by the agent (from `configOptions`, or legacy `modes`
    /// when no permission `configOption` exists). While in `plan`, returns the mode saved to
    /// restore if any.
    pub(super) fn current_permission_mode(&self) -> Option<String> {
        if let Some(option) = config_permission_mode_option(&self.config_options) {
            let current = option["currentValue"].as_str().unwrap_or("");
            if !is_plan(current) {
                return (!current.is_empty()).then(|| current.to_owned());
            }
            return self.restore.clone().filter(|m| !is_plan(m));
        }
        let current = self.modes["currentModeId"].as_str().unwrap_or("");
        if !is_plan(current) {
            return (!current.is_empty()).then(|| current.to_owned());
        }
        self.restore.clone().filter(|m| !is_plan(m))
    }

    fn set_options(&mut self, options: Value) {
        self.config_options = options;
        self.publish();
    }

    pub(super) fn apply_notification(&mut self, update: &Value) {
        match update["sessionUpdate"].as_str() {
            Some("config_option_update") => {
                if let Some(options) = update.get("configOptions").filter(|v| v.is_array()) {
                    self.set_options(options.clone());
                }
            }
            Some("current_mode_update") => {
                if let (Some(id), Some(modes)) =
                    (update["currentModeId"].as_str(), self.modes.as_object_mut())
                {
                    modes.insert("currentModeId".into(), json!(id));
                    self.publish();
                }
            }
            _ => return,
        }
        if self.plan_switch().is_none_or(|s| !s.in_plan()) {
            self.restore = None;
            self.user_plan = false;
        }
    }

    /// After a turn that ran an agent slash command: a plan mode it turned on is the user's.
    pub(super) fn note_user_command(&mut self) {
        if self.plan_switch().is_some_and(|s| s.in_plan()) && self.restore.is_none() {
            self.user_plan = true;
        }
    }

    fn plan_switch(&self) -> Option<PlanSwitch> {
        let option = self.config_options.as_array().and_then(|options| {
            options.iter().find(|o| {
                let category = o["category"].as_str().or(o["id"].as_str());
                matches!(category, Some("mode" | "collaboration_mode"))
                    && plan_value(&option_values(o)).is_some()
            })
        });
        if let Some(option) = option {
            return Some(PlanSwitch::Config {
                id: option["id"].as_str()?.to_owned(),
                current: option["currentValue"].as_str().unwrap_or("").to_owned(),
                values: option_values(option),
            });
        }
        let ids: Vec<String> = self.modes["availableModes"]
            .as_array()?
            .iter()
            .filter_map(|m| m["id"].as_str().map(str::to_owned))
            .collect();
        plan_value(&ids).is_some().then(|| PlanSwitch::Legacy {
            current: self.modes["currentModeId"]
                .as_str()
                .unwrap_or("")
                .to_owned(),
            ids,
        })
    }

    /// The value to switch to for a turn, if any, and what to restore afterwards.
    fn plan_target(&self, plan_mode: bool) -> Option<(PlanSwitch, String, Option<String>)> {
        let switch = self.plan_switch()?;
        let current = switch.current().to_owned();
        if plan_mode {
            if switch.in_plan() {
                return None;
            }
            let restore = Some(current)
                .filter(|c| !c.is_empty())
                .or_else(|| switch.fallback());
            let plan = plan_value(switch.values())?.to_owned();
            return Some((switch, plan, restore));
        }
        if !switch.in_plan() || self.user_plan {
            return None;
        }
        let target = self.restore.clone().or_else(|| switch.fallback())?;
        Some((switch, target, None))
    }
}

fn config_permission_mode_option(config_options: &Value) -> Option<&Value> {
    config_options.as_array()?.iter().find(|o| {
        let kind = o["category"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| o["id"].as_str())
            .unwrap_or("");
        super::config_options::is_permission_mode_kind(kind) && o["options"].is_array()
    })
}

pub(super) fn has_config_permission_mode(config_options: &Value) -> bool {
    config_permission_mode_option(config_options).is_some()
}

fn legacy_mode_ids(modes: &Value) -> Vec<String> {
    modes["availableModes"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|m| {
                    m["id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Expose legacy ACP `modes` (`availableModes` / `currentModeId`) as a synthetic `mode` config
/// option when the agent does not already advertise a permission mode in `configOptions`.
pub(super) fn with_legacy_mode_option(config_options: &Value, modes: &Value) -> Value {
    if has_config_permission_mode(config_options) {
        return config_options.clone();
    }
    let Some(available) = modes["availableModes"].as_array().filter(|a| !a.is_empty()) else {
        return config_options.clone();
    };
    let current = modes["currentModeId"].as_str().unwrap_or_default();
    let options: Vec<Value> = available
        .iter()
        .filter_map(|m| {
            let id = m["id"].as_str().filter(|s| !s.is_empty())?;
            let name = m["name"].as_str().filter(|s| !s.is_empty()).unwrap_or(id);
            let description = m["description"].as_str().unwrap_or_default();
            Some(json!({ "value": id, "name": name, "description": description }))
        })
        .collect();
    if options.is_empty() {
        return config_options.clone();
    }
    let mut merged = config_options.as_array().cloned().unwrap_or_default();
    merged.push(json!({
        "id": "mode",
        "name": "Mode",
        "description": "Session permission mode",
        "category": "mode",
        "type": "select",
        "currentValue": current,
        "options": options,
    }));
    Value::Array(merged)
}

/// Restore a remembered permission mode on a legacy ACP adapter using `session/set_mode`.
pub(super) async fn restore_legacy_mode(
    stdin: &Arc<AsyncMutex<ChildStdin>>,
    next_id: &Arc<std::sync::atomic::AtomicI64>,
    pending: &Pending,
    session_id: &str,
    config_options: &Value,
    modes: &mut Value,
    previous: &[super::config_options::AcpConfigOption],
) {
    if has_config_permission_mode(config_options) {
        return;
    }
    let ids = legacy_mode_ids(modes);
    let current = modes["currentModeId"].as_str().unwrap_or("");
    let target = previous.iter().find_map(|opt| {
        if opt.id != "mode" {
            return None;
        }
        let super::config_options::AcpConfigKind::Select { current: was, .. } = &opt.kind else {
            return None;
        };
        (!was.is_empty() && !is_plan(was) && was != current && ids.contains(was))
            .then(|| was.clone())
    });
    let Some(mode_id) = target else {
        return;
    };
    match request(
        stdin,
        next_id,
        pending,
        "session/set_mode",
        json!({ "sessionId": session_id, "modeId": mode_id }),
    )
    .await
    {
        Ok(_) => {
            if let Some(obj) = modes.as_object_mut() {
                obj.insert("currentModeId".into(), json!(mode_id));
            }
        }
        Err(e) => log::warn!("could not restore legacy ACP mode {mode_id}: {e}"),
    }
}

fn option_values(option: &Value) -> Vec<String> {
    option["options"]
        .as_array()
        .map(|values| {
            values
                .iter()
                .filter_map(|v| v["value"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// Switch the agent into its plan mode for a plan-mode turn, or back out of the one oxi put it
/// in for a regular turn. Returns whether the agent is in its own plan mode for this turn; when
/// it is not, the caller asks for a plan in the prompt instead.
pub(super) async fn sync_plan_mode(
    stdin: &Arc<AsyncMutex<ChildStdin>>,
    next_id: &Arc<std::sync::atomic::AtomicI64>,
    pending: &Pending,
    session_id: &str,
    modes: &SharedModes,
    plan_mode: bool,
) -> bool {
    let lock = || modes.lock().unwrap_or_else(|e| e.into_inner());
    let target = lock().plan_target(plan_mode);
    let Some((switch, value, restore)) = target else {
        return plan_mode && lock().plan_switch().is_some();
    };
    let result = match &switch {
        PlanSwitch::Config { id, .. } => request(
            stdin,
            next_id,
            pending,
            "session/set_config_option",
            json!({ "sessionId": session_id, "configId": id, "value": value }),
        )
        .await
        .map(|res| {
            let mut state = lock();
            match res.get("configOptions").filter(|v| v.is_array()) {
                Some(options) => state.set_options(options.clone()),
                None => {
                    set_config_value(&mut state.config_options, id, &json!(value));
                    state.publish();
                }
            }
        }),
        PlanSwitch::Legacy { .. } => request(
            stdin,
            next_id,
            pending,
            "session/set_mode",
            json!({ "sessionId": session_id, "modeId": value }),
        )
        .await
        .map(|_| {
            let mut state = lock();
            if let Some(modes) = state.modes.as_object_mut() {
                modes.insert("currentModeId".into(), json!(value));
            }
            state.publish();
        }),
    };
    match result {
        Ok(()) => {
            let mut state = lock();
            state.restore = restore;
            state.user_plan = false;
            plan_mode
        }
        Err(e) => {
            log::warn!("could not switch the ACP agent to mode {value}: {e}");
            false
        }
    }
}

/// Set one of the agent's config options because the user picked a value in the composer.
pub(super) async fn set_user_option(
    stdin: &Arc<AsyncMutex<ChildStdin>>,
    next_id: &Arc<std::sync::atomic::AtomicI64>,
    pending: &Pending,
    session_id: &str,
    modes: &SharedModes,
    id: &str,
    value: Value,
) -> Result<(), String> {
    let use_legacy_mode = {
        let state = modes.lock().unwrap_or_else(|e| e.into_inner());
        id == "mode"
            && !has_config_permission_mode(&state.config_options)
            && !legacy_mode_ids(&state.modes).is_empty()
    };
    if use_legacy_mode {
        let mode_id = value
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Legacy mode value must be a non-empty string".to_string())?;
        let res = request(
            stdin,
            next_id,
            pending,
            "session/set_mode",
            json!({ "sessionId": session_id, "modeId": mode_id }),
        )
        .await;
        let mut state = modes.lock().unwrap_or_else(|e| e.into_inner());
        match res {
            Ok(_) => {
                if let Some(obj) = state.modes.as_object_mut() {
                    obj.insert("currentModeId".into(), json!(mode_id));
                }
                if state
                    .plan_switch()
                    .is_some_and(|s| matches!(s, PlanSwitch::Legacy { .. }))
                {
                    state.restore = None;
                    state.user_plan = is_plan(mode_id);
                }
                state.publish();
                return Ok(());
            }
            Err(e) => {
                state.publish();
                return Err(e);
            }
        }
    }
    let res = request(
        stdin,
        next_id,
        pending,
        "session/set_config_option",
        config_value_params(session_id, id, &value),
    )
    .await;
    let mut state = modes.lock().unwrap_or_else(|e| e.into_inner());
    match res {
        Ok(res) => {
            match res.get("configOptions").filter(|v| v.is_array()) {
                Some(options) => state.set_options(options.clone()),
                None => {
                    set_config_value(&mut state.config_options, id, &value);
                    state.publish();
                }
            }
            // A mode the user picked is theirs: plan stays on for regular turns, anything else
            // ends what oxi had switched.
            if state.plan_switch().is_some_and(
                |s| matches!(&s, PlanSwitch::Config { id: plan_id, .. } if plan_id == id),
            ) {
                state.restore = None;
                state.user_plan = value.as_str().is_some_and(is_plan);
            }
            Ok(())
        }
        Err(e) => {
            // Put the agent's actual value back in the composer.
            state.publish();
            Err(e)
        }
    }
}

/// `session/set_config_option` params; boolean values must be tagged `type: "boolean"`, or
/// the agent rejects them as an invalid select value.
pub(super) fn config_value_params(session_id: &str, id: &str, value: &Value) -> Value {
    let mut params = json!({ "sessionId": session_id, "configId": id, "value": value });
    if value.is_boolean() {
        params["type"] = json!("boolean");
    }
    params
}

pub(super) fn set_config_value(options: &mut Value, id: &str, value: &Value) {
    if let Some(option) = options
        .as_array_mut()
        .and_then(|opts| opts.iter_mut().find(|o| o["id"].as_str() == Some(id)))
    {
        option["currentValue"] = value.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boolean_option_values_are_tagged() {
        let on = config_value_params("s", "fast_mode", &json!(true));
        assert_eq!(on["type"], "boolean");
        assert_eq!(on["value"], true);
        let model = config_value_params("s", "model", &json!("opus"));
        assert!(model.get("type").is_none());
    }

    fn claude_options(current: &str) -> Value {
        json!([
            {"id": "model", "category": "model", "currentValue": "opus",
             "options": [{"value": "opus"}, {"value": "sonnet"}]},
            {"id": "mode", "category": "mode", "currentValue": current,
             "options": [{"value": "default"}, {"value": "acceptEdits"}, {"value": "plan"}]}
        ])
    }

    fn codex_options(collab: &str) -> Value {
        json!([
            {"id": "mode", "category": "mode", "currentValue": "agent",
             "options": [{"value": "read-only"}, {"value": "agent"}]},
            {"id": "collaboration_mode", "category": "collaboration_mode", "currentValue": collab,
             "options": [{"value": "default"}, {"value": "plan"}]}
        ])
    }

    #[test]
    fn finds_claude_and_codex_plan_options() {
        let claude = ModeState::new(claude_options("acceptEdits"), Value::Null);
        let (switch, value, restore) = claude.plan_target(true).unwrap();
        assert!(matches!(switch, PlanSwitch::Config { ref id, .. } if id == "mode"));
        assert_eq!(value, "plan");
        assert_eq!(restore.as_deref(), Some("acceptEdits"));

        let codex = ModeState::new(codex_options("default"), Value::Null);
        let (switch, _, restore) = codex.plan_target(true).unwrap();
        assert!(matches!(switch, PlanSwitch::Config { ref id, .. } if id == "collaboration_mode"));
        assert_eq!(restore.as_deref(), Some("default"));
    }

    #[test]
    fn copilot_plan_mode_is_a_mode_url() {
        const URL: &str = "https://agentclientprotocol.com/protocol/session-modes";
        let options = |current: &str| {
            json!([{"id": "mode", "category": "mode", "currentValue": format!("{URL}#{current}"),
                    "options": [{"value": format!("{URL}#agent")}, {"value": format!("{URL}#plan")},
                                {"value": format!("{URL}#autopilot")}]}])
        };
        let mut copilot = ModeState::new(options("agent"), Value::Null);
        let (_, value, restore) = copilot.plan_target(true).unwrap();
        assert_eq!(value, format!("{URL}#plan"));
        assert_eq!(restore, Some(format!("{URL}#agent")));

        copilot.set_options(options("plan"));
        assert!(copilot.plan_target(true).is_none());
        copilot.restore = Some(format!("{URL}#agent"));
        let (_, value, _) = copilot.plan_target(false).unwrap();
        assert_eq!(value, format!("{URL}#agent"));
        assert!(!is_plan(&format!("{URL}#autopilot")));
    }

    #[test]
    fn legacy_modes_and_agents_without_plan_mode() {
        let legacy = ModeState::new(
            Value::Null,
            json!({"currentModeId": "ask", "availableModes": [{"id": "ask"}, {"id": "plan"}]}),
        );
        let (switch, value, restore) = legacy.plan_target(true).unwrap();
        assert!(matches!(switch, PlanSwitch::Legacy { .. }));
        assert_eq!((value.as_str(), restore.as_deref()), ("plan", Some("ask")));

        let none = ModeState::new(
            json!([{"id": "mode", "category": "mode", "currentValue": "agent",
                    "options": [{"value": "agent"}]}]),
            Value::Null,
        );
        assert!(none.plan_switch().is_none());
        assert!(none.plan_target(true).is_none());
    }

    #[test]
    fn regular_turn_restores_only_what_oxi_switched() {
        let mut state = ModeState::new(claude_options("plan"), Value::Null);
        state.restore = Some("acceptEdits".into());
        let (_, value, _) = state.plan_target(false).unwrap();
        assert_eq!(value, "acceptEdits");

        // Already planning and plan mode wanted: nothing to do.
        assert!(state.plan_target(true).is_none());

        // The user turned plan mode on through a slash command: regular turns keep it.
        let mut user = ModeState::new(claude_options("plan"), Value::Null);
        user.note_user_command();
        assert!(user.plan_target(false).is_none());

        // A resumed session that came back in plan mode without a record goes to `default`.
        let resumed = ModeState::new(claude_options("plan"), Value::Null);
        assert_eq!(resumed.plan_target(false).unwrap().1, "default");
    }

    #[test]
    fn notifications_track_the_current_mode() {
        let mut state = ModeState::new(
            Value::Null,
            json!({"currentModeId": "default", "availableModes": [{"id": "default"}, {"id": "plan"}]}),
        );
        state.apply_notification(
            &json!({"sessionUpdate": "current_mode_update", "currentModeId": "plan"}),
        );
        assert_eq!(state.plan_switch().unwrap().current(), "plan");

        state.restore = Some("default".into());
        state.apply_notification(&json!({
            "sessionUpdate": "config_option_update",
            "configOptions": claude_options("acceptEdits"),
        }));
        // Leaving plan mode (here: the agent approved its own plan) forgets the restore value.
        assert_eq!(state.plan_switch().unwrap().current(), "acceptEdits");
        assert!(state.restore.is_none());
    }

    #[test]
    fn legacy_modes_are_exposed_and_tracked_as_permission_mode() {
        let legacy = json!({
            "currentModeId": "ask",
            "availableModes": [
                {"id": "ask", "name": "Ask", "description": "Prompt before changes"},
                {"id": "auto_edit", "name": "Auto edit"},
                {"id": "plan", "name": "Plan"}
            ]
        });
        let merged = with_legacy_mode_option(&Value::Null, &legacy);
        let arr = merged.as_array().unwrap();
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["id"], "mode");
        assert_eq!(arr[0]["category"], "mode");
        assert_eq!(arr[0]["currentValue"], "ask");
        assert_eq!(arr[0]["options"].as_array().unwrap().len(), 3);

        // Existing configOptions permission mode wins over legacy `modes`.
        let native = claude_options("acceptEdits");
        assert_eq!(with_legacy_mode_option(&native, &legacy), native);

        let mut state = ModeState::new(Value::Null, legacy);
        assert_eq!(state.current_permission_mode().as_deref(), Some("ask"));
        state.restore = Some("ask".into());
        state.apply_notification(
            &json!({"sessionUpdate": "current_mode_update", "currentModeId": "plan"}),
        );
        assert_eq!(state.current_permission_mode().as_deref(), Some("ask"));
        state.apply_notification(
            &json!({"sessionUpdate": "current_mode_update", "currentModeId": "auto_edit"}),
        );
        assert_eq!(
            state.current_permission_mode().as_deref(),
            Some("auto_edit")
        );
    }
}
