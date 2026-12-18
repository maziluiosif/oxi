//! Orchestrator team composition, worker record persistence / lead ownership, prompt and report
//! formatting, and status helpers.

use std::path::{Path, PathBuf};

use super::DelegatedTask;
use crate::app::{OxiApp, SessionKey};
use crate::delegation::{Status, TaskState};
use crate::model::{AssistantBlock, MsgRole};
use crate::orchestrator::Access;

/// The preamble of a delegated task's prompt.
pub(crate) fn task_prompt(parent: &str, prompt: &str) -> String {
    format!(
        "Another agent ({parent}) working in oxi delegated this task to you. Work on it, then end \
         with a concise report of what you did and found: it is passed back to that agent.\n\n\
         Task:\n{prompt}"
    )
}

/// The preamble of an orchestrator worker's first prompt.
pub(crate) fn worker_prompt(lead: &str, access: Access, own_tree: bool, prompt: &str) -> String {
    let place = match (access, own_tree) {
        (Access::ReadOnly, _) => {
            "This is a read-only task: do not change, create or delete files. Read, run read-only \
             commands, and report."
        }
        (Access::Edit, true) => {
            "You work in your own git work tree (the current folder), a copy of the user's \
             workspace; other agents work in parallel elsewhere. Change files only here. Do not \
             commit, push, or switch branches: oxi brings your uncommitted changes back."
        }
        (Access::Edit, false) => {
            "You work directly in the user's workspace (the current folder). Do not commit, push, \
             or switch branches."
        }
    };
    format!(
        "You are a worker on a team led by another agent ({lead}) in oxi. {place}\n\
         Work on the task below, verify what you can (build, tests), then end with a concise \
         report for the lead: what you did, files changed, how you verified it, and anything \
         left open. You may get follow-ups in this chat.\n\nTask:\n{prompt}"
    )
}

/// What goes back to the parent chat when a task ends.
pub(crate) fn report_message(status: &Status) -> String {
    format!("[Delegated task] {}", crate::delegation::describe(status))
}

/// What goes back to a lead when the workers of a batch ended.
pub(crate) fn workers_report(statuses: &[&Status]) -> String {
    let mut text = String::from(if statuses.len() == 1 {
        "[Worker finished]"
    } else {
        "[Workers finished]"
    });
    text.push_str(
        "\nWorker output for the lead to review. Each quoted report comes from the named worker.",
    );
    for status in statuses {
        text.push_str("\n\n");
        text.push_str(
            &crate::delegation::describe(status)
                .lines()
                .map(|l| format!("> {l}"))
                .collect::<Vec<_>>()
                .join("\n"),
        );
        if let Some(w) = &status.worker
            && w.access == Access::Edit
            && w.turns > 0
        {
            text.push_str(if w.cwd != w.root {
                "\n(Changes are in its own work tree: check them with worker_diff, then merge_worker or stop_worker with discard.)"
            } else {
                "\n(It edited the workspace directly.)"
            });
        }
    }
    text
}

/// What a worker chat is doing, from its last reply: its latest tool call.
pub(crate) fn activity_of(messages: &[crate::model::ChatMessage]) -> Option<String> {
    let reply = messages.last().filter(|m| m.role == MsgRole::Assistant)?;
    reply.blocks.iter().rev().find_map(|b| match b {
        AssistantBlock::Tool {
            name,
            metadata,
            args_summary,
            ..
        } => {
            let title = metadata
                .as_ref()
                .map(|m| m.title.trim().to_string())
                .filter(|t| !t.is_empty())
                .or_else(|| {
                    args_summary
                        .as_deref()
                        .map(|a| format!("{name} {}", one_line(a)))
                })
                .unwrap_or_else(|| name.clone());
            Some(cut_chars(&title, 120))
        }
        AssistantBlock::Answer(t) if !t.trim().is_empty() => Some("writing its report".into()),
        _ => None,
    })
}

fn cut_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        format!("{}…", text.chars().take(max).collect::<String>())
    }
}

