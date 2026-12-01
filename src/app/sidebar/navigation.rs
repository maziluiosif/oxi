//! Daily chat visibility, history filters and asynchronous checkout labels.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use super::*;

type Branches = HashMap<String, Option<String>>;

#[derive(Default)]
pub(crate) struct BranchCache {
    pub values: Branches,
    rx: Option<Receiver<Branches>>,
    watched_paths: Vec<String>,
    /// Incremented whenever the background watcher detects a `.git` change so the active
    /// workspace's git status can refresh immediately without a timer.
    pub change_epoch: u64,
    watcher: Option<BranchWatcher>,
}

/// Keeps the background `.git` watcher alive until the workspace list changes or the app exits.
struct BranchWatcher {
    #[cfg(any(
        target_os = "macos",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly"
    ))]
    wake_write_fd: std::os::fd::RawFd,
}

#[cfg(any(
    target_os = "macos",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "dragonfly"
))]
impl Drop for BranchWatcher {
    fn drop(&mut self) {
        // Closing/writing the wake pipe wakes `kevent` immediately so the watcher thread exits.
        unsafe {
            let byte = 1u8;
            let _ = libc::write(self.wake_write_fd, (&raw const byte).cast(), 1);
            libc::close(self.wake_write_fd);
        }
    }
}

/// Resolve the `.git` directory for `root` (supporting linked worktrees whose `.git` is a
/// `gitdir: ...` file) without opening libgit2 unless `root` is nested inside a repo.
fn resolve_git_dir(root: &Path) -> Option<PathBuf> {
    let dot_git = root.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    if dot_git.is_file()
        && let Ok(text) = std::fs::read_to_string(&dot_git)
        && let Some(rest) = text
            .lines()
            .next()
            .and_then(|line| line.trim().strip_prefix("gitdir:"))
    {
        let target = PathBuf::from(rest.trim());
        let resolved = if target.is_absolute() {
            target
        } else {
            root.join(target)
        };
        if resolved.is_dir() {
            return Some(resolved);
        }
    }
    git2::Repository::discover(root)
        .ok()
        .map(|repo| repo.path().to_path_buf())
}

/// Fast branch/HEAD read from `<git_dir>/HEAD` (~25 bytes), avoiding a full `git2::Repository`
/// open on every refresh.
fn read_head_branch(git_dir: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("ref:") {
        let reference = rest.trim();
        let name = reference
            .strip_prefix("refs/heads/")
            .or_else(|| reference.strip_prefix("refs/tags/"))
            .unwrap_or(reference);
        return (!name.is_empty()).then(|| name.to_owned());
    }
    if trimmed.len() >= 8 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(format!("detached · {}", &trimmed[..8]));
    }
    None
}

fn read_workspace_branches(paths: &[(String, Option<PathBuf>)]) -> Branches {
    paths
        .iter()
        .map(|(root, git_dir)| {
            let branch = git_dir.as_deref().and_then(read_head_branch);
            (root.clone(), branch)
        })
        .collect()
}

