//! Desktop notifications for chats that need the user while oxi is in the background: a
//! finished response or an approval prompt. Notification Center on macOS, `notify-send` on
//! Linux, plus egui's dock/taskbar attention request everywhere.
//!
//! A finished response is announced [`FINISHED_DELAY`] later, and not at all if its chat is
//! working again by then. Owned chats (orchestrator workers, delegated tasks) never notify:
//! their lead shows them.

use std::time::{Duration, Instant};

use eframe::egui;

use super::layout::ChatStatus;
use super::{OxiApp, SessionKey};
use crate::model::ChatId;

/// How long a Finished notification waits, so a turn that goes on at once (a queued message,
/// a follow-up) is not announced.
pub(crate) const FINISHED_DELAY: Duration = Duration::from_millis(1500);

/// Finished notifications waiting out [`FINISHED_DELAY`], by chat.
#[derive(Default)]
pub(crate) struct FinishedNotices(Vec<(ChatId, Instant)>);

impl FinishedNotices {
    fn schedule(&mut self, chat: ChatId, now: Instant) {
        self.0.retain(|(c, _)| *c != chat);
        self.0.push((chat, now + FINISHED_DELAY));
    }

    /// Takes the notices due at `now`.
    fn take_due(&mut self, now: Instant) -> Vec<ChatId> {
        let mut due = Vec::new();
        self.0.retain(|&(chat, at)| {
            let keep = at > now;
            if !keep {
                due.push(chat);
            }
            keep
        });
        due
    }

    fn next_due(&self) -> Option<Instant> {
        self.0.iter().map(|&(_, at)| at).min()
    }
}

/// Why a chat wants the user's attention.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Attention {
    Finished,
    Failed,
    Approval,
}

impl OxiApp {
    /// Whether chat `key` may notify: the user opted in, oxi is not the focused window, and the
    /// chat is not owned.
    pub(crate) fn notifies(&self, key: SessionKey, focused: bool) -> bool {
        self.conv.settings.notify_in_background
            && !focused
            && self
                .conv
                .workspaces
                .get(key.workspace_idx)
                .is_some_and(|w| key.session_idx < w.sessions.len())
            && self
                .chat_owner(key.workspace_idx, key.session_idx)
                .is_none()
    }

    /// Announces chat `key`'s finished response after [`FINISHED_DELAY`] (see
    /// [`Self::send_due_notices`]).
    pub(crate) fn notify_finished_later(&mut self, ctx: &egui::Context, key: SessionKey) {
        let Some(session) = self
            .conv
            .workspaces
            .get(key.workspace_idx)
            .and_then(|w| w.sessions.get(key.session_idx))
        else {
            return;
        };
        self.finished_notices
            .schedule(session.chat_id, Instant::now());
        ctx.request_repaint_after(FINISHED_DELAY);
    }

    /// Every frame: sends the Finished notifications that are due.
    pub(crate) fn send_due_notices(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        for key in self.due_finished_notices(now) {
            self.notify_attention(ctx, key, Attention::Finished);
        }
        if let Some(at) = self.finished_notices.next_due() {
            ctx.request_repaint_after(at.saturating_duration_since(now));
        }
    }

    /// The chats whose Finished notification is due at `now`, leaving out those working again
    /// (or gone).
    pub(crate) fn due_finished_notices(&mut self, now: Instant) -> Vec<SessionKey> {
        let due = self.finished_notices.take_due(now);
        due.into_iter()
            .filter_map(|chat| self.session_key_of(chat))
            .filter(|key| {
                !matches!(
                    self.chat_status(key.workspace_idx, key.session_idx),
                    ChatStatus::NeedsYou | ChatStatus::Working | ChatStatus::Monitoring
                )
            })
            .collect()
    }

    fn session_key_of(&self, chat: ChatId) -> Option<SessionKey> {
        self.conv.workspaces.iter().enumerate().find_map(|(wi, w)| {
            let si = w.sessions.iter().position(|s| s.chat_id == chat)?;
            Some(self.session_key(wi, si))
        })
    }

