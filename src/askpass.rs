//! `oxi askpass "<prompt>"`: ask the person at the oxi window for a password and hand it
//! straight to the program that needs it.
//!
//! Agents run commands that sometimes want a secret (a vault master password, `sudo`, an ssh
//! key passphrase). The secret must not pass through the agent, so it never shows up in the
//! chat, the logs or a command line. Instead the command asks oxi for it:
//!
//! ```sh
//! SUDO_ASKPASS="oxi askpass" sudo -A true
//! SSH_ASKPASS="oxi askpass" SSH_ASKPASS_REQUIRE=force ssh host
//! BW_PASSWORD="$(oxi askpass 'Bitwarden master password')" bw unlock --raw --passwordenv BW_PASSWORD
//! ```
//!
//! The CLI posts the prompt to the running GUI over the authenticated localhost bridge
//! (`browser::ipc`, path [`BRIDGE_PATH`]). The GUI shows a masked dialog; the answer goes back
//! in the HTTP response and the CLI prints it on stdout for the calling program only. Nothing
//! is stored. Cancel, timeout or no GUI exits non-zero with nothing on stdout.

use std::collections::VecDeque;
use std::io::Write as _;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::theme::*;

pub const SUBCOMMAND: &str = "askpass";
/// Bridge path for password requests. Kept apart from the browser tool path so a forwarded
/// MCP tool call can never reach it (its answer would land in the agent's transcript).
pub(crate) const BRIDGE_PATH: &str = "/askpass";
/// How long the dialog waits for an answer before the request fails.
pub(crate) const ANSWER_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_PROMPT_CHARS: usize = 300;

struct Pending {
    id: u64,
    prompt: String,
    requester: String,
    asked_at: Instant,
    reply: Option<oneshot::Sender<Option<String>>>,
}

#[derive(Default)]
struct Queue {
    next_id: u64,
    items: VecDeque<Pending>,
}

fn queue() -> &'static Mutex<Queue> {
    static Q: OnceLock<Mutex<Queue>> = OnceLock::new();
    Q.get_or_init(Default::default)
}

fn repaint_ctx() -> &'static Mutex<Option<egui::Context>> {
    static CTX: OnceLock<Mutex<Option<egui::Context>>> = OnceLock::new();
    CTX.get_or_init(Default::default)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn clean_text(raw: &str, max: usize) -> String {
    let text: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max)
        .collect();
    text.trim().to_string()
}

/// Queue a password request for the GUI and wait for the person's answer.
/// `Ok(None)` means they cancelled.
pub(crate) async fn request(prompt: &str, requester: &str) -> Result<Option<String>, String> {
    let (tx, rx) = oneshot::channel();
    let id = {
        let mut q = lock(queue());
        q.next_id += 1;
        let id = q.next_id;
        let prompt = clean_text(prompt, MAX_PROMPT_CHARS);
        q.items.push_back(Pending {
            id,
            prompt: if prompt.is_empty() {
                "Password:".to_string()
            } else {
                prompt
            },
            requester: clean_text(requester, 120),
            asked_at: Instant::now(),
            reply: Some(tx),
        });
        id
    };
    if let Some(ctx) = lock(repaint_ctx()).as_ref() {
        ctx.request_repaint();
    }
    let answer = tokio::time::timeout(ANSWER_TIMEOUT, rx).await;
    // Whatever happened, the dialog for this request must go.
    lock(queue()).items.retain(|p| p.id != id);
    if let Some(ctx) = lock(repaint_ctx()).as_ref() {
        ctx.request_repaint();
    }
    match answer {
        Ok(Ok(answer)) => Ok(answer),
        Ok(Err(_)) => Err("the password dialog was closed".into()),
        Err(_) => Err("no answer before the timeout".into()),
    }
}

