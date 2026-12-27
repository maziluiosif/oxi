//! Settings → Storage: what oxi keeps on disk, what can go, and settings backup.
//!
//! Sizes are measured on a background thread (adapter installs hold tens of thousands of
//! files). Clean-up only removes what nothing refers to any more: an evidence capture or an
//! agent image stays while any saved chat still links to it, and an agent adapter stays while a
//! chat launched it in the last 30 days.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use eframe::egui::{self, RichText, Ui};

use crate::theme::*;
use crate::ui::chrome::{setting_item, setting_row, settings_section, settings_section_title};

use super::super::OxiApp;
use super::super::layout::persist;
use super::super::state::SettingsTab;

/// Files younger than this are never cleaned: a running agent may be writing them right now.
const KEEP_RECENT: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Item {
    Chats,
    Adapters,
    LocalModels,
    VoiceModels,
    Evidence,
    Images,
    WorkTrees,
    WorkspaceState,
    Logs,
    Cache,
}

#[derive(Clone, Debug)]
struct Row {
    item: Item,
    bytes: u64,
    /// What "Clean up" on this row would free.
    reclaimable: u64,
    detail: String,
}

#[derive(Clone, Debug, Default)]
struct Scan {
    rows: Vec<Row>,
    /// Free space on the disk holding oxi's data, where the OS tells us.
    free: Option<u64>,
}

#[derive(Default)]
struct StorageState {
    scan: Option<Scan>,
    running: bool,
    /// Result of the last clean-up, shown under the list.
    note: Option<String>,
}

type Shared = Arc<Mutex<StorageState>>;

/// The roots of the workspaces in oxi: their unsaved buffers are kept when the workspace state
/// is cleared.
type Roots = Arc<Vec<PathBuf>>;

fn shared(ctx: &egui::Context) -> Shared {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Shared>(egui::Id::new("settings_storage"))
            .clone()
    })
}

/// Measure in the background; `clean` first removes what that row offers to free.
fn start(ctx: &egui::Context, state: &Shared, clean: Option<Item>, roots: Roots) {
    {
        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
        if s.running {
            return;
        }
        s.running = true;
        if clean.is_some() {
            s.note = None;
        }
    }
    let state = Arc::clone(state);
    let ctx = ctx.clone();
    let _ = std::thread::Builder::new()
        .name("oxi-storage".into())
        .spawn(move || {
            let note = clean.map(|item| {
                let freed = clean_up(item, &roots);
                format!("Freed {}.", fmt_bytes(freed))
            });
            let result = scan(&roots);
            let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
            s.scan = Some(result);
            s.running = false;
            if note.is_some() {
                s.note = note;
            }
            ctx.request_repaint();
        });
}

fn evidence_dir() -> PathBuf {
    crate::app_dirs::data_dir().join("evidence")
}

fn images_dir() -> PathBuf {
    crate::app_dirs::data_dir().join("images")
}

fn log_files() -> Vec<PathBuf> {
    let config = crate::app_dirs::config_dir();
    let data = crate::app_dirs::data_dir();
    vec![
        crate::logging::log_path(),
        config.join("server.log"),
        data.join("server.log"),
        crate::local_models::runtime_log_path(),
    ]
}

/// File and folder names under `marker/` that saved chats mention, e.g. the `<conn>` of
/// `…/oxi/evidence/<conn>/t1/before.png` or the `<hash>.png` of `…/oxi/images/<hash>.png`.
/// JSON-escaped Windows separators (`\\`) count as separators too.
fn referenced_names(marker: &str) -> HashSet<String> {
    let mut names = HashSet::new();
    let mut stack = vec![crate::session_store::sessions_root()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(&path) {
                collect_refs(&text, marker, &mut names);
            }
        }
    }
    // Drafts can hold an agent image a user is about to send back.
    if let Ok(text) = std::fs::read_to_string(crate::app_dirs::data_dir().join("drafts.json")) {
        collect_refs(&text, marker, &mut names);
    }
    names
}

