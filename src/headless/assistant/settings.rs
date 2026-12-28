//! The assistant's settings tools: `settings_list` / `settings_set` over every setting (see
//! [`crate::settings::registry`]), and `models_list` / `model_set` for which agent and model
//! new chats, the assistant itself, a project or one chat use.
//!
//! A change is saved like one made in Settings and announced as `settings_changed` with the
//! merge patch and `"origin": "assistant"`, so the desktop app takes it at once (see
//! `crate::app::assistant_settings`).

use super::*;
use crate::settings::LlmProviderKind;
use crate::settings::registry::{self, Change};

/// The provider, model and effort of a config, for the assistant to repeat to the user.
fn describe(config: &crate::model::SessionConfig) -> String {
    let mut text = format!("{} ({})", config.provider.label(), config.provider.slug());
    if !config.model_id.trim().is_empty() && !config.provider.is_pseudo() {
        text.push_str(&format!(", model {}", config.model_id));
    }
    if !config.effort.trim().is_empty() {
        text.push_str(&format!(", effort {}", config.effort));
    }
    text
}

fn changed_text(changes: &[Change]) -> String {
    if changes.is_empty() {
        return "Nothing changed: already set that way.".into();
    }
    let lines: Vec<String> = changes.iter().map(Change::line).collect();
    format!("Changed {}.", lines.join("; "))
}

impl Server {
    pub(super) fn assistant_settings_call(
        &mut self,
        tool: &str,
        args: &Value,
    ) -> Result<String, String> {
        match tool {
            crate::assistant::SETTINGS_LIST => Ok(registry::listing(
                &self.settings,
                crate::delegation::string_arg(args, "query"),
            )),
            crate::assistant::SETTINGS_SET => {
                let mut changes: Vec<(String, Value)> = match args.get("changes") {
                    Some(Value::Object(map)) => {
                        map.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
                    }
                    Some(Value::Null) | None => Vec::new(),
                    Some(_) => return Err("changes must be an object of key: value.".into()),
                };
                if let Some(key) = crate::delegation::string_arg(args, "key") {
                    let value = args.get("value").ok_or("value is required with key")?;
                    changes.push((key.to_string(), value.clone()));
                }
                let confirm = args["confirm"].as_bool() == Some(true);
                let changes = self.change_settings(&changes, confirm)?;
                Ok(changed_text(&changes))
            }
            crate::assistant::MODELS_LIST => Ok(self.models_text()),
            crate::assistant::MODEL_SET => self.model_set(args),
            other => Err(format!("unknown tool {other}")),
        }
    }

    /// Apply `changes` through the registry, save, and tell the clients what changed.
    pub(super) fn change_settings(
        &mut self,
        changes: &[(String, Value)],
        confirm: bool,
    ) -> Result<Vec<Change>, String> {
        let mut outcome = Err(String::from("Settings were not read."));
        self.try_update_settings(
            |settings| match registry::apply(settings, changes, confirm) {
                Ok(applied) => {
                    let changed = !applied.changes.is_empty();
                    outcome = Ok((applied.changes, applied.patch));
                    if changed {
                        *settings = applied.settings;
                    }
                    changed
                }
                Err(e) => {
                    outcome = Err(e);
                    false
                }
            },
        )?;
        let (changes, patch) = outcome?;
        if changes.iter().any(|c| {
            c.key == "active_provider"
                || c.key
                    == format!(
                        "providers.{}.model_id",
                        self.settings.active_provider.slug()
                    )
                || c.key == format!("providers.{}.effort", self.settings.active_provider.slug())
        }) {
            self.last_config = None;
        }
        if !crate::settings::patch::is_empty_patch(&patch) {
            self.notify_settings_patch(patch);
        }
        Ok(changes)
    }

    fn notify_settings_patch(&self, mut patch: Value) {
        // Merge patches replace arrays wholesale. Never broadcast connector arguments
        // or URLs, which may contain inline credentials. The local app shares our file.
        let reload_connectors = patch
            .as_object_mut()
            .and_then(|p| p.remove("mcp_servers"))
            .is_some();
        self.notify(
            "settings_changed",
            json!({"patch": patch, "origin": "assistant", "reload_connectors":reload_connectors}),
        );
    }