    /// Notify about `key` if [`Self::notifies`] says it may.
    pub(crate) fn notify_attention(&self, ctx: &egui::Context, key: SessionKey, kind: Attention) {
        if !self.notifies(key, ctx.input(|i| i.focused)) {
            return;
        }
        let chat = self
            .conv
            .workspaces
            .get(key.workspace_idx)
            .and_then(|w| w.sessions.get(key.session_idx))
            .map(|s| s.title.clone())
            .unwrap_or_default();
        let body = match kind {
            Attention::Finished => "Response finished",
            Attention::Failed => "Response failed",
            Attention::Approval => "Waiting for your approval",
        };
        let title = if chat.trim().is_empty() {
            "oxi".to_string()
        } else {
            chat
        };
        let attention = if kind == Attention::Approval {
            egui::UserAttentionType::Critical
        } else {
            egui::UserAttentionType::Informational
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(attention));
        show_desktop_notification(title, body.to_string());
    }
}

impl OxiApp {
    /// The assistant answered a schedule, or reported on work it started. A chat open here
    /// already notifies when its response finishes ([`Self::notify_attention`]).
    pub(super) fn notify_assistant_delivery(&self, host: &str, delivery: &serde_json::Value) {
        let text = |key: &str| delivery[key].as_str().unwrap_or_default();
        let file = super::remote::daemon_location(host, text("chat"));
        let open_here = self
            .key_for_file(&file)
            .is_some_and(|key| self.session_by_key(key).messages_loaded);
        let Some(ctx) = self.remote.ui_context() else {
            return;
        };
        if open_here || !self.conv.settings.notify_in_background || ctx.input(|i| i.focused) {
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
            egui::UserAttentionType::Informational,
        ));
        let body: String = text("text").chars().take(200).collect();
        show_desktop_notification(text("title").to_string(), body);
    }
}

/// Fire-and-forget: a missing notifier must never block or break the UI thread.
fn show_desktop_notification(title: String, body: String) {
    // Unit tests drive whole chats with a test context that reports the window as unfocused;
    // without this every `cargo test` run posted real "Response failed" notifications.
    if cfg!(test) {
        return;
    }
    #[cfg(target_os = "macos")]
    if !claim_notification_identity() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("oxi-notify".into())
        .spawn(move || {
            #[cfg(target_os = "macos")]
            {
                let _ = mac_notification_sys::Notification::new()
                    .title("oxi")
                    .subtitle(&title)
                    .message(&body)
                    .asynchronous(true)
                    .send();
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            {
                let _ = std::process::Command::new("notify-send")
                    .args(["--app-name=oxi", &title, &body])
                    .output();
            }
            #[cfg(windows)]
            {
                // The taskbar flash from RequestUserAttention is the notification on Windows.
                let _ = (title, body);
            }
        });
}

/// Post notifications as `notification_bundle_id` from now on, rather than through `osascript`,
/// whose notifications belong to Script Editor: clicking one opened Script Editor instead of oxi.
/// Returns false, changing nothing, off the main thread, where WebKit must not be touched.
///
/// `set_application` replaces the bundle id the whole process reports, and WebKit names its
/// storage folder after that id when it creates its default data store. A browser tab first
/// opened after a notification therefore kept its data in another app's folder, and the user's
/// logins and notes seemed gone. So that store is created first, under oxi's real identity;
/// WebKit keeps it for the life of the process.
///
/// Public only for `tests/macos_browser_storage.rs`, which needs the main thread.
#[cfg(target_os = "macos")]
pub fn claim_notification_identity() -> bool {
    static CLAIM: std::sync::Once = std::sync::Once::new();
    let Some(main) = objc2::MainThreadMarker::new() else {
        log::warn!("notification skipped: not on the main thread");
        return false;
    };
    CLAIM.call_once(|| {
        // SAFETY: on the main thread, as WebKit requires.
        let _ = unsafe { objc2_web_kit::WKWebsiteDataStore::defaultDataStore(main) };
        let _ = mac_notification_sys::set_application(&notification_bundle_id());
    });
    true
}

/// The app a click on the notification brings forward: oxi.app when running from the bundle;
/// otherwise (`cargo run`) the terminal that launched it, since there is no oxi app to open.
#[cfg(target_os = "macos")]
fn notification_bundle_id() -> String {
    const OXI: &str = "com.maziluiosif.oxi";
    let bundled = std::env::current_exe()
        .is_ok_and(|exe| exe.to_string_lossy().contains(".app/Contents/MacOS/"));
    if bundled {
        return OXI.to_string();
    }
    std::env::var("__CFBundleIdentifier")
        .ok()
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| OXI.to_string())
}
