//! A client may explicitly direct start_work to another connected machine.
//! No workspace content travels. A durable request id prevents replay on lost replies.
use super::*;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Routes {
    target: Option<(String, Instant)>,
}
fn directory() -> PathBuf {
    crate::assistant::data_dir().join("routes")
}
fn persist(path: &Path, value: &Value) -> Result<(), String> {
    std::fs::create_dir_all(directory()).map_err(|e| e.to_string())?;
    crate::fsutil::write_atomic(path, value.to_string().as_bytes()).map_err(|e| e.to_string())
}
fn pending() -> Result<BTreeMap<String, Value>, String> {
    match std::fs::read(directory().join("outgoing.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
        Err(e) => Err(e.to_string()),
    }
}
fn valid(token: &str) -> bool {
    token.len() == 32 && token.bytes().all(|c| c.is_ascii_hexdigit())
}
pub(in crate::headless) fn token_for(parent: &str) -> Option<&str> {
    parent
        .strip_prefix("mem:assistant-route-")
        .filter(|s| valid(s))
}
pub(in crate::headless) fn finish(token: &str, text: &str) -> Result<(), String> {
    persist(&directory().join(token), &json!({"report":text}))
}
impl Routes {
    pub(super) fn advertise(
        &mut self,
        target: Option<&str>,
    ) -> Result<BTreeMap<String, Value>, String> {
        self.target = target.map(|t| (t.into(), Instant::now()));
        pending()
    }
    pub(super) fn target(&self) -> Option<&str> {
        self.target
            .as_ref()
            .filter(|(_, t)| t.elapsed() < Duration::from_secs(30))
            .map(|(h, _)| h.as_str())
    }
    pub(super) fn enqueue(&self, args: &Value) -> Result<String, String> {
        let target = self.target().ok_or("Task server disconnected")?;
        let mut requests = pending()?;
        let id = crate::model::new_message_id();
        requests.insert(id.clone(), json!({"target":target,"args":args,"id":id}));
        persist(&directory().join("outgoing.json"), &json!(requests))?;
        Ok(format!(
            "Queued task {id} for {target}. The desktop will relay the final report."
        ))
    }
}
impl Server {
    pub(in crate::headless) fn assistant_route(
        &mut self,
        method: &str,
        params: &Value,
    ) -> Result<Value, String> {
        let id = str_param(params, "id")?;
        if !valid(&id) {
            return Err("Invalid task token".into());
        }
        let root = assistant_root()?;
        if method == "assistant.route_report" {
            let mut queue = pending()?;
            let Some(request) = queue.remove(&id) else {
                return Ok(json!({}));
            };
            let text = str_param(params, "report")?;
            let mut prompt = json!({"root":root,"requestId":id,"text":format!("{}\n\nTask host: {}",text,request["target"].as_str().unwrap_or_default())});
            if let Some(chat) = self.assistant_chat(&root) {
                if self.chat_is_busy(&chat) {
                    return Err("Waiting for assistant".into());
                }
                prompt["chat"] = json!(chat);
            }
            self.send_prompt(&prompt)?;
            persist(&directory().join("outgoing.json"), &json!(queue))?;
            return Ok(json!({}));
        }
        let path = directory().join(&id);
        if path.try_exists().map_err(|e| e.to_string())? {
            return serde_json::from_slice(&std::fs::read(path).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string());
        }
        let args = &params["args"];
        let project = self.find_project(&str_param(args, "project")?)?;
        let config = self.work_config(&project.root, args)?;
        let prompt = str_param(args, "prompt")?;
        let title = args["title"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| crate::model::make_session_title(&prompt));
        let work = AssistantWork {
            root: project.root,
            config,
            title,
            prompt: work_prompt(&prompt),
            worktree: args["worktree"].as_bool().unwrap_or_default(),
            existing: None,
        };
        let parent = format!("mem:assistant-route-{id}");
        let session = empty_session("Routed task".into(), self.default_config(&root));
        let dir =
            crate::delegation::dir_for(&acp_session_key_for(&parent, session.config.as_ref()));
        persist(&path, &json!({"pending":true}))?;
        self.chats.insert(parent.clone(), Chat::new(root, session));
        let result = self.start_assistant_task(&dir, work);
        self.chats.remove(&parent);
        if let Err(e) = result {
            let text = format!("[Work finished] Could not start task: {e}");
            finish(&id, &text)?;
            return Ok(json!({"report":text}));
        }
        Ok(json!({"pending":true}))
    }
}