/// The lead's team: the worker slots from Settings > Orchestrator, or, when there are none,
/// every configured agent with its selected model. `configured` lists the configured providers.
pub(crate) fn orchestrator_team(
    settings: &crate::settings::AppSettings,
    configured: &[crate::settings::LlmProviderKind],
    remote: bool,
) -> crate::orchestrator::Team {
    use crate::settings::WorkerSlot;
    let orch = &settings.orchestrator;
    let slots: Vec<WorkerSlot> = if !orch.workers.is_empty() {
        orch.workers
            .iter()
            .filter(|s| s.enabled && !s.provider.is_pseudo())
            .cloned()
            .collect()
    } else {
        let mut kinds: Vec<_> = configured
            .iter()
            .copied()
            .filter(|k| k.is_acp() && !k.is_pseudo())
            .collect();
        if !kinds.contains(&orch.lead_provider) && !orch.lead_provider.is_pseudo() {
            kinds.insert(0, orch.lead_provider);
        }
        kinds
            .into_iter()
            .map(|provider| WorkerSlot {
                provider,
                model: String::new(),
                note: String::new(),
                enabled: true,
            })
            .collect()
    };
    let now = crate::router::quota::now_secs();
    let members = slots
        .into_iter()
        .map(|slot| {
            let kind = slot.provider;
            let selected = settings.provider(kind).model_id.trim().to_string();
            let model = if slot.model.trim().is_empty() {
                selected
            } else {
                slot.model.trim().to_string()
            };
            let effective_model = if model == "default" {
                String::new()
            } else {
                model
            };
            let snap = crate::router::quota::snapshot(kind);
            let cooldown = crate::router::quota::cooldown_for(kind, &effective_model);
            let snap_exhausted = snap
                .as_ref()
                .is_some_and(|s| s.is_exhausted_for(&effective_model, now));
            let exhausted = cooldown.is_some() || snap_exhausted;
            let used_pct = snap.as_ref().and_then(|s| s.used_pct_for(&effective_model));
            let quota = snap.and_then(|snap| {
                let applicable: Vec<_> = snap
                    .windows
                    .iter()
                    .filter(|w| w.applies_to(&effective_model))
                    .collect();
                let windows: Vec<_> = if applicable.is_empty() {
                    snap.windows.iter().collect()
                } else {
                    applicable
                };
                let mut parts: Vec<String> = windows.into_iter().map(|w| w.summary(now)).collect();
                if snap.credits_left.is_some_and(|c| c <= 0.0) {
                    parts.push("$0.00 credit left".into());
                }
                if snap_exhausted {
                    let exhausted_label = match snap.reset_in(&effective_model, now) {
                        Some(secs) => format!(
                            "limit reached (resets in {})",
                            crate::router::decide::short_duration(secs)
                        ),
                        None => "limit reached".into(),
                    };
                    parts.insert(0, exhausted_label);
                }
                (!parts.is_empty()).then(|| parts.join(", "))
            });
            let quota = match cooldown {
                Some(secs) => Some(format!(
                    "rate limited for {}{}",
                    crate::router::decide::short_duration(secs),
                    quota.map(|q| format!(", {q}")).unwrap_or_default()
                )),
                None => quota,
            };
            crate::orchestrator::Member {
                agent: crate::orchestrator::agent_name(kind),
                provider: kind.slug().to_string(),
                label: crate::app::composer::composer_provider_label(kind).to_string(),
                model: effective_model,
                any_model: slot.model.trim().is_empty(),
                note: slot.note,
                quota,
                exhausted,
                used_pct,
            }
        })
        .collect();
    crate::orchestrator::Team {
        members,
        max_workers: orch.max_workers(),
        remote,
    }
}

/// If a worker failed over mid-turn to another team subscription, reflect its new provider/model
/// on `status` so the UI and lead report match who actually did the work.
pub(crate) fn sync_worker_route_status(
    status: &mut Status,
    routed: Option<(crate::settings::LlmProviderKind, String)>,
) -> bool {
    let Some((provider, model)) = routed else {
        return false;
    };
    let slug = provider.slug();
    if status.provider == slug {
        return false;
    }
    let previous = crate::delegation::parse_provider(&status.provider)
        .map(|k| crate::app::composer::composer_provider_label(k).to_string())
        .unwrap_or_else(|| status.provider.clone());
    status.provider = slug.to_string();
    status.model = if model == "default" {
        String::new()
    } else {
        model
    };
    if let Some(w) = status.worker.as_mut()
        && w.rerouted_from.is_none()
    {
        w.rerouted_from = Some(previous);
    }
    true
}