fn collect_refs(text: &str, marker: &str, out: &mut HashSet<String>) {
    for (at, _) in text.match_indices(marker) {
        let rest = &text[at + marker.len()..];
        let after_sep = rest.trim_start_matches(['/', '\\']);
        if after_sep.len() == rest.len() {
            continue;
        }
        let name: String = after_sep
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
            .collect();
        if !name.is_empty() {
            out.insert(name);
        }
    }
}

fn older_than_recent(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age >= KEEP_RECENT)
}

/// Entries of `dir` no saved chat refers to and old enough to be idle: (path, bytes).
fn unreferenced(dir: &Path, marker: &str) -> Vec<(PathBuf, u64)> {
    let entries: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    if entries.is_empty() {
        return Vec::new();
    }
    let used = referenced_names(marker);
    let own_pid = format!("-{:x}", std::process::id());
    entries
        .into_iter()
        .filter(|path| {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            !used.contains(&name) && !name.ends_with(&own_pid) && older_than_recent(path)
        })
        .map(|path| {
            let bytes = crate::fsutil::dir_size(&path);
            (path, bytes)
        })
        .collect()
}

fn remove(path: &Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path).is_ok(),
        Ok(_) => std::fs::remove_file(path).is_ok(),
        Err(_) => false,
    }
}

/// What clearing the workspace state deletes, with the size of each: see
/// [`persist::clearable_workspace_state`].
fn clearable_workspace_state(roots: &[PathBuf]) -> Vec<(PathBuf, u64)> {
    persist::clearable_workspace_state(&crate::app_dirs::data_dir(), roots)
        .into_iter()
        .map(|path| {
            let bytes = crate::fsutil::dir_size(&path);
            (path, bytes)
        })
        .collect()
}

/// Free what `item`'s row offers. Returns the bytes freed.
fn clean_up(item: Item, roots: &[PathBuf]) -> u64 {
    match item {
        Item::WorkspaceState => remove_all(clearable_workspace_state(roots)),
        Item::Adapters => crate::agent::acp::remove_dormant_adapters(),
        Item::Evidence => remove_all(unreferenced(&evidence_dir(), "evidence")),
        Item::Images => remove_all(unreferenced(&images_dir(), "images")),
        Item::Logs => {
            let mut freed = 0;
            for path in log_files() {
                let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                // Truncate in place: the logger keeps the file open for appending.
                if size > 0
                    && std::fs::OpenOptions::new()
                        .write(true)
                        .truncate(true)
                        .open(&path)
                        .is_ok()
                {
                    freed += size;
                }
            }
            freed
        }
        Item::Cache => {
            crate::delegation::prune_stale();
            let cache = crate::app_dirs::cache_dir();
            let freed = crate::fsutil::dir_size(&cache);
            if std::fs::remove_dir_all(&cache).is_ok() {
                freed
            } else {
                0
            }
        }
        Item::Chats | Item::LocalModels | Item::VoiceModels | Item::WorkTrees => 0,
    }
}

fn remove_all(entries: Vec<(PathBuf, u64)>) -> u64 {
    entries
        .into_iter()
        .filter(|(path, _)| remove(path))
        .map(|(_, bytes)| bytes)
        .sum()
}

fn adapter_name(package: &str) -> &str {
    match package {
        "@agentclientprotocol/claude-agent-acp" => "Claude Code ACP adapter",
        "@agentclientprotocol/codex-acp" => "Codex ACP adapter",
        "@brokkai/muse-acp" => "Muse Code adapter",
        "@github/copilot" => "GitHub Copilot",
        "opencode-ai" => "OpenCode",
        other => other,
    }
}

