//! SSH host selection and remote folder browser. Requests live with the dialog
//! so late answers cannot replace the listing of a different host or window.
use super::{ConnState, OxiApp, Pending, str_of};
use crate::theme::*;
use crate::ui::chrome;
use crate::ui::scrollbar::ScrollAreaExt as _;
use eframe::egui::{self, RichText, Ui};
use serde_json::json;

pub(crate) enum FolderRequest {
    List(Pending),
    General(String, Pending),
}

#[derive(Default)]
pub(crate) struct ConnectDialog {
    pub host: String,
    pub suggestions: Vec<String>,
    pub connected_host: Option<String>,
    pub path: String,
    pub parent: Option<String>,
    pub entries: Vec<String>,
    pub error: Option<String>,
    pub pending: Option<FolderRequest>,
    pub focus_host: bool,
}

enum Action {
    Close,
    Connect,
    Browse(String),
    Open(String),
    General(String),
    Switch,
}

impl OxiApp {
    pub(crate) fn open_remote_dialog(&mut self) {
        let suggestions = crate::remote::ssh_config_hosts();
        let host = self
            .conv
            .servers
            .active
            .host()
            .map(str::to_string)
            .or_else(|| {
                self.conv
                    .workspaces
                    .iter()
                    .find_map(|w| crate::remote::host_of(&w.root_path).map(str::to_string))
            })
            .or_else(|| suggestions.first().cloned())
            .unwrap_or_default();
        self.remote.dialog = Some(ConnectDialog {
            host,
            suggestions,
            focus_host: true,
            ..Default::default()
        });
    }

    /// Open the remote folder browser directly for an already-chosen `host`, skipping the host
    /// selection step.
    pub(crate) fn open_remote_dialog_for(&mut self, host: &str) {
        let suggestions = crate::remote::ssh_config_hosts();
        self.remote.dialog = Some(ConnectDialog {
            host: host.to_string(),
            suggestions,
            focus_host: false,
            ..Default::default()
        });
        self.remote_dialog_connect();
    }

    fn remote_dialog_connect(&mut self) {
        let Some(dialog) = self.remote.dialog.as_mut() else {
            return;
        };
        let host = dialog.host.trim().to_string();
        if host.is_empty() {
            return;
        }
        dialog.reset_browser();
        dialog.connected_host = Some(host.clone());
        self.ensure_server_saved(&host);
        let client = self.remote.client(&host);
        match client.state() {
            ConnState::Connected => self.remote_browse("~"),
            ConnState::Failed(_) => client.retry_now(),
            ConnState::Connecting => {}
        }
    }

    pub(super) fn remote_browse(&mut self, path: &str) {
        let Some(host) = self
            .remote
            .dialog
            .as_ref()
            .and_then(|d| d.connected_host.clone())
        else {
            return;
        };
        let Some(client) = self.remote.connected(&host) else {
            return;
        };
        let pending = client.request("fs.list", json!({"path": path}));
        if let Some(dialog) = self.remote.dialog.as_mut() {
            dialog.pending = Some(FolderRequest::List(pending));
            dialog.error = None;
        }
    }

    /// Add folder `path` of `host` as a workspace and switch to it.
    fn open_remote_folder(&mut self, host: &str, path: &str) {
        self.remote.dialog = None;
        let root = crate::remote::location(host, path);
        self.open_workspace_path(root);
        if let Some(wi) = self.conv.workspaces.iter().position(|w| {
            crate::remote::split(&w.root_path).is_some_and(|(h, p)| {
                h == host && p == crate::session_store::normalize_root(path).as_str()
            })
        }) {
            self.remote_list_chats(wi);
        }
    }

    pub(crate) fn render_remote_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.remote.dialog.as_ref() else {
            return;
        };
        let host = dialog.connected_host.clone();
        let state = host.as_deref().and_then(|h| self.remote.state(h));
        let general = host
            .as_deref()
            .and_then(|h| self.remote.connected(h))
            .and_then(|client| client.info()["general"].as_str().map(str::to_owned));
        let Some(dialog) = self.remote.dialog.as_mut() else {
            return;
        };
        let action = dialog
            .poll()
            .or_else(|| dialog.show(ctx, state.as_ref(), general.as_deref()));
        match (action, host) {
            (Some(Action::Close), _) => self.remote.dialog = None,
            (Some(Action::Connect), _) => self.remote_dialog_connect(),
            (Some(Action::Browse(path)), _) => self.remote_browse(&path),
            (Some(Action::Open(path)), Some(host)) => self.open_remote_folder(&host, &path),
            (Some(Action::General(path)), Some(host)) => {
                if let Some(client) = self.remote.connected(&host) {
                    let pending =
                        client.request("fs.op", json!({"path": path, "op": "create_dir_all"}));
                    if let Some(dialog) = self.remote.dialog.as_mut() {
                        dialog.error = None;
                        dialog.pending = Some(FolderRequest::General(path, pending));
                    }
                }
            }
            (Some(Action::Switch), Some(host)) => {
                self.remote.dialog = None;
                self.switch_server(crate::app::servers::ServerScope::remote(host));
            }
            _ => {}
        }
    }
}