    /// The provider a name means, if it is set up and turned on here.
    fn usable_provider(&self, name: &str) -> Result<LlmProviderKind, String> {
        let kind = crate::delegation::parse_provider(name)
            .ok_or_else(|| format!("Unknown provider `{name}`. models_list shows them."))?;
        if !self.settings.is_provider_enabled(kind) {
            return Err(format!(
                "{} is turned off in Settings → Providers (disabled_providers).",
                kind.label()
            ));
        }
        if !self
            .settings
            .provider_is_configured(kind, &crate::oauth::load_oauth_store())
        {
            return Err(format!("{} is not set up in oxi.", kind.label()));
        }
        Ok(kind)
    }

    /// The assistant's current pick: its chat's, else the one for its next chat.
    fn assistant_config(&mut self) -> Option<crate::model::SessionConfig> {
        let root = assistant_root().ok()?;
        if let Some(id) = self.assistant_chat(&root)
            && self.load_chat(&root, &id).is_ok()
        {
            return Some(self.ensure_config(&id));
        }
        Some(self.default_config(&root))
    }

    fn models_text(&mut self) -> String {
        let oauth = crate::oauth::load_oauth_store();
        let settings = self.settings.clone();
        let mut out = format!(
            "New chats: {}\n",
            describe(&crate::model::SessionConfig::from_provider(
                settings.active_config()
            ))
        );
        if let Some(config) = self.assistant_config() {
            out.push_str(&format!("You (the assistant): {}\n", describe(&config)));
        }
        out.push_str("Ready providers (slug: default model, effort):\n");
        let (mut off, mut missing) = (Vec::new(), Vec::new());
        for kind in LlmProviderKind::ALL {
            if !settings.is_provider_enabled(kind) {
                off.push(kind.label());
            } else if !settings.provider_is_configured(kind, &oauth) {
                missing.push(kind.label());
            } else {
                let cfg = settings.provider(kind);
                let mut line = format!("- {} ({})", kind.label(), kind.slug());
                if !kind.is_pseudo() && !cfg.model_id.trim().is_empty() {
                    line.push_str(&format!(": {}", cfg.model_id));
                }
                if !cfg.effort.trim().is_empty() {
                    line.push_str(&format!(", effort {}", cfg.effort));
                }
                let models = crate::router::models::display_names(&settings, kind);
                if !models.is_empty() {
                    line.push_str(" — last advertised: ");
                    line.push_str(&models.into_keys().collect::<Vec<_>>().join(", "));
                }
                out.push_str(&line);
                out.push('\n');
            }
        }
        if !settings.favorite_models.is_empty() {
            out.push_str(&format!(
                "Starred: {}\n",
                settings.favorite_models.join(", ")
            ));
        }
        if !off.is_empty() {
            out.push_str(&format!("Turned off: {}\n", off.join(", ")));
        }
        if !missing.is_empty() {
            out.push_str(&format!("Not set up: {}\n", missing.join(", ")));
        }
        out.push_str(
            "Model ids go to the provider as given (Claude Code: opus, sonnet, haiku...; \
             Codex: gpt-5.5...). Router and Orchestrator pick models themselves. Change with \
             model_set.",
        );
        out
    }