/// If a worker failed over mid-turn to another team subscription, reflect its new provider/model
/// on `task.status` so the UI and lead report match who actually did the work.
pub(super) fn sync_worker_route(
    task: &mut DelegatedTask,
    routed: Option<(crate::settings::LlmProviderKind, String)>,
) -> bool {
    sync_worker_route_status(&mut task.status, routed)
}

/// The checkout identity shared by every lead, including roots opened via a subdirectory or alias.
pub(crate) fn checkout_path(root: &str) -> PathBuf {
    let root = Path::new(root);
    let checkout = git2::Repository::discover(root)
        .ok()
        .and_then(|r| r.workdir().map(Path::to_owned))
        .unwrap_or_else(|| root.to_owned());
    checkout.canonicalize().unwrap_or(checkout)
}

/// First non-blank line of `text`.
pub(super) fn one_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
}

impl OxiApp {
    pub(in crate::app) fn restore_worker_records(&mut self) {
        let parents: Vec<_> = self
            .conv
            .workspaces
            .iter()
            .flat_map(|ws| &ws.sessions)
            .filter_map(|s| s.session_file.as_ref())
            .map(|file| crate::orchestrator::Role::Lead.session_key(file))
            .collect();
        for parent in parents {
            if crate::delegation::worker_records(&parent)
                .join("status")
                .is_dir()
            {
                let _ = self.claim_lead(&parent);
            }
        }
    }

    pub(super) fn claim_lead(&mut self, parent: &str) -> Result<(), String> {
        if parent.starts_with("mem:") || self.conv.worker_owners.contains_key(parent) {
            return Ok(());
        }
        let lease = crate::delegation::reserve_lead(parent)?
            .ok_or("Another oxi window owns the workers of this lead chat.")?;
        self.conv.worker_owners.insert(parent.to_owned(), lease);
        let dir = crate::delegation::dir_for(parent);
        let records = crate::delegation::worker_records(parent).join("status");
        for entry in std::fs::read_dir(records).into_iter().flatten().flatten() {
            let Some(mut record) = std::fs::read(entry.path())
                .ok()
                .and_then(|b| serde_json::from_slice::<crate::delegation::WorkerRecord>(&b).ok())
            else {
                continue;
            };
            if !crate::delegation::safe_task_id(&record.status.task)
                || self.task_index(&dir, &record.status.task).is_some()
                || record.status.worker.is_none()
            {
                continue;
            }
            if !record.status.state.ended() {
                record.status.state = TaskState::Failed;
                record.status.error = Some("The worker was interrupted by an app restart.".into());
                record.delivered = false;
            }
            if let Some(w) = record.status.worker.as_mut() {
                w.activity = None;
                w.needs_approval = false;
                if !w.released
                    && record
                        .status
                        .worktree
                        .as_ref()
                        .is_some_and(|p| matches!(Path::new(p).try_exists(), Ok(false)))
                {
                    record.status.error = Some(format!("Its work tree is missing at {}.", w.cwd));
                }
            }
            let task = DelegatedTask {
                dir: dir.clone(),
                parent: parent.to_string(),
                status: record.status,
                prompt: String::new(),
                plan_mode: false,
                prep_rx: None,
                ended_at: None,
                delivered: record.delivered,
                discard_pending: false,
                cleanup: None,
                checkout_lease: None,
                parent_deleted: false,
            };
            task.save();
            self.conv.delegations.push(task);
        }
        Ok(())
    }

    /// Before each of a lead's turns: who it may hand work to, with quota left, in its mailbox.
    pub(crate) fn write_orchestrator_team(
        &mut self,
        key: SessionKey,
        settings: &crate::settings::AppSettings,
    ) {
        if !crate::delegation::available() {
            return;
        }
        let parent = self.acp_session_key(key);
        let dir = crate::delegation::dir_for(&parent);
        if crate::delegation::worker_records(&parent)
            .join("status")
            .is_dir()
        {
            let _ = self.claim_lead(&parent);
        }
        let configured = self.cached_configured_providers(&self.conv.git_ctx);
        let team = orchestrator_team(settings, &configured, self.is_remote_key(key));
        crate::orchestrator::write_team(&dir, &team);
    }
}