impl ConnectDialog {
    fn reset_browser(&mut self) {
        self.connected_host = None;
        self.pending = None;
        self.error = None;
        self.parent = None;
        self.path.clear();
        self.entries.clear();
    }

    pub(super) fn current_path(&self) -> String {
        if self.path.is_empty() {
            "~".into()
        } else {
            self.path.clone()
        }
    }

    fn poll(&mut self) -> Option<Action> {
        use std::sync::mpsc::TryRecvError;
        let (FolderRequest::List(rx) | FolderRequest::General(_, rx)) = self.pending.as_ref()?;
        let result = match rx.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err("Connection lost. Refresh to try again.".into()),
            Ok(result) => result,
        };
        match (self.pending.take()?, result) {
            (_, Err(error)) => self.error = Some(error),
            (FolderRequest::General(path, _), Ok(_)) => return Some(Action::Open(path)),
            (FolderRequest::List(_), Ok(listing)) => {
                self.path = str_of(&listing, "path");
                self.parent = listing["parent"].as_str().map(str::to_owned);
                self.entries = listing["entries"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|entry| entry["dir"] == true)
                    .map(|entry| str_of(entry, "name"))
                    .collect();
                self.error = None;
            }
        }
        None
    }

    fn show(
        &mut self,
        ctx: &egui::Context,
        state: Option<&ConnState>,
        general: Option<&str>,
    ) -> Option<Action> {
        let mut close = chrome::modal_backdrop(ctx, "remote_dialog_backdrop");
        let mut action = None;
        egui::Area::new(egui::Id::new("remote_dialog"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                chrome::modal_frame(ui).show(ui, |ui| {
                    ui.set_width((ctx.content_rect().width() - 64.0).clamp(220.0, 464.0));
                    // An anchored Area remembers the previous step's height. Give
                    // the scroll area fresh bounds when the folder list appears.
                    let body_height = (ctx.content_rect().height() - 110.0).max(100.0);
                    ui.set_max_height(body_height + 48.0);
                    let online = state == Some(&ConnState::Connected);
                    ui.horizontal(|ui| {
                        ui.label(chrome::icon_glyph_rich(ICON_SERVER, FS_BODY, c_accent()));
                        chrome::modal_title(
                            ui,
                            if online {
                                "Open a remote folder"
                            } else {
                                "Connect over SSH"
                            },
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            close |= chrome::dismiss_button(ui)
                                .on_hover_text("Close (Esc)")
                                .clicked();
                        });
                    });
                    ui.add_space(SPACE_SM);
                    egui::ScrollArea::vertical()
                        .id_salt(("remote_body", online))
                        .max_height(body_height)
                        .auto_shrink([false, true])
                        .show_in_padding(ui, crate::ui::chrome::MODAL_PADDING, |ui| {
                            action = if online {
                                self.folders(ui, general)
                            } else {
                                self.host_picker(ui, state)
                            };
                        });
                });
            });
        if close || ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            Some(Action::Close)
        } else {
            action
        }
    }

    fn host_picker(&mut self, ui: &mut Ui, state: Option<&ConnState>) -> Option<Action> {
        let mut connect = false;
        ui.label(
            RichText::new("Agents run on the host and keep working when you close oxi.")
                .size(FS_SMALL)
                .color(c_text_muted()),
        );
        ui.add_space(SPACE_MD);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = SPACE_SM;
            let response = chrome::settings_text_field_width(
                ui,
                &mut self.host,
                "SSH alias or user@host",
                (ui.available_width() - 112.0).max(64.0),
            );
            if response.changed() {
                self.reset_browser();
            }
            if self.focus_host {
                response.request_focus();
                self.focus_host = false;
            }
            let busy =
                self.connected_host.is_some() && matches!(state, Some(ConnState::Connecting));
            let enabled = !self.host.trim().is_empty() && !busy;
            let label =
                if self.connected_host.is_some() && matches!(state, Some(ConnState::Failed(_))) {
                    "Retry"
                } else {
                    "Connect"
                };
            let button = ui.add_enabled(
                enabled,
                chrome::primary_button_widget(label)
                    .min_size(egui::vec2(ui.available_width(), CONTROL_HEIGHT)),
            );
            connect = button.clicked()
                || (enabled
                    && response.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter)));
        });
        if self.connected_host.is_some() {
            ui.add_space(SPACE_XS);
            if let Some(ConnState::Failed(error)) = state {
                ui.label(RichText::new(error).size(FS_SMALL).color(c_error_fg()));
            } else {
                ui.horizontal(|ui| {
                    small_spinner(ui);
                    ui.label(
                        RichText::new("Connecting…")
                            .size(FS_SMALL)
                            .color(c_text_muted()),
                    );
                });
            }
        }
        if !self.suggestions.is_empty() {
            ui.add_space(SPACE_SM);
            ui.label(strong_rich("SSH config", FS_TINY, c_text_muted()))
                .on_hover_text("~/.ssh/config");
            egui::ScrollArea::vertical()
                .id_salt("ssh_aliases")
                .max_height(122.0)
                .show(ui, |ui| {
                    for host in &self.suggestions {
                        if folder_row(ui, ICON_SERVER, host).clicked() {
                            self.host.clone_from(host);
                            connect = true;
                        }
                    }
                });
        }
        ui.add_space(SPACE_SM);
        ui.separator();
        ui.add_space(SPACE_XS);
        ui.label(
            RichText::new(
                "Use an SSH key or ssh-agent. For first-time setup, run this on the host.",
            )
            .size(FS_TINY)
            .color(c_text_muted()),
        );
        ui.label(
            RichText::new("oxi server install")
                .monospace()
                .size(FS_SMALL)
                .color(c_text()),
        );
        connect.then_some(Action::Connect)
    }

    fn folders(&mut self, ui: &mut Ui, general: Option<&str>) -> Option<Action> {
        let mut action = None;
        let ready = self.pending.is_none();
        let host = self.connected_host.as_deref().unwrap_or_default();
        let change = ui
            .horizontal(|ui| {
                ui.label(chrome::icon_glyph_rich(
                    ICON_CHECK_CIRCLE,
                    FS_SMALL,
                    c_success(),
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let change = chrome::mini_button(ui, "Change host").clicked();
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(strong_rich(host, FS_SMALL, c_text())).truncate())
                            .on_hover_text(host);
                    });
                    change
                })
                .inner
            })
            .inner;
        if change {
            self.reset_browser();
            self.focus_host = true;
            return None;
        }
        ui.add_space(SPACE_SM);
        egui::Frame::new()
            .fill(c_bg_input())
            .stroke(egui::Stroke::new(1.0, c_border()))
            .corner_radius(RADIUS_CARD)
            .inner_margin(egui::Margin::same(6))
            .show(ui, |ui| {
                let height = (ui.ctx().content_rect().height() - 300.0).clamp(84.0, 224.0);
                ui.set_max_height(height + 44.0);
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    if chrome::icon_button_plain_enabled(
                        ui,
                        ICON_ARROW_UP,
                        CONTROL_HEIGHT,
                        false,
                        ready && self.parent.is_some(),
                    )
                    .on_hover_text("Parent folder")
                    .clicked()
                    {
                        action = self.parent.clone().map(Action::Browse);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if chrome::icon_button_plain_enabled(
                            ui,
                            ICON_REFRESH,
                            CONTROL_HEIGHT,
                            false,
                            ready,
                        )
                        .on_hover_text("Refresh folders")
                        .clicked()
                        {
                            action = Some(Action::Browse(self.current_path()));
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(self.current_path())
                                        .monospace()
                                        .size(FS_SMALL)
                                        .color(c_text()),
                                )
                                .truncate(),
                            )
                            .on_hover_text(self.current_path());
                        });
                    });
                });
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt(("remote_folders", &self.path))
                    .max_height(height)
                    .auto_shrink([false, false])
                    .show_in_padding(ui, 6.0, |ui| {
                        if !ready {
                            ui.horizontal(|ui| {
                                small_spinner(ui);
                                let label =
                                    if matches!(self.pending, Some(FolderRequest::General(..))) {
                                        "Opening general chat…"
                                    } else {
                                        "Loading folders…"
                                    };
                                ui.label(RichText::new(label).size(FS_SMALL).color(c_text_muted()));
                            });
                        } else if self.entries.is_empty() && self.error.is_none() {
                            ui.add_space(SPACE_SM);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new("No subfolders")
                                        .size(FS_SMALL)
                                        .color(c_text_muted()),
                                );
                                ui.label(
                                    RichText::new("Open this folder or go up a level.")
                                        .size(FS_TINY)
                                        .color(c_text_faint()),
                                );
                            });
                        } else {
                            for name in &self.entries {
                                if folder_row(ui, ICON_FOLDER, name).clicked() {
                                    action = Some(Action::Browse(format!(
                                        "{}/{name}",
                                        self.path.trim_end_matches('/')
                                    )));
                                }
                            }
                        }
                    });
            });
        if let Some(error) = &self.error {
            ui.label(RichText::new(error).size(FS_SMALL).color(c_error_fg()));
        }
        ui.add_space(SPACE_SM);
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), CONTROL_HEIGHT),
            egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true),
            |ui| {
                if ui
                    .add_enabled(
                        ready && !self.path.is_empty(),
                        chrome::primary_button_widget("Open this folder"),
                    )
                    .clicked()
                {
                    action = Some(Action::Open(self.path.clone()));
                }
                if let Some(path) = general
                    && ui
                        .add_enabled(ready, chrome::ghost_button_widget("General chat", false))
                        .on_hover_text(format!("Start a chat in {path}"))
                        .clicked()
                {
                    action = Some(Action::General(path.into()));
                }
                if chrome::ghost_button(ui, "Switch to server", false)
                    .on_hover_text("Switch without opening a folder")
                    .clicked()
                {
                    action = Some(Action::Switch);
                }
            },
        );
        action
    }
}