    fn model_set(&mut self, args: &Value) -> Result<String, String> {
        let arg = |key: &str| crate::delegation::string_arg(args, key).map(str::to_string);
        let (model, effort) = (arg("model"), arg("effort"));
        let provider = arg("provider")
            .map(|name| self.usable_provider(&name))
            .transpose()?;
        if provider.is_none() && model.is_none() && effort.is_none() {
            return Err("Give provider, model or effort.".into());
        }
        if let Some(kind) = provider.filter(|k| k.is_pseudo())
            && model.is_some()
        {
            return Err(format!(
                "{} picks its models itself; give only the provider.",
                kind.label()
            ));
        }
        // What `chat.set_config` takes.
        let mut params = json!({});
        if let Some(kind) = provider {
            params["provider"] = json!(kind.slug());
        }
        if let Some(model) = &model {
            params["model"] = json!(model);
        }
        if let Some(effort) = &effort {
            params["effort"] = json!(effort);
        }
        match arg("target").as_deref().ok_or("target is required")? {
            "default" => {
                let kind = provider.unwrap_or(self.settings.active_provider);
                let slug = kind.slug();
                let mut changes = vec![("active_provider".to_string(), json!(slug))];
                if let Some(model) = model {
                    changes.push((format!("providers.{slug}.model_id"), json!(model)));
                }
                if let Some(effort) = effort {
                    changes.push((format!("providers.{slug}.effort"), json!(effort)));
                }
                let changes = self.change_settings(&changes, false)?;
                self.last_config = None;
                Ok(format!(
                    "{} New chats now use {}.",
                    changed_text(&changes),
                    describe(&crate::model::SessionConfig::from_provider(
                        self.settings.provider(kind)
                    ))
                ))
            }
            "assistant" => {
                if provider == Some(LlmProviderKind::Orchestrator) {
                    return Err("The Orchestrator cannot run the assistant.".into());
                }
                let root = assistant_root()?;
                params["root"] = json!(root);
                if let Some(id) = self.assistant_chat(&root) {
                    params["chat"] = json!(id);
                }
                self.set_config(&params)?;
                let config = self
                    .assistant_config()
                    .ok_or("The assistant has no chat yet.")?;
                Ok(format!(
                    "You now run on {} from your next turn.",
                    describe(&config)
                ))
            }
            "chat" => {
                let id = arg("chat").ok_or("chat is required for target chat")?;
                let (file, root) = self.chat_location(&id)?;
                params["root"] = json!(root);
                params["chat"] = json!(file);
                if crate::assistant::is_chats_dir(&root) {
                    return Err("Use target assistant for your own chat.".into());
                }
                self.set_config_scoped(&params, false)?;
                let config = self.ensure_config(&file);
                let title = self.chats[&file].session.title.clone();
                Ok(format!(
                    "Chat \"{title}\" uses {} from its next turn.",
                    describe(&config)
                ))
            }
            "project" => {
                let project = self.find_project(
                    &arg("project").ok_or("project is required for target project")?,
                )?;
                self.set_project_agent(&project, provider, model, effort)
            }
            other => Err(format!(
                "Unknown target `{other}`: default, assistant, project or chat."
            )),
        }
    }

    /// The agent new chats in `project` start on (`acp_workspace_preferences`, as the app
    /// remembers a pick there).
    fn set_project_agent(
        &mut self,
        project: &Project,
        provider: Option<LlmProviderKind>,
        model: Option<String>,
        effort: Option<String>,
    ) -> Result<String, String> {
        let root = project.root.clone();
        let current = self.settings.acp_workspace_preferences.get(&root).cloned();
        let kind = provider
            .or(current.as_ref().map(|p| p.config.provider))
            .ok_or("Say which provider the project should use.")?;
        if !kind.is_acp() {
            return Err(format!(
                "A project's own default can only be a coding agent (Claude Code, Codex, Cursor...), \
                 not {}. Use target default for {} everywhere.",
                kind.label(),
                kind.label()
            ));
        }
        let mut preference = current
            .filter(|p| p.config.provider == kind)
            .unwrap_or_else(|| crate::settings::AcpWorkspacePreference {
                config: crate::model::SessionConfig::from_provider(self.settings.provider(kind)),
                plan_mode: false,
            });
        if let Some(model) = model {
            preference.config.model_id = model;
        }
        if let Some(effort) = effort {
            preference.config.effort = effort;
        }
        let config = preference.config.clone();
        let patch = json!({"acp_workspace_preferences": {root.clone(): preference.clone()}});
        let changed = self.try_update_settings(|settings| {
            let entry = settings.acp_workspace_preferences.get(&root);
            if entry == Some(&preference) {
                return false;
            }
            settings
                .acp_workspace_preferences
                .insert(root.clone(), preference);
            true
        })?;
        if changed {
            self.notify_settings_patch(patch);
        }
        Ok(format!(
            "New chats in {} now start on {}. When you start_work there, pass provider \"{}\" \
             to use it too.",
            project.name,
            describe(&config),
            kind.slug()
        ))
    }

