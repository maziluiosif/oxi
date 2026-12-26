use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui;

use super::*;
use crate::app::state::Workspace;
use crate::delegation::{Request, Status, TaskState};
use crate::model::{AssistantBlock, MsgRole};
use crate::orchestrator::{Access, WorkerInfo, WorkerRequest};

#[test]
fn a_delegated_task_runs_as_its_own_chat_and_reports_back_to_its_parent() {
    crate::secrets::use_mock_store();
    let root = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-delegate", "d");
    std::fs::create_dir_all(&root).unwrap();
    let mut app = OxiApp::new();
    app.conn.no_session = true;
    let parent = app.active_session_key();
    app.session_mut_by_key(parent).session_file =
        Some(root.join("parent.jsonl").display().to_string());
    app.conv.workspaces[parent.workspace_idx].root_path = root.to_string_lossy().into_owned();
    let dir = crate::delegation::dir_for(&app.acp_session_key(parent));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("requests")).unwrap();
    // What the parent's `delegate_task` tool drops in its mailbox.
    let request = Request::Delegate {
        task: "dtest".into(),
        provider: "openai".into(),
        model: Some("gpt-test".into()),
        prompt: "Review the parser".into(),
        title: Some("Review".into()),
        worktree: false,
    };
    std::fs::write(
        dir.join("requests/1-dtest.json"),
        serde_json::to_vec(&request).unwrap(),
    )
    .unwrap();
    let sessions_before = app.conv.workspaces[parent.workspace_idx].sessions.len();
    let ctx = egui::Context::default();
    app.poll_delegations_now(&ctx);

    let status = crate::delegation::read_status(&dir, "dtest").unwrap();
    assert_eq!(status.state, TaskState::Running);
    assert_eq!(status.model, "gpt-test");
    let sessions = &app.conv.workspaces[parent.workspace_idx].sessions;
    assert_eq!(
        sessions.len(),
        sessions_before + 1,
        "the task got a chat of its own"
    );
    let child = sessions.last().unwrap();
    assert_eq!(child.title, "Review");
    assert_eq!(
        child
            .config
            .as_ref()
            .map(|c| (c.provider, c.model_id.as_str())),
        Some((crate::settings::LlmProviderKind::OpenAi, "gpt-test"))
    );
    assert!(
        child.messages[0]
            .text
            .contains("delegated this task to you")
    );
    assert!(child.messages[0].text.ends_with("Review the parser"));

    // The child's agent fails (no API key here); the parent gets the report.
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(20) {
        app.drain_agent(&ctx);
        app.poll_delegations(&ctx);
        let parent_got_it = app
            .session_by_key(parent)
            .messages
            .iter()
            .any(|m| m.text.starts_with("[Delegated task]"));
        if parent_got_it {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let status = crate::delegation::read_status(&dir, "dtest").unwrap();
    assert_eq!(status.state, TaskState::Failed);
    let report = app
        .session_by_key(parent)
        .messages
        .iter()
        .find(|m| m.text.starts_with("[Delegated task]"))
        .expect("the report went back to the parent")
        .text
        .clone();
    assert!(
        report.contains("Task dtest (OpenAI Compatible · gpt-test): failed"),
        "{report}"
    );
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(root);
}

fn git(dir: &Path, args: &[&str]) {
    let ok = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
        .status
        .success();
    assert!(ok, "git {args:?}");
}

fn test_lead(root: &Path) -> (OxiApp, SessionKey, PathBuf) {
    crate::secrets::use_mock_store();
    std::fs::create_dir_all(root).unwrap();
    let (mut app, lead) = lead_app(root);
    app.conv.settings.orchestrator.lead_provider = crate::settings::LlmProviderKind::OpenAi;
    app.set_active_session_provider(crate::settings::LlmProviderKind::Orchestrator);
    app.session_mut_by_key(lead).session_file = Some(root.join("lead.jsonl").display().to_string());
    let dir = crate::delegation::dir_for(&app.acp_session_key(lead));
    (app, lead, dir)
}

/// An app whose only workspace is `root`, with one blank chat (the future lead) active,
/// whose workers stay on the fixture provider.
///
/// Tests in this process share one config dir, and `OxiApp::new` restores the workspaces
/// and chats other tests saved there: the active chat could be another test's worker. The
/// quota board is process-wide too: another test's OpenAI cooldown would reroute
/// `spawn_workers` to whichever ACP agents are installed, and a real agent would run.
fn lead_app(root: &Path) -> (OxiApp, SessionKey) {
    let mut app = OxiApp::new();
    app.conn.no_session = true;
    app.conv.workspaces = vec![Workspace {
        root_path: root.to_string_lossy().into_owned(),
        sessions: vec![OxiApp::blank_session("lead")],
        active: 0,
        sidebar_folded: false,
        pinned: Vec::new(),
        archived: Vec::new(),
        folded_groups: Vec::new(),
        added_at: None,
        worktree: None,
    }];
    app.conv.active_workspace = 0;
    app.flow.sessions.clear();
    app.conv.settings.orchestrator.workers = vec![crate::settings::WorkerSlot {
        provider: crate::settings::LlmProviderKind::OpenAi,
        model: String::new(),
        note: String::new(),
        enabled: true,
    }];
    // Another test's process-wide OpenAI cooldown must not park fixture workers in
    // `wait_for_quota` for minutes.
    app.conv.settings.router.wait_for_quota = false;
    let lead = app.active_session_key();
    (app, lead)
}

fn request(task: &str, access: Access) -> WorkerRequest {
    WorkerRequest {
        task: task.into(),
        provider: "openai".into(),
        model: "fixture".into(),
        title: task.into(),
        prompt: "Review the changes".into(),
        access,
        isolate: false,
        rerouted_from: None,
    }
}

fn wait_for(app: &mut OxiApp, condition: impl Fn(&OxiApp) -> bool) {
    let start = Instant::now();
    while !condition(app) {
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "worker did not reach expected state"
        );
        app.drain_agent(&egui::Context::default());
        app.follow_delegations();
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn disabled_worker_slots_stay_disabled() {
    use crate::settings::{AppSettings, LlmProviderKind, WorkerSlot};
    let mut settings = AppSettings::default();
    let available = [LlmProviderKind::CodexAcp];
    assert!(
        !orchestrator_team(&settings, &available, false)
            .members
            .is_empty()
    );
    settings.orchestrator.workers.push(WorkerSlot {
        provider: available[0],
        model: String::new(),
        note: String::new(),
        enabled: false,
    });
    assert!(
        orchestrator_team(&settings, &available, false)
            .members
            .is_empty()
    );
}

#[test]
fn spawn_workers_reroutes_exhausted_subscription_to_other_enabled_team_member() {
    use crate::router::quota::{QuotaSnapshot, UsageWindow};
    use crate::settings::{LlmProviderKind, WorkerSlot};

    let _quota_guard = crate::router::quota::TEST_LOCK.blocking_lock();
    let root = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-quota-fallback", "d");
    let (mut app, _, dir) = test_lead(&root);
    let now = crate::router::quota::now_secs();
    // Claude is at 0% quota left (5h 100% used).
    crate::router::quota::set_snapshot_for_tests(
        LlmProviderKind::ClaudeCodeAcp,
        QuotaSnapshot {
            windows: vec![UsageWindow {
                label: "5h".into(),
                used_pct: 100.0,
                resets_at: Some(now + 3600),
                model_scope: None,
            }],
            limit_reached: true,
            ..Default::default()
        },
    );
    // OpenAi (representing another enabled slot with quota) has plenty left;
    // Codex is explicitly disabled so it must never be picked as a fallback.
    crate::router::quota::clear_snapshot_for_tests(LlmProviderKind::OpenAi);
    crate::router::quota::clear_cooldown(LlmProviderKind::OpenAi);
    crate::router::quota::clear_snapshot_for_tests(LlmProviderKind::CodexAcp);
    crate::router::quota::clear_cooldown(LlmProviderKind::CodexAcp);
    app.conv.settings.orchestrator.workers = vec![
        WorkerSlot {
            provider: LlmProviderKind::ClaudeCodeAcp,
            model: "opus".into(),
            note: "frontend UI".into(),
            enabled: true,
        },
        WorkerSlot {
            provider: LlmProviderKind::CodexAcp,
            model: "gpt-6.2-astra".into(),
            note: "backend".into(),
            enabled: false,
        },
        WorkerSlot {
            provider: LlmProviderKind::OpenAi,
            model: "fallback-model".into(),
            note: "docs only".into(),
            enabled: true,
        },
    ];

    let team = orchestrator_team(
        &app.conv.settings,
        &[
            LlmProviderKind::ClaudeCodeAcp,
            LlmProviderKind::CodexAcp,
            LlmProviderKind::OpenAi,
        ],
        false,
    );
    assert_eq!(team.members.len(), 2);
    assert!(team.members[0].exhausted);
    assert!(!team.members[1].exhausted);
    assert_eq!(team.fallback_member().unwrap().provider, "openai");

    let mut req = request("rerouted", Access::ReadOnly);
    req.provider = "claudecodeacp".into();
    req.model = "opus".into();
    app.spawn_workers(&dir, "b1", vec![req]);

    let status = crate::delegation::read_status(&dir, "rerouted").unwrap();
    assert_eq!(status.provider, "openai");
    assert_eq!(status.model, "fallback-model");
    assert_eq!(
        status
            .worker
            .as_ref()
            .and_then(|w| w.rerouted_from.as_deref()),
        Some("Claude")
    );

    crate::router::quota::clear_snapshot_for_tests(LlmProviderKind::ClaudeCodeAcp);
    crate::router::quota::clear_cooldown(LlmProviderKind::ClaudeCodeAcp);
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn orchestrator_team_uses_scoped_cooldown_and_latest_overlapping_reset() {
    use crate::router::quota::{QuotaSnapshot, UsageWindow};
    use crate::settings::{AppSettings, LlmProviderKind, WorkerSlot};

    let _quota_guard = crate::router::quota::TEST_LOCK.blocking_lock();
    let agy = LlmProviderKind::AntigravityAcp;
    let claude = LlmProviderKind::ClaudeCodeAcp;
    let now = crate::router::quota::now_secs();
    crate::router::quota::clear_cooldown(agy);
    crate::router::quota::clear_snapshot_for_tests(agy);
    crate::router::quota::clear_cooldown(claude);
    crate::router::quota::clear_snapshot_for_tests(claude);

    crate::router::quota::start_cooldown(
        agy,
        "claude-opus-4-6",
        "rate limit",
        std::time::Duration::from_secs(600),
    );
    crate::router::quota::set_snapshot_for_tests(
        claude,
        QuotaSnapshot {
            windows: vec![
                UsageWindow {
                    label: "5h".into(),
                    used_pct: 100.0,
                    resets_at: Some(now + 3_600),
                    model_scope: None,
                },
                UsageWindow {
                    label: "7d".into(),
                    used_pct: 100.0,
                    resets_at: Some(now + 2 * 86_400),
                    model_scope: None,
                },
            ],
            updated_at: now,
            ..Default::default()
        },
    );

    let mut settings = AppSettings::default();
    settings.orchestrator.workers = vec![
        WorkerSlot {
            provider: agy,
            model: "claude-opus-4-6".into(),
            note: String::new(),
            enabled: true,
        },
        WorkerSlot {
            provider: agy,
            model: "gemini-2.5-pro".into(),
            note: String::new(),
            enabled: true,
        },
        WorkerSlot {
            provider: claude,
            model: "claude-sonnet-4-6".into(),
            note: String::new(),
            enabled: true,
        },
    ];

    let team = orchestrator_team(&settings, &[agy, claude], false);
    assert_eq!(team.members.len(), 3);
    assert!(
        team.members[0].exhausted,
        "scoped cooldown must mark agy claude slot exhausted"
    );
    assert!(
        !team.members[1].exhausted,
        "agy gemini slot must stay available during claude|gpt cooldown"
    );
    assert!(team.members[2].exhausted);
    assert!(
        team.members[2]
            .quota
            .as_deref()
            .is_some_and(|q| q.contains("limit reached (resets in 2d")),
        "expected latest overlapping reset, got: {:?}",
        team.members[2].quota
    );

    crate::router::quota::clear_cooldown(agy);
    crate::router::quota::clear_snapshot_for_tests(claude);
}

#[test]
fn preparation_failures_wake_the_lead_with_one_literal_report() {
    let root = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-prep-report", "d");
    let (mut app, lead, dir) = test_lead(&root);
    crate::fsutil::write_atomic(&root.join("note.txt"), b"file contents stay private").unwrap();
    // Both editors require work trees, but this workspace is an ordinary folder.
    app.spawn_workers(
        &dir,
        "batch",
        vec![request("wa", Access::Edit), request("wb", Access::Edit)],
    );
    wait_for(&mut app, |a| {
        a.conv.delegations.iter().all(|t| t.status.state.ended())
    });
    assert!(
        app.conv
            .delegations
            .iter()
            .all(|t| t.status.state == TaskState::Rejected && !t.delivered)
    );
    app.conv.delegations[0].status.result = Some("Inspect @note.txt".into());
    app.current_composer_mut().input = "unfinished draft".into();
    wait_for(&mut app, |a| a.conv.delegations.iter().all(|t| t.delivered));
    let reports: Vec<_> = app
        .session_by_key(lead)
        .messages
        .iter()
        .filter(|m| crate::orchestrator::is_worker_report(&m.text))
        .collect();
    assert_eq!(reports.len(), 1);
    let report = &reports[0].text;
    assert!(
        report.contains("Task wa")
            && report.contains("Task wb")
            && report.contains("not a git repository")
    );
    assert!(
        report.contains("> Inspect @note.txt") && !report.contains("file contents stay private")
    );
    assert_eq!(app.current_composer().input, "unfinished draft");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn followup_reserves_capacity_and_the_checkout_across_leads() {
    let root = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-worker-admission", "d");
    let (mut app, lead, dir) = test_lead(&root);
    git(&root, &["init", "-q"]);
    std::fs::create_dir_all(root.join("nested")).unwrap();
    app.spawn_workers(
        &dir,
        "first",
        vec![
            request("editor", Access::Edit),
            request("reader", Access::ReadOnly),
        ],
    );
    wait_for(&mut app, |a| {
        a.conv.delegations.iter().all(|t| t.status.state.ended())
    });
    let reader = app.task_index(&dir, "reader").unwrap();
    let key = app
        .chat_by_file(app.conv.delegations[reader].status.chat.as_deref().unwrap())
        .unwrap();
    assert!(app.run_state(key).unwrap().last_turn_planned);
    app.select_session_in_workspace(key.workspace_idx, key.session_idx);
    app.set_active_session_model("changed".into());
    app.set_active_session_effort("high".into());
    app.select_session_in_workspace(lead.workspace_idx, lead.session_idx);
    assert!(app.acp_session_key(key).ends_with("#worker"));
    app.run_state_mut(key).plan_mode = false;
    app.message_worker(&dir, "reader", "review again".into())
        .unwrap();
    assert!(app.run_state(key).unwrap().last_turn_planned);
    app.conv.settings.orchestrator.max_workers = 1;
    assert!(
        app.message_worker(&dir, "editor", "edit".into())
            .unwrap_err()
            .contains("At most 1")
    );
    // A second lead in a different window opens a subdirectory of the same checkout.
    let (mut other, _, other_dir) = test_lead(&root.join("nested"));
    other.spawn_workers(&other_dir, "second", vec![request("other", Access::Edit)]);
    app.conv.settings.orchestrator.max_workers = 5;
    assert!(
        app.message_worker(&dir, "editor", "edit".into())
            .unwrap_err()
            .contains("directly editing")
    );
    other.cancel_delegation(other.task_index(&other_dir, "other").unwrap());
    wait_for(&mut other, |a| {
        a.conv
            .delegations
            .iter()
            .all(|t| t.prep_rx.is_none() && t.checkout_lease.is_none())
    });
    app.message_worker(&dir, "editor", "edit again".into())
        .unwrap();
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn restart_restores_handoff_and_a_failed_merge_preserves_its_tree() {
    let root = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-restart-worker", "d");
    let (mut app, _, dir) = test_lead(&root);
    git(&root, &["init", "-q"]);
    git(&root, &["config", "user.name", "Oxi Test"]);
    git(&root, &["config", "user.email", "oxi@example.com"]);
    crate::fsutil::write_atomic(&root.join("image.bin"), &[0, 1, 2]).unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "base"]);
    let mut editor = request("isolated", Access::Edit);
    editor.isolate = true;
    app.spawn_workers(&dir, "batch", vec![editor]);
    wait_for(&mut app, |a| {
        a.conv
            .delegations
            .iter()
            .any(|t| t.status.task == "isolated" && t.status.state.ended())
    });
    let saved = crate::delegation::read_status(&dir, "isolated").unwrap();
    let wt = PathBuf::from(saved.worktree.as_ref().unwrap());
    assert!(saved.worker.as_ref().unwrap().base.is_some());
    drop(app);
    std::fs::remove_dir_all(&dir).unwrap();
    let (mut app, _, _) = test_lead(&root);
    app.restore_worker_records();
    assert_eq!(
        crate::delegation::read_status(&dir, "isolated").unwrap(),
        saved
    );
    crate::fsutil::write_atomic(&wt.join("image.bin"), &[0, 3, 4]).unwrap();
    crate::fsutil::write_atomic(&root.join("image.bin"), &[0, 5, 6]).unwrap();
    let i = app.task_index(&dir, "isolated").unwrap();
    // The fixture provider has no key, so the worker failed; pretend it finished its work.
    app.conv.delegations[i].status.state = TaskState::Completed;
    app.conv.delegations[i].status.error = None;
    app.begin_merge(&dir, "isolated", None).unwrap();
    assert!(app.message_worker(&dir, "isolated", "run".into()).is_err());
    assert!(app.begin_merge(&dir, "isolated", None).is_err());
    wait_for(&mut app, |a| a.conv.delegations[i].cleanup.is_none());
    let status = crate::delegation::read_status(&dir, "isolated").unwrap();
    assert!(!status.worker.unwrap().released);
    assert!(
        status.error.as_deref().unwrap().contains("image.bin"),
        "{:?}",
        status.error
    );
    assert_eq!(std::fs::read(wt.join("image.bin")).unwrap(), [0, 3, 4]);
    assert_eq!(std::fs::read(root.join("image.bin")).unwrap(), [0, 5, 6]);
    app.handle_delegation_request(
        &dir,
        Request::Discard {
            task: "isolated".into(),
        },
    );
    wait_for(&mut app, |a| a.conv.delegations[i].cleanup.is_none());
    assert!(!wt.exists());
    assert!(
        app.conv.delegations[i]
            .status
            .worker
            .as_ref()
            .unwrap()
            .released
    );
    // The failed merge's reason no longer shows once the discard succeeded.
    assert_eq!(app.conv.delegations[i].status.error, None);
    assert_eq!(
        crate::delegation::read_status(&dir, "isolated")
            .unwrap()
            .error,
        None
    );
    // Released, delivered and idle: its row can be dismissed now.
    app.conv.delegations[i].delivered = true;
    assert!(app.conv.delegations[i].dismissable());
    // A merge request for it says it was released instead of claiming its changes are there.
    let err = app.begin_merge(&dir, "isolated", None).unwrap_err();
    assert!(err.contains("released"), "{err}");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn cancellation_owns_the_preparation_until_the_new_tree_and_branch_are_removed() {
    let root = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-cancel-prep", "d");
    let (mut app, _, dir) = test_lead(&root);
    git(&root, &["init", "-q"]);
    git(&root, &["config", "user.name", "Oxi Test"]);
    git(&root, &["config", "user.email", "oxi@example.com"]);
    git(&root, &["commit", "-q", "--allow-empty", "-m", "base"]);
    let mut worker = request("cancelprep", Access::Edit);
    worker.isolate = true;
    app.spawn_workers(&dir, "b", vec![worker]);
    let i = app.task_index(&dir, "cancelprep").unwrap();
    app.cancel_delegation(i);
    wait_for(&mut app, |a| {
        a.conv.delegations[i]
            .status
            .worker
            .as_ref()
            .unwrap()
            .released
    });
    let status = &app.conv.delegations[i].status;
    assert_eq!(status.state, TaskState::Cancelled);
    assert!(status.chat.is_none());
    assert!(!Path::new(status.worktree.as_ref().unwrap()).exists());
    let repo = git2::Repository::open(&root).unwrap();
    assert_eq!(
        repo.branches(Some(git2::BranchType::Local))
            .unwrap()
            .count(),
        1
    );
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn cancellation_during_setup_invalidates_the_initial_prompt() {
    let root = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-cancel-setup", "d");
    let (mut app, _, dir) = test_lead(&root);
    git(&root, &["init", "-q"]);
    git(&root, &["config", "user.name", "Oxi Test"]);
    git(&root, &["config", "user.email", "oxi@example.com"]);
    git(&root, &["commit", "-q", "--allow-empty", "-m", "base"]);
    app.conv
        .settings
        .worktree_setup_scripts
        .insert(root.display().to_string(), "sleep 30".into());
    let mut worker = request("cancelsetup", Access::Edit);
    worker.isolate = true;
    app.spawn_workers(&dir, "b", vec![worker]);
    let i = app.task_index(&dir, "cancelsetup").unwrap();
    wait_for(&mut app, |a| a.conv.delegations[i].status.chat.is_some());
    let key = app
        .chat_by_file(app.conv.delegations[i].status.chat.as_deref().unwrap())
        .unwrap();
    assert_eq!(app.run_state(key).unwrap().queued.len(), 1);
    app.cancel_delegation(i);
    app.send_next_queued(key);
    assert!(app.run_state(key).unwrap().queued.is_empty());
    assert!(app.session_by_key(key).messages.is_empty());
    app.discard_worker(i);
    let start = Instant::now();
    while !app.conv.delegations[i]
        .status
        .worker
        .as_ref()
        .unwrap()
        .released
    {
        assert!(start.elapsed() < Duration::from_secs(10));
        app.drain_worktree_setups(&egui::Context::default());
        app.finish_discards();
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = std::fs::remove_dir_all(root);
}

/// Two editing workers from one `spawn_workers` call get work trees of their own, a
/// read-only one runs in the workspace, all stay off the sidebar, and their reports come
/// back to the lead as one message.
#[test]
fn a_lead_s_editing_workers_get_their_own_work_trees_and_report_together() {
    let _quota_guard = crate::router::quota::TEST_LOCK.blocking_lock();
    crate::router::quota::clear_cooldown(crate::settings::LlmProviderKind::OpenAi);
    crate::router::quota::clear_snapshot_for_tests(crate::settings::LlmProviderKind::OpenAi);
    crate::secrets::use_mock_store();
    let root = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-orch-app", "d");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q"]);
    git(&root, &["config", "user.name", "Oxi Test"]);
    git(&root, &["config", "user.email", "oxi@example.com"]);
    std::fs::write(root.join("a.txt"), "a\n").unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "init"]);
    // Uncommitted work the workers should see.
    std::fs::write(root.join("draft.txt"), "wip\n").unwrap();

    let (mut app, lead) = lead_app(&root);
    app.session_mut_by_key(lead).session_file = Some(root.join("lead.jsonl").display().to_string());
    let mut config = crate::model::SessionConfig::from_provider(
        app.conv
            .settings
            .provider(crate::settings::LlmProviderKind::Orchestrator),
    );
    config.provider = crate::settings::LlmProviderKind::Orchestrator;
    app.session_mut_by_key(lead).config = Some(config);
    let lead_key = app.acp_session_key(lead);
    assert!(lead_key.ends_with("#lead"));
    let dir = crate::delegation::dir_for(&lead_key);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("requests")).unwrap();
    let worker = |task: &str, access| WorkerRequest {
        task: task.into(),
        provider: "openai".into(),
        model: "gpt-test".into(),
        title: task.into(),
        prompt: format!("do {task}"),
        access,
        isolate: false,
        rerouted_from: None,
    };
    let request = Request::Spawn {
        batch: "b1".into(),
        workers: vec![
            worker("wa", Access::Edit),
            worker("wb", Access::Edit),
            worker("wc", Access::ReadOnly),
        ],
    };
    std::fs::write(
        dir.join("requests/1-b1.json"),
        serde_json::to_vec(&request).unwrap(),
    )
    .unwrap();
    let ctx = egui::Context::default();
    app.poll_delegations_now(&ctx);
    let started = Instant::now();
    let mut lead_report = None;
    while started.elapsed() < Duration::from_secs(30) {
        app.drain_agent(&ctx);
        app.poll_delegations(&ctx);
        lead_report = app
            .session_by_key(lead)
            .messages
            .iter()
            .find(|m| m.text.starts_with("[Workers finished]"))
            .map(|m| m.text.clone());
        if lead_report.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let status = |task| crate::delegation::read_status(&dir, task).unwrap();
    let (a, b, c) = (status("wa"), status("wb"), status("wc"));
    let (wa, wb, wc) = (
        a.worker.clone().unwrap(),
        b.worker.clone().unwrap(),
        c.worker.clone().unwrap(),
    );
    assert_ne!(wa.cwd, wa.root, "two editors: each in a work tree: {a:?}");
    assert_ne!(wb.cwd, wb.root, "{b:?}");
    assert_ne!(wa.cwd, wb.cwd);
    assert_eq!(wc.cwd, wc.root, "a reader stays in the workspace");
    assert!(
        Path::new(&wa.cwd).join("draft.txt").is_file(),
        "work trees start from the uncommitted workspace"
    );
    assert!(wa.base.is_some());
    let report = lead_report.expect("one report for the whole batch");
    assert!(
        report.contains("Task wa") && report.contains("Task wb") && report.contains("Task wc"),
        "{report}"
    );
    assert_eq!(
        app.session_by_key(lead)
            .messages
            .iter()
            .filter(|m| m.role == MsgRole::User && m.text.contains("Task w"))
            .count(),
        1
    );
    // Worker chats know their lead, and are kept off the sidebar while it uses them.
    assert!(app.hidden_worker_chat(c.chat.as_deref()), "{c:?}");
    let worktree = a.worktree.clone().unwrap();
    assert!(app.hidden_worker_workspace(&worktree));
    let wc_key = app
        .conv
        .workspaces
        .iter()
        .enumerate()
        .find_map(|(wi, w)| {
            w.sessions
                .iter()
                .position(|s| s.title == "wc")
                .map(|si| app.session_key(wi, si))
        })
        .unwrap();
    assert!(app.acp_session_key(wc_key).ends_with("#worker"));
    assert!(app.run_state(wc_key).unwrap().last_turn_planned);

    // Dropping a worker removes its work tree.
    let index = app.task_index(&dir, "wa").unwrap();
    app.discard_worker(index);
    assert!(!status("wa").worker.unwrap().released);
    let started = Instant::now();
    while !status("wa").worker.unwrap().released && started.elapsed() < Duration::from_secs(10) {
        app.finish_discards();
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(status("wa").worker.unwrap().released);
    assert!(!Path::new(&worktree).exists(), "the work tree is gone");
    if let Some(wt) = status("wb").worktree {
        let _ = crate::git::worktree::remove(
            Path::new(&wt),
            crate::git::worktree::RemoveOptions {
                keep_branch: false,
                force: true,
            },
        );
    }
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn deleting_lead_chat_cancels_running_worker_and_cleans_up_worktree_and_records() {
    let root = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-delete-lead", "d");
    let (mut app, lead, dir) = test_lead(&root);
    git(&root, &["init", "-q"]);
    git(&root, &["config", "user.name", "Oxi Test"]);
    git(&root, &["config", "user.email", "oxi@example.com"]);
    git(&root, &["commit", "-q", "--allow-empty", "-m", "base"]);

    let lead_acp = app.acp_session_key(lead);
    let records_dir = crate::delegation::worker_records(&lead_acp);
    let _ = std::fs::remove_dir_all(&records_dir);

    let mut worker = request("orphan", Access::Edit);
    worker.isolate = true;
    app.spawn_workers(&dir, "b1", vec![worker]);

    wait_for(&mut app, |a| {
        a.conv
            .delegations
            .iter()
            .any(|t| t.status.task == "orphan" && t.status.worktree.is_some())
    });
    let idx = app.task_index(&dir, "orphan").unwrap();
    let wt_str = app.conv.delegations[idx].status.worktree.clone().unwrap();
    let wt = PathBuf::from(&wt_str);
    assert!(wt.exists(), "worker worktree should exist before delete");
    assert!(
        crate::delegation::status_path(&records_dir, "orphan").is_file(),
        "persisted worker record should exist before delete"
    );
    assert!(app.conv.worker_owners.contains_key(&lead_acp));

    // Simulate the worker still actively running when the user deletes its lead chat.
    app.conv.delegations[idx].status.state = TaskState::Running;
    if let Some(worker_key) = app.conv.delegations[idx]
        .status
        .chat
        .as_deref()
        .and_then(|f| app.chat_by_file(f))
    {
        app.run_state_mut(worker_key).waiting_response = true;
    }

    app.delete_session(lead.session_idx);

    assert!(
        !app.conv.worker_owners.contains_key(&lead_acp),
        "lead ownership lease should be dropped"
    );
    assert!(
        !records_dir.exists(),
        "persisted worker records should be removed on lead deletion"
    );
    assert_eq!(
        crate::delegation::read_status(&dir, "orphan")
            .unwrap()
            .state,
        TaskState::Cancelled,
        "running worker should be cancelled on lead deletion"
    );

    // Background worktree cleanup should complete cleanly and drop the orphaned entry without
    // recreating persisted worker records.
    wait_for(&mut app, |a| a.conv.delegations.is_empty());
    assert!(!wt.exists(), "worker worktree should be removed");
    assert!(
        !records_dir.exists(),
        "worker records should not be recreated after cleanup finishes"
    );
    assert!(
        app.conv.workspaces.iter().all(|w| w.root_path != wt_str),
        "worktree workspace should be removed"
    );

    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn worker_ending_without_answer_is_marked_failed() {
    let root = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-empty-worker", "d");
    let (mut app, lead, dir) = test_lead(&root);
    let parent = app.acp_session_key(lead);

    // Create a worker chat whose turn ended with only a failed tool call and no Answer text.
    let mut session = OxiApp::blank_session("Read-only probe");
    session
        .messages
        .push(crate::model::ChatMessage::user("inspect", &[]));
    let mut reply = crate::model::ChatMessage::streaming_assistant(None);
    reply.blocks.push(AssistantBlock::Tool {
        tool_call_id: "t1".into(),
        name: "bash".into(),
        args_summary: Some("{\"CommandLine\":\"rg foo\"}".into()),
        output: String::new(),
        diff: None,
        is_error: Some(true),
        full_output_path: None,
        output_truncated: false,
        metadata: Some(Box::new(crate::model::ToolMetadata {
            title: "bash".into(),
            kind: "execute".into(),
            name: Some("bash".into()),
            locations: Vec::new(),
            status: crate::model::ToolStatus::Failed,
        })),
    });
    reply.finish_streaming();
    session.messages.push(reply);
    session.session_file = Some("worker-empty.jsonl".into());
    app.conv.workspaces[lead.workspace_idx]
        .sessions
        .push(session);

    let mut task = DelegatedTask {
        dir: dir.clone(),
        parent,
        status: Status {
            task: "wempty".into(),
            state: TaskState::Running,
            provider: "antigravityacp".into(),
            model: "gemini-4-neon".into(),
            title: "Read-only probe".into(),
            chat: Some("worker-empty.jsonl".into()),
            worktree: None,
            result: None,
            error: None,
            worker: Some(WorkerInfo {
                batch: "b1".into(),
                access: Access::ReadOnly,
                root: root.to_string_lossy().into_owned(),
                cwd: root.to_string_lossy().into_owned(),
                ..Default::default()
            }),
        },
        prompt: String::new(),
        plan_mode: true,
        prep_rx: None,
        ended_at: None,
        delivered: false,
        discard_pending: false,
        cleanup: None,
        checkout_lease: None,
        parent_deleted: false,
    };

    app.check_delegated_chat(&mut task);
    assert_eq!(task.status.state, TaskState::Failed);
    assert!(
        task.status
            .error
            .as_deref()
            .is_some_and(|e| e.contains("tool call failed")),
        "{:?}",
        task.status.error
    );
    assert!(task.status.result.is_none());

    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn dismiss_is_offered_only_when_it_acts() {
    let task = |state: TaskState, delivered: bool, cwd: &str, released: bool| DelegatedTask {
        dir: PathBuf::from("/tmp/oxi-dismiss-lead"),
        parent: "mem:0:0".into(),
        status: Status {
            task: "wdismiss".into(),
            state,
            provider: "openai".into(),
            model: String::new(),
            title: "t".into(),
            chat: Some("w.jsonl".into()),
            worktree: None,
            result: None,
            error: None,
            worker: Some(WorkerInfo {
                batch: "b".into(),
                access: Access::Edit,
                root: "/repo".into(),
                cwd: cwd.into(),
                released,
                ..Default::default()
            }),
        },
        prompt: String::new(),
        plan_mode: false,
        prep_rx: None,
        ended_at: None,
        delivered,
        discard_pending: false,
        cleanup: None,
        checkout_lease: None,
        parent_deleted: false,
    };
    assert!(task(TaskState::Completed, true, "/repo", false).dismissable());
    // Still running, or its batch report not sent yet: Dismiss would do nothing.
    assert!(!task(TaskState::Running, true, "/repo", false).dismissable());
    assert!(!task(TaskState::Completed, false, "/repo", false).dismissable());
    // Unmerged work tree: Merge or Discard first.
    assert!(!task(TaskState::Completed, true, "/wt", false).dismissable());
    assert!(task(TaskState::Completed, true, "/wt", true).dismissable());
    let mut pending = task(TaskState::Cancelled, true, "/wt", false);
    pending.discard_pending = true;
    assert!(!pending.dismissable());
}