/// Handle a bridge request body `{prompt, requester}`; returns the JSON response.
pub(crate) async fn handle_bridge_request(body: &Value) -> Value {
    let prompt = body["prompt"].as_str().unwrap_or_default();
    let requester = body["requester"].as_str().unwrap_or_default();
    log::info!(
        "askpass: password requested ({})",
        clean_text(requester, 120)
    );
    match request(prompt, requester).await {
        Ok(Some(secret)) => json!({"ok": true, "secret": secret}),
        Ok(None) => json!({"ok": false, "error": "cancelled"}),
        Err(e) => json!({"ok": false, "error": e}),
    }
}

fn answer_front(id: u64, answer: Option<String>) {
    let mut q = lock(queue());
    if let Some(p) = q.items.iter_mut().find(|p| p.id == id)
        && let Some(tx) = p.reply.take()
    {
        let _ = tx.send(answer);
    }
    q.items.retain(|p| p.id != id);
}

#[derive(Clone, Default)]
struct DialogState {
    id: u64,
    draft: String,
    reveal: bool,
}

/// Draw the dialog for the oldest pending request, if any. Call once per frame.
pub(crate) fn show(ctx: &egui::Context) {
    {
        let mut slot = lock(repaint_ctx());
        if slot.is_none() {
            *slot = Some(ctx.clone());
        }
    }
    let front = {
        let q = lock(queue());
        q.items.front().map(|p| {
            (
                p.id,
                p.prompt.clone(),
                p.requester.clone(),
                p.asked_at,
                q.items.len(),
            )
        })
    };
    let state_id = egui::Id::new("oxi_askpass_dialog");
    let Some((id, prompt, requester, asked_at, queued)) = front else {
        ctx.data_mut(|d| d.remove::<DialogState>(state_id));
        return;
    };
    let mut state = ctx
        .data(|d| d.get_temp::<DialogState>(state_id))
        .filter(|s| s.id == id)
        .unwrap_or(DialogState {
            id,
            ..Default::default()
        });

    let mut submit = false;
    let mut cancel = false;
    crate::ui::chrome::mark_modal_shown(ctx);
    let modal = egui::Modal::new(egui::Id::new("oxi_askpass_modal"))
        .frame(egui::Frame::NONE)
        .backdrop_color(c_modal_backdrop())
        .show(ctx, |ui| {
            crate::ui::chrome::modal_frame(ui).show(ui, |ui| {
                ui.set_width(440.0_f32.min(ctx.content_rect().width() - 48.0));
                crate::ui::chrome::modal_title(ui, "Password requested");
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "A command run by an agent needs a secret. It goes only to that \
                         command — the agent never sees it and nothing is saved.",
                    )
                    .size(FS_SMALL)
                    .color(c_text_muted()),
                );
                if !requester.is_empty() {
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(format!("Requested by: {requester}"))
                            .size(FS_TINY)
                            .color(c_text_muted()),
                    );
                }
                ui.add_space(10.0);
                ui.label(RichText::new(&prompt).size(FS_SMALL).color(c_text()));
                ui.add_space(4.0);
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut state.draft)
                        .password(!state.reveal)
                        .desired_width(f32::INFINITY),
                );
                if !edit.has_focus() && !ui.ctx().memory(|m| m.has_focus(edit.id)) {
                    edit.request_focus();
                }
                if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submit = true;
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.checkbox(&mut state.reveal, RichText::new("Show").size(FS_TINY));
                    let left = ANSWER_TIMEOUT.saturating_sub(asked_at.elapsed()).as_secs();
                    let mut note = format!("{}:{:02} left", left / 60, left % 60);
                    if queued > 1 {
                        note.push_str(&format!(" · {} more waiting", queued - 1));
                    }
                    ui.label(RichText::new(note).size(FS_TINY).color(c_text_muted()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if crate::ui::chrome::primary_button(ui, "Send").clicked() {
                            submit = true;
                        }
                        if crate::ui::chrome::ghost_button(ui, "Cancel", false).clicked() {
                            cancel = true;
                        }
                    });
                });
            });
        });
    if modal.should_close() {
        cancel = true;
    }
    // Keep the countdown moving and notice a request that timed out on the bridge side.
    ctx.request_repaint_after(Duration::from_secs(1));

    if submit {
        answer_front(id, Some(std::mem::take(&mut state.draft)));
        ctx.data_mut(|d| d.remove::<DialogState>(state_id));
    } else if cancel {
        answer_front(id, None);
        ctx.data_mut(|d| d.remove::<DialogState>(state_id));
    } else {
        ctx.data_mut(|d| d.insert_temp(state_id, state));
    }
}