fn scan(roots: &[PathBuf]) -> Scan {
    let data = crate::app_dirs::data_dir();
    let mut rows = Vec::new();

    let sessions = crate::session_store::sessions_root();
    let projects = std::fs::read_dir(&sessions)
        .map(|d| d.flatten().filter(|e| e.path().is_dir()).count())
        .unwrap_or(0);
    rows.push(Row {
        item: Item::Chats,
        bytes: crate::fsutil::dir_size(&sessions),
        reclaimable: 0,
        detail: format!(
            "Saved chats of {projects} project{}. Delete chats from the sidebar.",
            if projects == 1 { "" } else { "s" }
        ),
    });

    let adapters = crate::agent::acp::adapter_usage();
    let dormant: Vec<&crate::agent::acp::AdapterUsage> =
        adapters.iter().filter(|a| a.dormant).collect();
    rows.push(Row {
        item: Item::Adapters,
        bytes: adapters.iter().map(|a| a.bytes).sum(),
        reclaimable: dormant.iter().map(|a| a.bytes).sum(),
        detail: if dormant.is_empty() {
            "npm installs of the agents that connect over ACP. All in use.".to_string()
        } else {
            format!(
                "Not used in 30 days: {}. A chat that needs one installs it again.",
                dormant
                    .iter()
                    .map(|a| format!("{} ({})", adapter_name(a.package), fmt_bytes(a.bytes)))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        },
    });

    rows.push(Row {
        item: Item::LocalModels,
        bytes: crate::fsutil::dir_size(&crate::local_models::data_dir()),
        reclaimable: 0,
        detail: "Downloaded GGUF models and llama-server. Remove models in Providers → Local HF."
            .to_string(),
    });
    rows.push(Row {
        item: Item::VoiceModels,
        bytes: crate::fsutil::dir_size(&data.join("models")),
        reclaimable: 0,
        detail: "Whisper models for dictation. Remove them in Voice.".to_string(),
    });

    let evidence_total = crate::fsutil::dir_size(&evidence_dir());
    let evidence_free: u64 = unreferenced(&evidence_dir(), "evidence")
        .iter()
        .map(|(_, b)| b)
        .sum();
    rows.push(Row {
        item: Item::Evidence,
        bytes: evidence_total,
        reclaimable: evidence_free,
        detail: "Before/after captures of Evidence mode. Captures a saved chat still shows stay."
            .to_string(),
    });

    let images_total = crate::fsutil::dir_size(&images_dir());
    let images_free: u64 = unreferenced(&images_dir(), "images")
        .iter()
        .map(|(_, b)| b)
        .sum();
    rows.push(Row {
        item: Item::Images,
        bytes: images_total,
        reclaimable: images_free,
        detail: "Images agents showed in chats. Images a saved chat still shows stay.".to_string(),
    });

    rows.push(Row {
        item: Item::WorkTrees,
        bytes: crate::fsutil::dir_size(&data.join("worktrees"))
            + crate::fsutil::dir_size(&data.join("worker-records")),
        reclaimable: 0,
        detail: "Git work trees of worktree chats and Orchestrator workers. Remove them from \
                 the sidebar."
            .to_string(),
    });

    rows.push(Row {
        item: Item::WorkspaceState,
        bytes: crate::fsutil::dir_size(&persist::workspace_state_root(&data)),
        reclaimable: clearable_workspace_state(roots)
            .iter()
            .map(|(_, b)| b)
            .sum(),
        detail: "Terminal scrollback and unsaved buffers that tabs bring back after a restart. \
                 Clearing keeps the unsaved buffers of the projects and work trees in the sidebar."
            .to_string(),
    });

    let logs: u64 = log_files()
        .iter()
        .filter_map(|p| std::fs::metadata(p).ok())
        .map(|m| m.len())
        .sum();
    rows.push(Row {
        item: Item::Logs,
        bytes: logs,
        reclaimable: logs,
        detail: "oxi.log and the server and llama-server logs. The crash log is kept.".to_string(),
    });

    let cache = crate::fsutil::dir_size(&crate::app_dirs::cache_dir())
        + crate::fsutil::dir_size(&data.join("delegation"));
    rows.push(Row {
        item: Item::Cache,
        bytes: cache,
        reclaimable: crate::fsutil::dir_size(&crate::app_dirs::cache_dir()),
        detail: "Browser profiles for captures and finished delegation mailboxes.".to_string(),
    });

    Scan {
        rows,
        free: free_space(&data),
    }
}

#[cfg(unix)]
fn free_space(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let mut probe = path.to_path_buf();
    while !probe.exists() {
        probe = probe.parent()?.to_path_buf();
    }
    let c_path = std::ffi::CString::new(probe.as_os_str().as_bytes()).ok()?;
    // SAFETY: `c_path` is a valid NUL-terminated string and `stat` is a plain out-parameter.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    #[allow(clippy::unnecessary_cast)]
    Some(stat.f_bavail as u64 * stat.f_frsize as u64)
}

#[cfg(not(unix))]
fn free_space(_path: &Path) -> Option<u64> {
    None
}

fn item_label(item: Item) -> &'static str {
    match item {
        Item::Chats => "Chats",
        Item::Adapters => "Agent adapters",
        Item::LocalModels => "Local models",
        Item::VoiceModels => "Voice models",
        Item::Evidence => "Evidence captures",
        Item::Images => "Agent images",
        Item::WorkTrees => "Work trees",
        Item::WorkspaceState => "Workspace state",
        Item::Logs => "Logs",
        Item::Cache => "Cache",
    }
}

