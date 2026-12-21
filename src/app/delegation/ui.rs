//! Delegation and orchestrator worker UI: the worker-to-lead navigation bar and the active
//! task / worker status strip above the composer.

use eframe::egui::{self, RichText, Ui};

use super::team::one_line;
use crate::app::OxiApp;
use crate::delegation::TaskState;
use crate::orchestrator::Access;
use crate::theme::*;

impl OxiApp {
    /// Compact bar above the composer when viewing an orchestrator worker chat, with a quick
    /// button to jump back to its lead chat.
    pub(in crate::app) fn render_worker_lead_bar(&mut self, ui: &mut Ui) {
        let key = self.active_session_key();
        let (lead_acp_key, access, session_file) = {
            let session = self.session_by_key(key);
            let Some(cfg) = session.config.as_ref() else {
                return;
            };
            let Some(lead) = cfg.lead.clone() else {
                return;
            };
            (lead, cfg.worker_access, session.session_file.clone())
        };
        let host = self
            .daemon_host_of_workspace(key.workspace_idx)
            .map(str::to_string);
        let lead_key = self.session_key_for_acp(&lead_acp_key).or_else(|| {
            let bare = lead_acp_key.strip_suffix("#lead").unwrap_or(&lead_acp_key);
            self.chat_by_file(bare).or_else(|| {
                host.as_deref().and_then(|h| {
                    let loc = crate::app::remote::daemon_location(h, bare);
                    self.chat_by_file(&loc)
                })
            })
        });
        let worker_info = session_file.as_deref().and_then(|file| {
            self.conv
                .delegations
                .iter()
                .find(|t| t.is_worker() && t.status.chat.as_deref() == Some(file))
                .and_then(|t| t.status.worker.as_ref())
                .or_else(|| {
                    self.remote
                        .delegations
                        .iter()
                        .find(|t| t.is_worker() && t.chat_location().as_deref() == Some(file))
                        .and_then(|t| t.status.worker.as_ref())
                })
        });
        let summary = match worker_info {
            Some(w) if w.access == Access::ReadOnly => "read-only",
            Some(w) if w.cwd != w.root && w.released => "work tree merged / removed",
            Some(w) if w.cwd != w.root => "own work tree",
            Some(_) => "edits workspace",
            None if access == Access::ReadOnly => "read-only",
            None if self.conv.workspaces[key.workspace_idx].worktree.is_some() => "own work tree",
            None => "edits workspace",
        };
        let mut label = format!("Worker · {summary}");
        if let Some(from) = worker_info.and_then(|w| w.rerouted_from.as_deref()) {
            label.push_str(&format!(" · rerouted from {from} (out of quota)"));
        }
        let lead_hover = lead_key
            .map(|k| format!("Return to lead chat: {}", self.session_by_key(k).title))
            .unwrap_or_else(|| "Return to the lead chat".into());
        let mut go_back = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if lead_key.is_some()
                    && crate::ui::chrome::mini_button(ui, "← Back to lead")
                        .on_hover_text(&lead_hover)
                        .clicked()
                {
                    go_back = true;
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(&label).size(FS_SMALL).color(c_text_muted()),
                        )
                        .truncate()
                        .selectable(false),
                    )
                    .on_hover_text(&label);
                });
            });
        });
        ui.add_space(4.0);
        if go_back && let Some(target) = lead_key {
            self.select_session_in_workspace(target.workspace_idx, target.session_idx);
        }
    }

    /// The active chat's delegated tasks and workers, above its composer: state, what each is
    /// doing, a way to open each one's chat, and to stop one still running.
    pub(in crate::app) fn render_delegations(&mut self, ui: &mut Ui) {
        let key = self.active_session_key();
        let parent = self.acp_session_key(key);
        let daemon_host = self
            .daemon_host_of_workspace(key.workspace_idx)
            .map(str::to_string);
        let daemon_parent = crate::remote::path_of(&parent).into_owned();

        enum RowRef {
            Local(usize),
            Daemon {
                host: String,
                parent: String,
                task: String,
                delivered: bool,
            },
        }
        struct Row {
            source: RowRef,
            label: String,
            state: TaskState,
            chat: Option<String>,
            /// Folder of `chat`, to open it when the sidebar does not have it.
            root: Option<String>,
            /// Another turn in its chat can go on with it.
            resumable: bool,
            error: Option<String>,
            detail: Option<String>,
            rerouted_from: Option<String>,
            needs_approval: bool,
            discardable: bool,
            /// Dismiss acts only once its report went out; until then the button is hidden
            /// rather than silently ignored.
            dismissable: bool,
        }
        let build_label_and_detail = |status: &crate::delegation::Status, is_worker: bool| {
            let who = crate::delegation::parse_provider(&status.provider)
                .map(|k| crate::app::composer::composer_provider_label(k).to_string())
                .unwrap_or_else(|| status.provider.clone());
            let who = if is_worker && !status.model.is_empty() {
                format!("{who} · {}", status.model)
            } else {
                who
            };
            let w = status.worker.as_ref();
            let rerouted_from = w.and_then(|w| w.rerouted_from.clone());
            let detail = w.and_then(|w| {
                if !status.state.ended() {
                    w.activity.clone()
                } else if w.released {
                    Some("merged / removed".into())
                } else if w.access == Access::Edit && w.cwd != w.root {
                    Some("changes in its work tree".into())
                } else {
                    None
                }
            });
            (
                format!("{who} · {}", status.title),
                detail,
                rerouted_from,
                w.is_some_and(|w| w.needs_approval),
            )
        };
        let mut rows: Vec<Row> = self
            .conv
            .delegations
            .iter()
            .enumerate()
            .filter(|(_, t)| t.parent == parent)
            .map(|(i, t)| {
                let is_worker = t.is_worker();
                let (label, detail, rerouted_from, needs_approval) =
                    build_label_and_detail(&t.status, is_worker);
                let w = t.status.worker.as_ref();
                Row {
                    source: RowRef::Local(i),
                    label,
                    state: t.status.state,
                    chat: t.status.chat.clone(),
                    root: t.status.worktree.clone(),
                    resumable: false,
                    error: t.status.error.clone(),
                    detail,
                    rerouted_from,
                    needs_approval,
                    discardable: w.is_some_and(|w| !w.released && w.cwd != w.root)
                        && !t.discard_pending
                        && t.cleanup.is_none(),
                    dismissable: t.dismissable(),
                }
            })
            .collect();
        if rows.is_empty()
            && let Some(host) = daemon_host.as_deref()
        {
            rows = self
                .remote
                .delegations
                .iter()
                .filter(|t| t.host == host && t.parent == daemon_parent)
                .map(|t| {
                    let is_worker = t.is_worker();
                    let (label, detail, rerouted_from, needs_approval) =
                        build_label_and_detail(&t.status, is_worker);
                    let detail = detail.or_else(|| {
                        let parts = [t.running_for(), t.activity.clone()];
                        let parts: Vec<String> = parts.into_iter().flatten().collect();
                        (!parts.is_empty()).then(|| parts.join(" · "))
                    });
                    Row {
                        source: RowRef::Daemon {
                            host: t.host.clone(),
                            parent: t.parent.clone(),
                            task: t.status.task.clone(),
                            delivered: t.delivered,
                        },
                        label,
                        state: t.status.state,
                        chat: t.chat_location(),
                        root: t.chat_root(),
                        resumable: t.resumable,
                        error: t.status.error.clone(),
                        detail,
                        rerouted_from,
                        needs_approval: needs_approval || t.needs_approval,
                        discardable: t.discardable,
                        dismissable: t.status.state.ended()
                            && t.delivered
                            && !t.in_use
                            && !t.preparing
                            && !t.cleaning_up,
                    }
                })
                .collect();
        }
        if rows.is_empty() {
            return;
        }
        let fold_id = egui::Id::new(("composer_agents_folded", key.workspace_idx, key.session_idx));
        let mut folded = ui
            .ctx()
            .data(|d| d.get_temp::<bool>(fold_id))
            .unwrap_or(false);
        let active = rows.iter().filter(|r| !r.state.ended()).count();
        let approvals = rows
            .iter()
            .filter(|r| !r.state.ended() && r.needs_approval)
            .count();
        let failed = rows
            .iter()
            .filter(|r| {
                matches!(
                    r.state,
                    TaskState::Failed | TaskState::Interrupted | TaskState::Rejected
                )
            })
            .count();
        let unmerged = rows
            .iter()
            .filter(|r| r.state.ended() && r.discardable)
            .count();
        let completed = rows
            .iter()
            .filter(|r| r.state == TaskState::Completed)
            .count();
        // Folded, the header still says what needs attention.
        let summary = if !folded {
            None
        } else if approvals > 0 {
            let verb = if approvals == 1 { "needs" } else { "need" };
            Some((format!("· {approvals} {verb} you"), c_warning_fg()))
        } else if failed > 0 {
            Some((format!("· {failed} failed"), c_error_fg()))
        } else if active > 0 {
            Some((format!("· {active} running"), c_accent()))
        } else if unmerged > 0 {
            Some((format!("· {unmerged} ready to merge"), c_text()))
        } else {
            None
        };
        // The assistant hands work to project chats: tasks, not subagents.
        let noun = if self.is_assistant_workspace(key.workspace_idx) {
            "Tasks"
        } else {
            "Subagents"
        };
        crate::app::composer::tray_fold_header(
            ui,
            fold_id,
            &mut folded,
            ICON_AGENT,
            &format!("{noun} {completed}/{}", rows.len()),
            summary.as_ref().map(|(s, c)| (s.as_str(), *c)),
        );
        if folded {
            ui.add_space(4.0);
            return;
        }
        let mut open: Option<usize> = None;
        let mut resume: Option<usize> = None;
        let mut stop: Option<usize> = None;
        let mut dismiss: Option<usize> = None;
        let mut discard: Option<usize> = None;
        let mut merge: Option<usize> = None;
        for (ri, row) in rows.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (text, color) = match row.state {
                    _ if row.needs_approval => ("Needs you", c_warning_fg()),
                    TaskState::Starting => ("Starting", c_text_muted()),
                    TaskState::Running => ("Working", c_accent()),
                    TaskState::Completed => ("Done", c_success()),
                    TaskState::Failed => ("Failed", c_error_fg()),
                    TaskState::Interrupted => ("Interrupted", c_warning_fg()),
                    TaskState::Cancelled => ("Stopped", c_text_muted()),
                    TaskState::Rejected => ("Not started", c_error_fg()),
                };
                if !row.needs_approval && !row.state.ended() {
                    crate::theme::small_spinner(ui);
                }
                let reroute_note = row
                    .rerouted_from
                    .as_deref()
                    .map(|from| format!("rerouted from {from} (out of quota)"));
                let state_label = ui.label(RichText::new(text).size(FS_SMALL).color(color));
                if let Some(error) = &row.error {
                    state_label.on_hover_text(error);
                } else if let Some(note) = &reroute_note {
                    state_label.on_hover_text(note);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if row.dismissable
                        && crate::ui::chrome::dismiss_button(ui)
                            .on_hover_text("Dismiss")
                            .clicked()
                    {
                        dismiss = Some(ri);
                    }
                    if row.resumable
                        && crate::ui::chrome::mini_button(ui, "Resume")
                            .on_hover_text("Go on where it was cut short")
                            .clicked()
                    {
                        resume = Some(ri);
                    }
                    if row.state.ended()
                        && row.discardable
                        && crate::ui::chrome::mini_button(ui, "Discard")
                            .on_hover_text("Remove its work tree and its changes")
                            .clicked()
                    {
                        discard = Some(ri);
                    }
                    if row.state.ended()
                        && row.discardable
                        && crate::ui::chrome::mini_button(ui, "Merge")
                            .on_hover_text(
                                "Apply its changes to the workspace as uncommitted changes, then remove its work tree",
                            )
                            .clicked()
                    {
                        merge = Some(ri);
                    }
                    if !row.state.ended()
                        && crate::ui::chrome::mini_button(ui, "Stop")
                            .on_hover_text("Stop this task")
                            .clicked()
                    {
                        stop = Some(ri);
                    }
                    let label = if row.needs_approval { "Answer" } else { "Open" };
                    if row.chat.is_some()
                        && crate::ui::chrome::mini_button(ui, label)
                            .on_hover_text("Show the task's chat")
                            .clicked()
                    {
                        open = Some(ri);
                    }
                    // Why it failed, after its title: the report only reaches the parent agent.
                    let detail_text = match (&reroute_note, &row.detail) {
                        (Some(note), Some(detail)) => Some(format!("{note} · {detail}")),
                        (Some(note), None) => Some(note.clone()),
                        (None, Some(detail)) => Some(detail.clone()),
                        (None, None) => None,
                    };
                    let text = match (&row.error, &reroute_note, &detail_text) {
                        (Some(error), Some(note), _) => {
                            format!("{} · {note} — {}", row.label, one_line(error))
                        }
                        (Some(error), None, _) => format!("{} — {}", row.label, one_line(error)),
                        (None, _, Some(detail)) => format!("{} — {detail}", row.label),
                        (None, _, None) => row.label.clone(),
                    };
                    let hover = match (&row.error, &reroute_note) {
                        (Some(error), Some(note)) => format!("{note}\n{error}"),
                        (Some(error), None) => error.clone(),
                        (None, _) => text.clone(),
                    };
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(&text).size(FS_SMALL))
                                .truncate()
                                .selectable(false),
                        )
                        .on_hover_text(hover);
                    });
                });
            });
        }
        ui.add_space(4.0);
        if let Some(ri) = merge {
            match &rows[ri].source {
                RowRef::Local(index) => {
                    let t = &self.conv.delegations[*index];
                    let (dir, id) = (t.dir.clone(), t.status.task.clone());
                    if let Err(e) = self.begin_merge(&dir, &id, None) {
                        self.notify_composer(e);
                    }
                }
                RowRef::Daemon {
                    host, parent, task, ..
                } => {
                    self.remote_merge_delegation(host, parent, task);
                }
            }
        }
        if let Some(ri) = stop {
            match &rows[ri].source {
                RowRef::Local(index) => self.cancel_delegation(*index),
                RowRef::Daemon {
                    host, parent, task, ..
                } => {
                    self.remote_cancel_delegation(host, parent, task);
                }
            }
        } else if let Some(ri) = discard {
            match &rows[ri].source {
                RowRef::Local(index) => self.discard_worker(*index),
                RowRef::Daemon {
                    host, parent, task, ..
                } => {
                    self.remote_discard_delegation(host, parent, task);
                }
            }
        } else if let Some(ri) = dismiss {
            match &rows[ri].source {
                RowRef::Local(index) if self.conv.delegations[*index].dismissable() => {
                    let t = self.conv.delegations.remove(*index);
                    let _ = std::fs::remove_file(crate::delegation::status_path(
                        &crate::delegation::worker_records(&t.parent),
                        &t.status.task,
                    ));
                    let _ = std::fs::remove_file(crate::delegation::status_path(
                        &t.dir,
                        &t.status.task,
                    ));
                }
                RowRef::Daemon {
                    host,
                    parent,
                    task,
                    delivered: true,
                } => {
                    self.remote_dismiss_delegation(host, parent, task);
                }
                _ => {}
            }
        }
        if let Some(ri) = resume
            && let RowRef::Daemon {
                host, parent, task, ..
            } = &rows[ri].source
        {
            self.remote_resume_delegation(host, parent, task);
        }
        if let Some(row) = open.map(|ri| &rows[ri])
            && let Some(chat) = &row.chat
        {
            self.open_chat_in(chat, row.root.as_deref());
        }
    }
}