/// Best-effort description of who is asking: the parent process of `oxi askpass`
/// (e.g. `sudo`, `ssh`, `zsh`) and the working directory.
fn describe_requester() -> String {
    let mut parts = Vec::new();
    #[cfg(unix)]
    {
        let ppid = std::os::unix::process::parent_id();
        let name = std::process::Command::new("ps")
            .args(["-o", "comm=", "-p", &ppid.to_string()])
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty());
        match name {
            Some(name) => parts.push(format!(
                "{} (pid {ppid})",
                name.rsplit('/').next().unwrap_or(&name)
            )),
            None => parts.push(format!("pid {ppid}")),
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        parts.push(format!("in {}", cwd.display()));
    }
    parts.join(" ")
}

/// Entry point for `oxi askpass [prompt...]`. Prints the secret plus a newline on success.
pub fn run_cli(args: impl Iterator<Item = String>) -> i32 {
    let prompt = args.collect::<Vec<_>>().join(" ");
    let Some(ep) = crate::browser::ipc::resolved_endpoint() else {
        eprintln!("oxi askpass: the oxi app is not running, so there is nowhere to ask");
        return 2;
    };
    let Some(url) = crate::browser::ipc::askpass_url(&ep) else {
        eprintln!("oxi askpass: refusing a non-loopback bridge address");
        return 2;
    };
    let body = json!({"prompt": prompt, "requester": describe_requester()});
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("oxi askpass: {e}");
            return 2;
        }
    };
    let result: Result<Value, String> = rt.block_on(async move {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .timeout(ANSWER_TIMEOUT + Duration::from_secs(15))
            .build()
            .map_err(|e| e.to_string())?;
        let resp = client
            .post(&url)
            .bearer_auth(&ep.token)
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                if e.is_connect() {
                    "the oxi app is not reachable (closed or restarted?)".to_string()
                } else {
                    e.to_string()
                }
            })?;
        resp.json::<Value>().await.map_err(|e| e.to_string())
    });
    match result {
        Ok(v) if v["ok"].as_bool() == Some(true) => {
            let secret = v["secret"].as_str().unwrap_or_default();
            let mut out = std::io::stdout().lock();
            if writeln!(out, "{secret}").and_then(|_| out.flush()).is_err() {
                return 1;
            }
            0
        }
        Ok(v) => {
            eprintln!(
                "oxi askpass: {}",
                v["error"].as_str().unwrap_or("request failed")
            );
            1
        }
        Err(e) => {
            eprintln!("oxi askpass: {e}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_text_drops_control_characters_and_is_capped() {
        assert_eq!(clean_text("Pass\x1b[31mword:\n", 300), "Pass [31mword:");
        assert_eq!(clean_text(&"x".repeat(500), 300).len(), 300);
    }

    #[tokio::test]
    async fn answer_and_cancel_reach_the_waiting_request() {
        let waiting = tokio::spawn(async { request("Vault password", "test").await });
        let id = loop {
            if let Some(p) = lock(queue()).items.iter().find(|p| p.requester == "test") {
                break p.id;
            }
            tokio::task::yield_now().await;
        };
        answer_front(id, Some("hunter2".into()));
        assert_eq!(waiting.await.unwrap(), Ok(Some("hunter2".into())));

        let waiting = tokio::spawn(async { request("Again", "test-cancel").await });
        let id = loop {
            if let Some(p) = lock(queue())
                .items
                .iter()
                .find(|p| p.requester == "test-cancel")
            {
                break p.id;
            }
            tokio::task::yield_now().await;
        };
        answer_front(id, None);
        assert_eq!(waiting.await.unwrap(), Ok(None));
        assert!(lock(queue()).items.is_empty());
    }
}