#[cfg(any(
    target_os = "macos",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "dragonfly"
))]
fn spawn_branch_watcher(
    paths: Vec<String>,
    ctx: egui::Context,
) -> (Receiver<Branches>, Option<BranchWatcher>) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let (tx, rx) = mpsc::channel();
    let mut pipe_fds = [-1i32; 2];
    if unsafe { libc::pipe(pipe_fds.as_mut_ptr()) } != 0 {
        std::thread::spawn(move || {
            let resolved: Vec<_> = paths
                .into_iter()
                .map(|p| {
                    let gd = resolve_git_dir(Path::new(&p));
                    (p, gd)
                })
                .collect();
            let _ = tx.send(read_workspace_branches(&resolved));
            ctx.request_repaint();
        });
        return (rx, None);
    }
    let wake_read_fd = pipe_fds[0];
    let wake_write_fd = pipe_fds[1];

    let _ = std::thread::Builder::new()
        .name("oxi-git-head-watch".into())
        .spawn(move || {
            let resolved: Vec<(String, Option<PathBuf>)> = paths
                .into_iter()
                .map(|p| {
                    let gd = resolve_git_dir(Path::new(&p));
                    (p, gd)
                })
                .collect();
            let mut last = read_workspace_branches(&resolved);
            if tx.send(last.clone()).is_err() {
                unsafe { libc::close(wake_read_fd) };
                return;
            }
            ctx.request_repaint();

            let kq = unsafe { libc::kqueue() };
            if kq < 0 {
                unsafe { libc::close(wake_read_fd) };
                return;
            }

            let mut dir_fds = Vec::new();
            let mut changes = Vec::with_capacity(resolved.len() + 1);
            changes.push(libc::kevent {
                ident: wake_read_fd as usize,
                filter: libc::EVFILT_READ,
                flags: libc::EV_ADD | libc::EV_CLEAR,
                fflags: 0,
                data: 0,
                udata: std::ptr::null_mut(),
            });
            for (_, git_dir) in &resolved {
                let Some(dir) = git_dir else { continue };
                let Ok(cpath) = CString::new(dir.as_os_str().as_bytes()) else {
                    continue;
                };
                let fd = unsafe { libc::open(cpath.as_ptr(), libc::O_EVTONLY) };
                if fd >= 0 {
                    dir_fds.push(fd);
                    changes.push(libc::kevent {
                        ident: fd as usize,
                        filter: libc::EVFILT_VNODE,
                        flags: libc::EV_ADD | libc::EV_CLEAR,
                        fflags: libc::NOTE_WRITE | libc::NOTE_RENAME | libc::NOTE_DELETE,
                        data: 0,
                        udata: std::ptr::null_mut(),
                    });
                }
            }

            let mut events = [unsafe { std::mem::zeroed::<libc::kevent>() }; 16];
            // Register once.
            let _ = unsafe {
                libc::kevent(
                    kq,
                    changes.as_ptr(),
                    changes.len() as i32,
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null(),
                )
            };

            loop {
                let n = unsafe {
                    libc::kevent(
                        kq,
                        std::ptr::null(),
                        0,
                        events.as_mut_ptr(),
                        events.len() as i32,
                        std::ptr::null(),
                    )
                };
                if n < 0 {
                    let err = std::io::Error::last_os_error();
                    if err.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    break;
                }
                let mut stop = false;
                for ev in &events[..n as usize] {
                    if ev.ident == wake_read_fd as usize {
                        stop = true;
                        break;
                    }
                }
                if stop {
                    break;
                }
                // Brief coalesce: git writes HEAD.lock then renames it over HEAD.
                std::thread::sleep(Duration::from_millis(60));
                let next = read_workspace_branches(&resolved);
                if next != last {
                    last = next.clone();
                    if tx.send(next).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            }

            for fd in dir_fds {
                unsafe { libc::close(fd) };
            }
            unsafe {
                libc::close(kq);
                libc::close(wake_read_fd);
            }
        });

    (rx, Some(BranchWatcher { wake_write_fd }))
}

#[cfg(not(any(
    target_os = "macos",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "dragonfly"
)))]
fn spawn_branch_watcher(
    paths: Vec<String>,
    ctx: egui::Context,
) -> (Receiver<Branches>, Option<BranchWatcher>) {
    let (tx, rx) = mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("oxi-git-head-read".into())
        .spawn(move || {
            let resolved: Vec<_> = paths
                .into_iter()
                .map(|p| {
                    let gd = resolve_git_dir(Path::new(&p));
                    (p, gd)
                })
                .collect();
            let _ = tx.send(read_workspace_branches(&resolved));
            ctx.request_repaint();
        });
    (rx, Some(BranchWatcher {}))
}

