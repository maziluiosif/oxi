//! Codex OAuth settings and browser sign-in flow.

use eframe::egui::{self, RichText, Ui};

use crate::app::task_runner::spawn_async_task;
use crate::oauth::{OAuthUiMsg, clear_codex, load_oauth_store, save_oauth_store};
use crate::theme::*;
use crate::ui::chrome::{
    alert_banner, setting_item, setting_row, settings_section, success_banner,
};

use super::super::OxiApp;
use super::layout::{active_pill, inactive_pill};

impl OxiApp {
    // ── OAuth sections ────────────────────────────────────────────────────────

    pub(super) fn render_codex_oauth_section(&mut self, ui: &mut Ui) {
        let oauth = load_oauth_store();
        let signed_in = oauth.openai_codex.is_some();
        settings_section(ui, "Sign-in", None, |ui| {
            setting_row(
                ui,
                "ChatGPT / Codex OAuth",
                Some("Opens the browser; the reply comes back on localhost:1455."),
                |ui| {
                    if signed_in {
                        active_pill(ui, "Signed in");
                    } else {
                        inactive_pill(ui, "Signed out");
                    }
                },
            );
            setting_item(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            !self.conv.settings_page.oauth_busy,
                            crate::ui::chrome::primary_button_widget("Sign in with ChatGPT"),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        self.spawn_codex_oauth(ui.ctx());
                    }
                    if self.conv.settings_page.oauth_busy {
                        crate::theme::spinner(ui, 13.0, c_text_muted());
                        ui.label(
                            RichText::new("Waiting for the browser sign-in…")
                                .size(FS_TINY)
                                .color(c_text_muted()),
                        );
                    }
                    if ui
                        .add_enabled(
                            signed_in,
                            crate::ui::chrome::ghost_button_widget("Sign out", false),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        let mut s = load_oauth_store();
                        clear_codex(&mut s);
                        self.conv.settings_page.oauth_last_message =
                            Some(match save_oauth_store(&s) {
                                Ok(()) => "Signed out Codex OAuth.".into(),
                                Err(e) => format!("Could not update the OS keychain: {e}"),
                            });
                    }
                });
                if let Some(ref msg) = self.conv.settings_page.oauth_last_message {
                    ui.add_space(6.0);
                    if msg.starts_with("Could not") || msg.contains("failed") {
                        alert_banner(ui, msg, true);
                    } else {
                        success_banner(ui, msg);
                    }
                }
            });
        });
    }

    /// ChatGPT sign-in for a remote server: the browser sign-in runs here (the server may have
    /// no browser), and the tokens go to the server's keychain, never this computer's.
    pub(super) fn render_remote_codex_oauth_section(&mut self, ui: &mut Ui, host: &str) {
        let name = self.conv.servers.display_name(host);
        let signed_in = self
            .remote_settings_meta()
            .and_then(|m| m["codex_oauth_signed_in"].as_bool())
            .unwrap_or(false);
        let mut sign_in = false;
        let mut sign_out = false;
        settings_section(ui, "Sign-in", None, |ui| {
            setting_row(
                ui,
                "ChatGPT / Codex OAuth",
                Some(&format!(
                    "Signs in with this computer's browser and saves the sign-in on {name} only."
                )),
                |ui| {
                    if signed_in {
                        active_pill(ui, &format!("Signed in on {name}"));
                    } else {
                        inactive_pill(ui, "Signed out");
                    }
                },
            );
            setting_item(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            !self.conv.settings_page.oauth_busy,
                            crate::ui::chrome::primary_button_widget("Sign in with ChatGPT"),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        sign_in = true;
                    }
                    if self.conv.settings_page.oauth_busy {
                        crate::theme::spinner(ui, 13.0, c_text_muted());
                        ui.label(
                            RichText::new("Waiting for the browser sign-in…")
                                .size(FS_TINY)
                                .color(c_text_muted()),
                        );
                    }
                    if ui
                        .add_enabled(
                            signed_in,
                            crate::ui::chrome::ghost_button_widget("Sign out", false),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        sign_out = true;
                    }
                });
                if let Some(ref msg) = self.conv.settings_page.oauth_last_message {
                    ui.add_space(6.0);
                    if msg.starts_with("Could not") || msg.contains("failed") {
                        alert_banner(ui, msg, true);
                    } else {
                        success_banner(ui, msg);
                    }
                }
            });
        });
        if sign_in {
            self.spawn_remote_codex_oauth(ui.ctx(), host);
        }
        if sign_out
            && self.remote_set_secret(
                host,
                serde_json::json!({ "codex_oauth": null }),
                "ChatGPT sign-out",
            )
        {
            self.conv.settings_page.oauth_last_message =
                Some(format!("Signing {name} out of ChatGPT\u{2026}"));
        }
    }

    // ── OAuth spawn helpers ───────────────────────────────────────────────────

    fn spawn_remote_codex_oauth(&mut self, ctx: &egui::Context, host: &str) {
        if self.conv.settings_page.oauth_busy {
            return;
        }
        // An older server would throw the sign-in away: say so before the browser opens.
        if !self.remote_takes_sign_ins(host) {
            self.conv.settings_page.oauth_last_message =
                Some(crate::remote::protocol::OAUTH_SECRETS_OUTDATED.to_string());
            return;
        }
        self.conv.settings_page.oauth_busy = true;
        self.conv.settings_page.oauth_last_message = None;
        let (tx, rx) = std::sync::mpsc::channel();
        self.conn.oauth_rx = Some(rx);
        let ctx = ctx.clone();
        let host = host.to_string();
        spawn_async_task(
            {
                let tx = tx.clone();
                let ctx = ctx.clone();
                let host = host.clone();
                move |err| {
                    let _ = tx.send(OAuthUiMsg::RemoteCodexSignIn {
                        host,
                        result: Err(err),
                    });
                    ctx.request_repaint();
                }
            },
            move |rt| {
                let result = rt.block_on(crate::oauth::sign_in_openai_codex(tx.clone()));
                let _ = tx.send(OAuthUiMsg::RemoteCodexSignIn { host, result });
                ctx.request_repaint();
            },
        );
    }

    fn spawn_codex_oauth(&mut self, ctx: &egui::Context) {
        if self.conv.settings_page.oauth_busy {
            return;
        }
        self.conv.settings_page.oauth_busy = true;
        self.conv.settings_page.oauth_last_message = None;
        let (tx, rx) = std::sync::mpsc::channel();
        self.conn.oauth_rx = Some(rx);
        let ctx = ctx.clone();
        spawn_async_task(
            {
                let tx = tx.clone();
                let ctx = ctx.clone();
                move |err| {
                    let _ = tx.send(OAuthUiMsg::CodexDone(Err(err)));
                    ctx.request_repaint();
                }
            },
            move |rt| {
                let tx2 = tx.clone();
                let r = rt.block_on(crate::oauth::login_openai_codex(tx2));
                let _ = tx.send(OAuthUiMsg::CodexDone(r));
                ctx.request_repaint();
            },
        );
    }
}