fn folder_row(ui: &mut Ui, icon: &str, name: &str) -> egui::Response {
    let label = chrome::icon_label_job(icon, name, FS_SMALL, c_text());
    ui.add(
        egui::Button::new(label)
            .frame_when_inactive(false)
            .truncate()
            .min_size(egui::vec2(ui.available_width(), CONTROL_HEIGHT))
            .right_text(chrome::icon_glyph_rich(
                ICON_CHEVRON_RIGHT,
                FS_TINY,
                c_text_faint(),
            )),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
    .on_hover_text(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn changing_hosts_discards_stale_folder_requests() {
        let (tx, rx) = mpsc::channel();
        let mut dialog = ConnectDialog {
            connected_host: Some("first".into()),
            path: "/first/repo".into(),
            parent: Some("/first".into()),
            pending: Some(FolderRequest::List(rx)),
            ..Default::default()
        };
        dialog.reset_browser();
        assert!(tx.send(Ok(json!({"path": "/old"}))).is_err());
        assert_eq!(dialog.current_path(), "~");
        assert!(dialog.parent.is_none());
        let (tx, rx) = mpsc::channel();
        dialog.pending = Some(FolderRequest::List(rx));
        tx.send(Ok(json!({"path":"/second", "parent":"/", "entries":[
            {"dir":true, "name":"project"}, {"dir":false, "name":"readme.md"}
        ]})))
        .unwrap();
        assert!(dialog.poll().is_none());
        assert_eq!(dialog.entries, ["project"]);
        assert_eq!(dialog.current_path(), "/second");
        let (tx, rx) = mpsc::channel();
        dialog.pending = Some(FolderRequest::General("/general".into(), rx));
        assert!(dialog.poll().is_none());
        tx.send(Ok(json!({}))).unwrap();
        assert!(matches!(dialog.poll(), Some(Action::Open(path)) if path == "/general"));
    }

    #[test]
    #[ignore = "renders SSH folder browser states into OXI_GALLERY"]
    fn render_folder_browser() {
        use egui_kittest::{Harness, kittest::Queryable};
        let dir = std::path::PathBuf::from(std::env::var_os("OXI_GALLERY").unwrap());
        std::fs::create_dir_all(&dir).unwrap();
        let mut dialog = ConnectDialog {
            connected_host: Some("build-box".into()),
            path: "/home/dev/projects".into(),
            parent: Some("/home/dev".into()),
            entries: vec![
                "api".into(),
                "mobile".into(),
                "shared".into(),
                "very-long-repository-name-to-test-the-folder-browser-on-narrow-screens".into(),
            ],
            ..Default::default()
        };
        for (theme, w, h) in [("dark", 760.0, 620.0), ("light", 420.0, 430.0)] {
            let mut initialized = false;
            let mut harness = Harness::builder()
                .with_size(egui::vec2(w, h))
                .renderer(egui_kittest::wgpu::WgpuTestRenderer::new())
                .build_ui(|ui| {
                    if !initialized {
                        apply_theme(ui.ctx(), theme);
                        initialized = true;
                        return;
                    }
                    dialog.show(
                        ui.ctx(),
                        Some(&ConnState::Connected),
                        Some("/home/dev/oxi-general"),
                    );
                });

            harness.run_steps(8);
            let open = harness.get_by_label("Open this folder").rect();
            let title = harness.get_by_label("Open a remote folder").rect();
            assert!(open.top() > title.bottom() && open.bottom() < h && open.right() < w);
            assert!(harness.output().shapes.iter().any(|shape| matches!(&shape.shape,
                egui::Shape::Text(t) if t.galley.job.text == "Open this folder" && shape.clip_rect.contains_rect(egui::Rect::from_min_size(t.pos, t.galley.size()))
            )), "Open this folder must be fully visible");
            harness
                .render()
                .unwrap()
                .save(dir.join(format!("folders-{theme}.png")))
                .unwrap();
        }
    }
}