impl OxiApp {
    /// Settings → Storage, e.g. from the "Disk full" banner.
    pub(crate) fn open_storage_settings(&mut self) {
        self.open_settings_page();
        self.conv.settings_page.tab = SettingsTab::Storage;
    }

    pub(super) fn render_settings_storage_panel(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let state = shared(&ctx);
        let roots: Roots = Arc::new(
            self.conv
                .workspaces
                .iter()
                .map(|w| PathBuf::from(&w.root_path))
                .collect(),
        );
        let (scan, running, note) = {
            let s = state.lock().unwrap_or_else(|e| e.into_inner());
            (s.scan.clone(), s.running, s.note.clone())
        };
        if scan.is_none() && !running {
            start(&ctx, &state, None, Arc::clone(&roots));
        }

        let summary = match &scan {
            Some(scan) => {
                let total: u64 = scan.rows.iter().map(|r| r.bytes).sum();
                match scan.free {
                    Some(free) => format!(
                        "oxi uses {} \u{00b7} {} free on this disk",
                        fmt_bytes(total),
                        fmt_bytes(free)
                    ),
                    None => format!("oxi uses {}", fmt_bytes(total)),
                }
            }
            None => "Measuring\u{2026}".to_string(),
        };
        settings_section_title(ui, "Storage", Some(&summary));

        let mut clean = None;
        let mut goto = None;
        settings_section(
            ui,
            "Disk usage",
            Some("Clean-up only removes files no saved chat or running agent needs."),
            |ui| {
                let Some(scan) = &scan else {
                    setting_row(ui, "Measuring\u{2026}", None, |ui| {
                        crate::theme::spinner(ui, 12.0, c_text_muted());
                    });
                    return;
                };
                for row in &scan.rows {
                    let label = format!(
                        "{}  \u{00b7}  {}",
                        item_label(row.item),
                        fmt_bytes(row.bytes)
                    );
                    setting_row(ui, &label, Some(&row.detail), |ui| {
                        if row.reclaimable > 0 {
                            let text = match row.item {
                                Item::Logs => format!("Clear ({})", fmt_bytes(row.reclaimable)),
                                Item::Cache | Item::WorkspaceState => {
                                    format!("Clear ({})", fmt_bytes(row.reclaimable))
                                }
                                _ => format!("Remove unused ({})", fmt_bytes(row.reclaimable)),
                            };
                            if ui
                                .add_enabled(
                                    !running,
                                    crate::ui::chrome::ghost_button_widget(&text, false),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                clean = Some(row.item);
                            }
                        }
                        let link = match row.item {
                            Item::LocalModels => Some(("Manage", SettingsTab::Providers)),
                            Item::VoiceModels => Some(("Manage", SettingsTab::Voice)),
                            _ => None,
                        };
                        if let Some((text, tab)) = link
                            && row.bytes > 0
                            && crate::ui::chrome::ghost_button(ui, text, false).clicked()
                        {
                            goto = Some((row.item, tab));
                        }
                        if row.item == Item::Chats
                            && crate::ui::chrome::ghost_button(ui, "Open folder", false).clicked()
                        {
                            crate::os_open::open_path(&crate::session_store::sessions_root());
                        }
                    });
                }
                setting_item(ui, |ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                !running,
                                crate::ui::chrome::ghost_button_widget("Measure again", false),
                            )
                            .clicked()
                        {
                            start(&ctx, &state, None, Arc::clone(&roots));
                        }
                        if running {
                            crate::theme::spinner(ui, 12.0, c_text_muted());
                        }
                        if let Some(note) = &note {
                            ui.label(RichText::new(note).size(FS_SMALL).color(c_text_muted()));
                        }
                    });
                });
            },
        );
        if let Some(item) = clean {
            start(&ctx, &state, Some(item), roots);
        }
        if let Some((item, tab)) = goto {
            if tab.is_server_tab()
                && !matches!(
                    self.conv.settings_page.scope,
                    super::super::servers::SettingsScope::Server(
                        super::super::servers::ServerScope::Local
                    )
                )
                && self.conv.servers.has_remote()
            {
                self.switch_settings_scope(super::super::servers::SettingsScope::Server(
                    super::super::servers::ServerScope::Local,
                ));
            }
            self.conv.settings_page.tab = tab;
            if item == Item::LocalModels {
                self.conv.settings_page.provider_tab = crate::settings::LlmProviderKind::LocalHf;
                self.conv.settings_page.provider_detail_open = true;
            }
        }

        settings_section(
            ui,
            "Settings backup",
            Some(
                "Move your setup to another computer. API keys, sign-ins and tokens stay in this \
                 computer's keychain and are not in the file.",
            ),
            |ui| {
                setting_row(
                    ui,
                    "Export settings",
                    Some("Save every setting except secrets to a JSON file."),
                    |ui| {
                        if crate::ui::chrome::ghost_button(ui, "Export\u{2026}", false).clicked() {
                            self.export_settings();
                        }
                    },
                );
                setting_row(
                    ui,
                    "Import settings",
                    Some(
                        "Load an exported file and save automatically. This computer's API keys \
                         and sign-ins are kept.",
                    ),
                    |ui| {
                        if crate::ui::chrome::ghost_button(ui, "Import\u{2026}", false).clicked() {
                            self.import_settings();
                        }
                    },
                );
            },
        );
    }

    fn export_settings(&mut self) {
        let json = match self.conv.settings.to_json_string() {
            Ok(json) => json,
            Err(e) => {
                self.conv.settings_page.save_error = Some(format!("Export failed: {e}"));
                return;
            }
        };
        let Some(path) = rfd::FileDialog::new()
            .set_file_name("oxi-settings.json")
            .add_filter("JSON", &["json"])
            .save_file()
        else {
            return;
        };
        match crate::fsutil::write_atomic_private(&path, json.as_bytes()) {
            Ok(()) => crate::ui::chrome::show_toast(&self.conv.git_ctx, "Settings exported"),
            Err(e) => self.conv.settings_page.save_error = Some(format!("Export failed: {e}")),
        }
    }

    fn import_settings(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("JSON", &["json"])
            .pick_file()
        else {
            return;
        };
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) => {
                self.conv.settings_page.save_error = Some(format!("Import failed: {e}"));
                return;
            }
        };
        match crate::settings::AppSettings::imported_from(&bytes, &self.conv.settings) {
            Ok(imported) => {
                self.conv.settings = imported;
                crate::ui::chrome::show_toast(&self.conv.git_ctx, "Settings imported");
            }
            Err(e) => self.conv.settings_page.save_error = Some(format!("Import failed: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::collect_refs;
    use std::collections::HashSet;

    #[test]
    fn finds_names_after_the_marker_with_either_separator() {
        let mut out = HashSet::new();
        collect_refs(
            r#"{"path":"/Users/a/Library/Application Support/oxi/evidence/18eac5-14c5f/t1/b.png"}
               {"path":"C:\\Users\\a\\AppData\\Roaming\\oxi\\evidence\\19ff-a0\\t2\\x.png"}
               Evidence mode is on"#,
            "evidence",
            &mut out,
        );
        assert!(out.contains("18eac5-14c5f"));
        assert!(out.contains("19ff-a0"));
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn image_names_keep_their_extension() {
        let mut out = HashSet::new();
        collect_refs("![](</x/oxi/images/0123abcd.png>)", "images", &mut out);
        assert!(out.contains("0123abcd.png"));
    }
}