    /// A chat's session file and its project's folder, from the id `list_chats` gives.
    pub(in crate::headless) fn chat_location(
        &mut self,
        id: &str,
    ) -> Result<(String, String), String> {
        let id = id.trim().trim_matches(['[', ']']);
        let file = session_store::all_session_files(None)
            .into_iter()
            .map(|(file, _)| file)
            .find(|file| file == id || short_id(file) == id)
            .ok_or_else(|| format!("No chat with id `{id}`."))?;
        let folder = Path::new(&file).parent();
        // Session files are kept per project; the project's folder is needed to run there.
        let gone = session_store::removed_worktree_of(&file);
        let root = match (self.chats.get(&file), gone) {
            (_, Some(gone)) if gone.project.is_dir() => gone.project.to_string_lossy().to_string(),
            (Some(chat), _) => chat.root.clone(),
            (None, _) => self
                .list_workspaces()
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|w| w["path"].as_str())
                .find(|root| Some(session_store::workspace_session_dir(root).as_path()) == folder)
                .map(str::to_string)
                .or_else(|| {
                    let assistant = assistant_root().ok()?;
                    (Some(session_store::workspace_session_dir(&assistant).as_path()) == folder)
                        .then_some(assistant)
                })
                .ok_or("The folder of that chat's project is gone.")?,
        };
        Ok((file, root))
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::test_server;
    use super::*;

    #[test]
    fn settings_tool_requires_boolean_confirmation_and_is_atomic() {
        let mut server = test_server();
        server.settings.require_bash_approval = true;
        server.settings.notify_in_background = true;
        let mut args = json!({"changes":{"require_bash_approval":false,"notify_in_background":false}, "confirm":"true"});
        assert!(
            server
                .assistant_settings_call(crate::assistant::SETTINGS_SET, &args)
                .is_err()
        );
        assert!(server.settings.notify_in_background);
        args["confirm"] = json!(true);
        server
            .assistant_settings_call(crate::assistant::SETTINGS_SET, &args)
            .unwrap();
        assert!(!server.settings.notify_in_background);
        assert!(!server.settings.require_bash_approval);
    }

    #[test]
    fn chat_choice_persists_without_changing_the_default() {
        let mut server = test_server();
        let root = crate::app_dirs::test_root().join("assistant-model-scope");
        std::fs::create_dir_all(&root).unwrap();
        let root = root.to_string_lossy().to_string();
        let initial = server.default_config(&root);
        let mut session = empty_session("Chat".into(), initial.clone());
        session.messages.push(ChatMessage::user("test", &[]));
        session_store::save_session_messages(&root, &mut session).unwrap();
        let file = session.session_file.unwrap();
        server.load_chat(&root, &file).unwrap();
        server
            .model_set(&json!({"target":"chat","chat":file,"model":"one-chat"}))
            .unwrap();
        assert_eq!(
            session_store::load_session(&file)
                .unwrap()
                .config
                .unwrap()
                .model_id,
            "one-chat"
        );
        assert_eq!(server.default_config(&root), initial);
    }

    #[test]
    fn project_and_global_defaults_are_separate() {
        let mut server = test_server();
        let project = Project {
            root: "/project".into(),
            name: "project".into(),
            modified: None,
            chats: 0,
        };
        server.last_config = Some(crate::model::SessionConfig::from_provider(
            server.settings.active_config(),
        ));
        server
            .set_project_agent(
                &project,
                Some(LlmProviderKind::CodexAcp),
                Some("project-model".into()),
                None,
            )
            .unwrap();
        assert_eq!(
            server.default_config(&project.root).model_id,
            "project-model"
        );
        server
            .model_set(&json!({"target":"default","model":"global-model"}))
            .unwrap();
        assert_eq!(server.default_config("/other").model_id, "global-model");
        assert_eq!(
            server.default_config(&project.root).model_id,
            "project-model"
        );
    }
}