impl OxiApp {
    pub(super) fn poll_sidebar_branches(&mut self, ctx: &egui::Context) {
        let cache = &mut self.conv.sidebar.branches;
        if let Some(rx) = &cache.rx {
            let mut disconnected = false;
            loop {
                match rx.try_recv() {
                    Ok(values) => {
                        if values != cache.values {
                            cache.values = values;
                            cache.change_epoch = cache.change_epoch.wrapping_add(1);
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
            if disconnected {
                cache.rx = None;
            }
        }
        let paths: Vec<_> = self
            .conv
            .workspaces
            .iter()
            .enumerate()
            .filter(|(wi, _)| !self.is_remote_workspace(*wi))
            .map(|(_, ws)| ws.root_path.clone())
            .collect();
        let focus_regained = ctx.input(|i| {
            i.events
                .iter()
                .any(|e| matches!(e, egui::Event::WindowFocused(true)))
        });
        let paths_changed = self.conv.sidebar.branches.watched_paths != paths;
        let needs_restart = paths_changed
            || self.conv.sidebar.branches.watcher.is_none()
            || (cfg!(not(any(
                target_os = "macos",
                target_os = "freebsd",
                target_os = "netbsd",
                target_os = "openbsd",
                target_os = "dragonfly"
            ))) && focus_regained);
        if !needs_restart {
            return;
        }
        let cache = &mut self.conv.sidebar.branches;
        // Drop the previous watcher first so its thread exits cleanly.
        cache.watcher = None;
        cache.watched_paths = paths.clone();
        let (rx, watcher) = spawn_branch_watcher(paths, ctx.clone());
        cache.rx = Some(rx);
        cache.watcher = watcher;
    }

    pub(super) fn sidebar_branch_label(&self, wi: usize) -> String {
        self.conv
            .sidebar
            .branches
            .values
            .get(&self.conv.workspaces[wi].root_path)
            .and_then(|branch| branch.clone())
            .or_else(|| {
                self.conv.workspaces[wi]
                    .worktree
                    .as_ref()
                    .map(|info| info.branch.clone())
            })
            .or_else(|| {
                self.conv.workspaces.iter().find_map(|ws| {
                    ws.worktree
                        .as_ref()
                        .filter(|info| {
                            std::path::Path::new(&self.conv.workspaces[wi].root_path)
                                .starts_with(&info.main_root)
                        })
                        .map(|info| info.main_branch.clone())
                })
            })
            .unwrap_or_else(|| "Checkout".into())
    }

    pub(super) fn sidebar_session_needs_visibility(
        &self,
        wi: usize,
        si: usize,
        ctx: &egui::Context,
    ) -> bool {
        let key = self.session_key(wi, si);
        key == self.active_session_key()
            || self.split_partner_peek() == Some(key)
            || self.conv.sidebar.renaming_session == Some((wi, si))
            || self.session_row_is_running(wi, si)
            || self.run_state(key).is_some_and(|run| {
                run.completion_unseen
                    || (run.pending_approval.is_some()
                        && (key != self.active_session_key() || !self.active_chat_is_visible(ctx)))
            })
    }

    /// Rows a folded list still draws: the chat open in the main view or beside it, and one
    /// being renamed. Running and waiting chats of a folded list move to the sidebar's
    /// "Needs you" and "Running" sections instead (see `sidebar_offscreen_activity`).
    pub(super) fn sidebar_session_kept_when_folded(&self, wi: usize, si: usize) -> bool {
        let key = self.session_key(wi, si);
        key == self.active_session_key()
            || self.split_partner_peek() == Some(key)
            || self.conv.sidebar.renaming_session == Some((wi, si))
    }

    pub(super) fn sidebar_workspace_has_kept_chats(&self, wi: usize) -> bool {
        (0..self.conv.workspaces[wi].sessions.len())
            .any(|si| self.sidebar_session_kept_when_folded(wi, si))
    }

    /// Whether workspace `wi`'s chat list is unfolded in the sidebar: neither its project nor
    /// its own row (a work tree, or the main checkout beside work trees) is folded. Search and
    /// History unfold everything, but this answers for the daily list.
    pub(super) fn sidebar_chats_expanded(&self, wi: usize, parents: &[Option<usize>]) -> bool {
        let workspaces = &self.conv.workspaces;
        match parents.get(wi).copied().flatten() {
            Some(parent) => !workspaces[parent].sidebar_folded && !workspaces[wi].sidebar_folded,
            None => {
                let has_worktrees = parents.contains(&Some(wi));
                !workspaces[wi].sidebar_folded
                    && !(has_worktrees
                        && workspaces[wi]
                            .folded_groups
                            .iter()
                            .any(|key| key == "checkout"))
            }
        }
    }

    pub(super) fn sidebar_workspace_has_recent_chats(
        &self,
        wi: usize,
        ctx: &egui::Context,
    ) -> bool {
        sidebar_session_order(&self.conv.workspaces[wi])
            .iter()
            .any(|&(si, group)| {
                !self.sidebar_hides_placeholder(wi, si)
                    && (matches!(group, SidebarGroup::Pinned | SidebarGroup::Today)
                        || self.sidebar_session_needs_visibility(wi, si, ctx))
            })
            || wi == self.conv.active_workspace
    }

    pub(super) fn sidebar_session_in_history_period(&self, wi: usize, si: usize) -> bool {
        let day =
            chrono::DateTime::<chrono::Local>::from(self.conv.workspaces[wi].sessions[si].modified)
                .date_naive();
        self.conv
            .sidebar
            .history_days
            .is_none_or(|days| (chrono::Local::now().date_naive() - day).num_days() < days)
    }

    pub(super) fn render_sidebar_history_filters(&mut self, ui: &mut Ui) {
        ui.label(strong_rich("History", FS_SMALL, c_text_strong()));
        ui.add_space(4.0);
        let projects: Vec<_> = self
            .sidebar_order()
            .into_iter()
            .filter(|(_, parent)| parent.is_none())
            .map(|(wi, _)| self.conv.workspaces[wi].root_path.clone())
            .collect();
        let selected = self
            .conv
            .sidebar
            .history_project
            .as_deref()
            .map(workspace_sidebar_label)
            .unwrap_or_else(|| "All projects".into());
        let menu_w = ui.available_width().max(80.0);
        let picked = crate::ui::select_menu::SelectMenu::new("sidebar_history_project", &selected)
            .framed(menu_w)
            .show(ui, || {
                let mut opts = Vec::with_capacity(projects.len() + 1);
                opts.push(crate::ui::select_menu::SelectOption::new(
                    "All projects",
                    self.conv.sidebar.history_project.is_none(),
                ));
                for root in &projects {
                    let is_sel =
                        self.conv.sidebar.history_project.as_deref() == Some(root.as_str());
                    opts.push(crate::ui::select_menu::SelectOption::new(
                        workspace_sidebar_label(root),
                        is_sel,
                    ));
                }
                opts
            });
        if let Some(idx) = picked {
            self.conv.sidebar.history_project = if idx == 0 {
                None
            } else {
                projects.get(idx - 1).cloned()
            };
        }
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
            for (days, label) in [
                (None, "All"),
                (Some(1), "Today"),
                (Some(7), "7d"),
                (Some(30), "30d"),
            ] {
                let active = self.conv.sidebar.history_days == days;
                let (bg, border, fg) = if active {
                    (c_pill_selected_bg(), c_pill_selected_border(), c_accent())
                } else {
                    (c_bg_input(), c_border_subtle(), c_text_muted())
                };
                let btn = egui::Button::new(RichText::new(label).size(FS_TINY).color(fg))
                    .fill(bg)
                    .stroke(Stroke::new(1.0, border))
                    .corner_radius(CornerRadius::same(RADIUS_CHIP))
                    .min_size(egui::vec2(0.0, COMPACT_HEIGHT));
                if ui
                    .add(btn)
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    self.conv.sidebar.history_days = days;
                }
            }
        });
        ui.add_space(SPACE_SM);
    }
}
