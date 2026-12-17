//! Header (branch status, pull/push/fetch), tab strip, the "Changes" tab (commit
//! composer, staged/unstaged lists), and the full-area diff viewer.

use std::collections::BTreeMap;

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Layout, RichText, ScrollArea, Sense, Ui,
};

use crate::git::{GitEntry, GitOp};
use crate::theme::*;

use super::super::OxiApp;
use super::GitTab;
use super::refs::single_line_galley;

const CHANGE_INDENT: f32 = 12.0;
const MAX_CHANGE_INDENT: f32 = 60.0;

#[derive(Default)]
struct ChangeTree<'a> {
    dirs: Vec<ChangeDir<'a>>,
    files: Vec<&'a GitEntry>,
}

struct ChangeDir<'a> {
    label: String,
    path: String,
    tree: ChangeTree<'a>,
}

fn build_change_tree(entries: &[GitEntry]) -> ChangeTree<'_> {
    #[derive(Default)]
    struct Node<'a> {
        dirs: BTreeMap<&'a str, Node<'a>>,
        files: Vec<&'a GitEntry>,
    }

    fn compact<'a>(node: Node<'a>, prefix: &str) -> ChangeTree<'a> {
        let dirs = node
            .dirs
            .into_iter()
            .map(|(name, mut child)| {
                let mut label = name.to_owned();
                while child.files.is_empty() && child.dirs.len() == 1 {
                    let (name, grandchild) = child.dirs.pop_first().expect("single child");
                    label.push('/');
                    label.push_str(name);
                    child = grandchild;
                }
                let path = if prefix.is_empty() {
                    label.clone()
                } else {
                    format!("{prefix}/{label}")
                };
                let tree = compact(child, &path);
                ChangeDir { label, path, tree }
            })
            .collect();
        ChangeTree {
            dirs,
            files: node.files,
        }
    }

    let mut root = Node::default();
    for entry in entries {
        let mut node = &mut root;
        if let Some((directory, _)) = entry.path.rsplit_once('/') {
            for name in directory.split('/') {
                node = node.dirs.entry(name).or_default();
            }
        }
        node.files.push(entry);
    }
    compact(root, "")
}

impl OxiApp {
    pub(super) fn render_git_header(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.set_height(SIDEBAR_HEADER_H);
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(
                RichText::new(ICON_GIT)
                    .font(FontId::new(FS_SMALL, icon_font()))
                    .color(c_accent()),
            );
            ui.label(strong_rich("Source Control", FS_SMALL, c_text_strong()));
            if self.conv.git.busy {
                crate::theme::spinner(ui, 12.0, c_text_muted());
                let op = self
                    .conv
                    .git
                    .last_op
                    .clone()
                    .unwrap_or_else(|| "working".to_string());
                ui.label(RichText::new(op).size(FS_TINY).color(c_text_muted()))
                    .on_hover_text("Git operation in progress");
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // The top-right git panel toggle floats over this corner.
                ui.add_space(crate::ui::window_chrome::RIGHT_CONTROLS_W);
                let busy = self.conv.git.busy;
                let refresh = crate::ui::chrome::icon_button_plain_enabled(
                    ui,
                    ICON_REFRESH,
                    22.0,
                    false,
                    !busy,
                );
                if busy {
                    refresh.on_hover_text("Git operation in progress…");
                } else if refresh
                    .on_hover_text("Refresh: reread this repository")
                    .clicked()
                {
                    self.ensure_git_channels();
                    self.request(GitOp::Refresh);
                }
            });
        });

        // Compact branch + inline Pull/Push/Fetch row (reclaims vertical height for file list).
        if self.conv.git.repo {
            ui.add_space(3.0);
            let branch = self.conv.git.branch.clone();
            let (ahead, behind) = (self.conv.git.ahead, self.conv.git.behind);
            let busy = self.conv.git.busy;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                // Sync buttons laid out first from the right edge so long branch names truncate
                // cleanly without pushing sync controls off-panel.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    // Its own glyph: the header's Refresh only rereads the local repo, this
                    // one asks the remote, and two identical arrows read as the same button.
                    let fetch_resp = crate::ui::chrome::icon_button_plain_enabled(
                        ui,
                        ICON_CLOUD_DOWNLOAD,
                        20.0,
                        false,
                        !busy,
                    );
                    if busy {
                        fetch_resp.on_hover_text("Git operation in progress…");
                    } else if fetch_resp
                        .on_hover_text("Fetch: check the remote for new commits")
                        .clicked()
                    {
                        self.request(GitOp::Fetch);
                    }
                    let push_label = if ahead > 0 {
                        format!("{ahead}")
                    } else {
                        String::new()
                    };
                    let push_resp = crate::ui::chrome::mini_button_icon_enabled(
                        ui,
                        ICON_UPLOAD,
                        &push_label,
                        !busy,
                    )
                    .on_hover_text(if ahead > 0 {
                        format!(
                            "Push {ahead} commit{} to upstream",
                            if ahead == 1 { "" } else { "s" }
                        )
                    } else {
                        "Sync remote changes safely, then push".to_owned()
                    });
                    if push_resp.clicked() {
                        self.request(GitOp::Push);
                    }
                    let pull_label = if behind > 0 {
                        format!("{behind}")
                    } else {
                        String::new()
                    };
                    let pull_resp = crate::ui::chrome::mini_button_icon_enabled(
                        ui,
                        ICON_DOWNLOAD,
                        &pull_label,
                        !busy,
                    )
                    .on_hover_text(if behind > 0 {
                        format!(
                            "Pull {behind} commit{} from upstream",
                            if behind == 1 { "" } else { "s" }
                        )
                    } else {
                        "Fetch and integrate upstream changes".to_owned()
                    });
                    if pull_resp.clicked() {
                        self.request(GitOp::Pull);
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(ICON_BRANCH)
                                .font(FontId::new(FS_TINY, icon_font()))
                                .color(c_text_muted()),
                        );
                        ui.add(
                            egui::Label::new(
                                RichText::new(&branch)
                                    .size(FS_TINY)
                                    .color(c_text_muted())
                                    .monospace(),
                            )
                            .truncate(),
                        )
                        .on_hover_text(&branch);
                    });
                });
            });
        }
    }

    pub(super) fn render_git_tabs(&mut self, ui: &mut Ui) {
        // Counts only where they say something: pending changes and the compare commits.
        // The branch and history list lengths just crowd a narrow panel.
        let tabs = [
            (
                GitTab::Changes,
                "Changes",
                self.conv.git.staged.len() + self.conv.git.unstaged.len(),
            ),
            (GitTab::Branches, "Branches", 0),
            (GitTab::History, "History", 0),
            (
                GitTab::Compare,
                "Compare",
                self.conv
                    .git_ui
                    .compare
                    .data
                    .as_ref()
                    .map_or(0, |data| data.commits.len()),
            ),
        ];
        let strip: Vec<_> = tabs
            .iter()
            .map(|(tab, label, n)| (*label, *n, self.conv.git_ui.tab == *tab))
            .collect();
        if let Some(i) = crate::ui::chrome::underline_tabs(ui, &strip) {
            self.conv.git_ui.tab = tabs[i].0;
        }
    }

    pub(super) fn render_git_changes(&mut self, ui: &mut Ui) {
        // Commit composer
        let commit_hint = if cfg!(target_os = "macos") {
            "Commit message… (⌘Enter to commit)"
        } else {
            "Commit message… (Ctrl+Enter to commit)"
        };
        let commit_edit = crate::ui::chrome::settings_text_area(
            ui,
            &mut self.conv.git_ui.commit_message,
            commit_hint,
            3,
        );
        ui.add_space(4.0);

        let gen_active = self.commit_gen_active();
        let staged_empty = self.conv.git.staged.is_empty();
        let unstaged_empty = self.conv.git.unstaged.is_empty();
        let has_changes = !staged_empty || !unstaged_empty;
        let stage_all_on_commit = staged_empty && !unstaged_empty;
        let msg_empty = self.conv.git_ui.commit_message.trim().is_empty();
        let can_commit = has_changes && !msg_empty;
        let generate_and_commit_mode = has_changes && msg_empty;
        let cmd_enter = commit_edit.has_focus()
            && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter));
        let mut do_commit = cmd_enter && can_commit;
        let mut do_generate_and_commit = false;
        let key = self.active_session_key();
        let chat_busy = self.active_waiting_response()
            || self.compaction_active_for(key)
            || self.setup_holding_agent(key.workspace_idx).is_some();
        // The commit button spans the panel; the two helpers share the row under it, so the
        // buttons never wrap into a ragged second line at the panel's default width.
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
            let row_w = ui.available_width();
            let (commit_icon, commit_label, commit_enabled) = if generate_and_commit_mode {
                if gen_active && self.conv.git_ui.commit_after_gen {
                    ("", "Generating & committing…", false)
                } else {
                    (ICON_MAGIC, "Generate & commit", !gen_active)
                }
            } else if stage_all_on_commit {
                (ICON_CHECK, "Stage all & commit", can_commit)
            } else {
                (ICON_CHECK, "Commit", can_commit)
            };
            // `add_sized` lays the button out centered, so its label sits mid-button.
            let commit_resp = ui
                .add_enabled_ui(commit_enabled, |ui| {
                    ui.add_sized(
                        egui::vec2(row_w, CONTROL_HEIGHT),
                        crate::ui::chrome::primary_button_icon_widget(commit_icon, commit_label),
                    )
                })
                .inner
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(if generate_and_commit_mode {
                    if stage_all_on_commit {
                        "Stage all unstaged files, generate a commit message, and commit"
                    } else {
                        "Generate a commit message from the staged diff and commit"
                    }
                } else if stage_all_on_commit {
                    "Stage all unstaged files and commit (Cmd/Ctrl+Enter)"
                } else {
                    "Commit staged changes (Cmd/Ctrl+Enter)"
                })
                .on_disabled_hover_text(if !has_changes {
                    "No changes to commit"
                } else {
                    "Generating commit message…"
                });
            if commit_resp.clicked() {
                if generate_and_commit_mode {
                    do_generate_and_commit = true;
                } else {
                    do_commit = true;
                }
            }
            // Say what the click will take in before it happens: with nothing staged, both
            // the typed and the generated commit stage every change, untracked files too.
            if has_changes {
                let plural = |n: usize| if n == 1 { "" } else { "s" };
                let scope = if stage_all_on_commit {
                    let n = self.conv.git.unstaged.len();
                    if n == 1 {
                        "Stages and commits the 1 changed file".to_owned()
                    } else {
                        format!("Stages and commits all {n} changed files")
                    }
                } else {
                    let n = self.conv.git.staged.len();
                    format!("Commits {n} staged file{}", plural(n))
                };
                ui.add(
                    egui::Label::new(RichText::new(scope).size(FS_TINY).color(c_text_faint()))
                        .truncate(),
                );
            }
            let (gen_icon, gen_label) = if gen_active {
                ("", "Writing…")
            } else {
                (ICON_MAGIC, "Write message")
            };
            let half_w = ((row_w - 4.0) / 2.0).floor();
            ui.horizontal(|ui| {
                if crate::ui::chrome::ghost_button_icon_sized(
                    ui,
                    gen_icon,
                    gen_label,
                    false,
                    !gen_active && has_changes,
                    half_w,
                )
                .on_hover_text(
                    "Generate a commit message from the diff into the box without committing",
                )
                .on_disabled_hover_text(if !has_changes {
                    "No changes to summarize"
                } else {
                    "Generating commit message…"
                })
                .clicked()
                {
                    // Ask the worker for the diff; the response handler starts the LLM run.
                    self.conv.git_ui.commit_after_gen = false;
                    self.conv.git_ui.commit_gen_error = None;
                    self.conv.git_ui.commit_gen_pending = true;
                    self.request(GitOp::CollectCommitDiff);
                }
                if crate::ui::chrome::ghost_button_icon_sized(
                    ui,
                    ICON_SEARCH,
                    "Review",
                    false,
                    !(staged_empty && unstaged_empty || chat_busy),
                    half_w,
                )
                .on_hover_text("Ask agent to review uncommitted changes")
                .on_disabled_hover_text(if staged_empty && unstaged_empty {
                    "No changes to review"
                } else {
                    "Wait for the active chat to be ready"
                })
                .clicked()
                {
                    self.review_working_tree(ui.ctx());
                }
            });
        });
        if do_generate_and_commit {
            self.conv.git_ui.commit_after_gen = true;
            self.conv.git_ui.commit_gen_error = None;
            self.conv.git_ui.commit_gen_pending = true;
            self.request(GitOp::CollectCommitDiff);
        }
        if do_commit {
            self.commit_changes_with_message(ui.ctx());
        }

        if let Some(err) = self.conv.git_ui.commit_gen_error.clone() {
            ui.add_space(4.0);
            if crate::ui::chrome::dismissible_notice(
                ui,
                "commit_gen_error",
                &format!("Generate failed: {err}"),
            ) {
                self.conv.git_ui.commit_gen_error = None;
            }
        }

        ui.add_space(8.0);
        crate::ui::chrome::hairline(ui);
        ui.add_space(6.0);

        // The diff is now shown as an overlay over the chat window instead of
        // inline in the sidebar; nothing to render here.

        let available_h = ui.available_height();
        let (staged, unstaged) = (self.conv.git.staged.clone(), self.conv.git.unstaged.clone());
        ScrollArea::vertical()
            .id_salt("git_changes_scroll")
            .max_height(available_h)
            .auto_shrink([false, true])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
            .show(ui, |ui| {
                if !staged.is_empty() {
                    self.render_section(ui, "Staged changes", &staged, true);
                    ui.add_space(6.0);
                }
                if !unstaged.is_empty() {
                    self.render_section(ui, "Changes", &unstaged, false);
                }
                if staged.is_empty() && unstaged.is_empty() {
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(
                            RichText::new(ICON_CHECK_CIRCLE)
                                .font(FontId::new(FS_SMALL, icon_font()))
                                .color(c_success()),
                        );
                        ui.label(
                            RichText::new("Working tree clean")
                                .size(FS_SMALL)
                                .color(c_text_muted()),
                        );
                    });
                }
            });
    }

    fn render_section(&mut self, ui: &mut Ui, title: &str, entries: &[GitEntry], staged: bool) {
        self.render_section_header(ui, title, entries, staged);
        ui.add_space(2.0);
        ui.push_id(title, |ui| {
            if self.conv.git_ui.changes_tree_view {
                self.render_change_tree(ui, &build_change_tree(entries), staged, 0.0);
            } else {
                for entry in entries {
                    ui.push_id(&entry.path, |ui| {
                        self.render_change_row(ui, entry, staged, 0.0);
                    });
                }
            }
        });
    }

    fn render_change_tree(
        &mut self,
        ui: &mut Ui,
        tree: &ChangeTree<'_>,
        staged: bool,
        indent: f32,
    ) {
        for dir in &tree.dirs {
            let key = format!("{staged}/{}", dir.path);
            let collapsed = self.conv.git_ui.collapsed_change_dirs.contains(&key);
            let (rect, response) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), SIDEBAR_ROW_H),
                Sense::click(),
            );
            if ui.is_rect_visible(rect) {
                let painter = ui.painter_at(rect);
                if response.hovered() {
                    painter.rect_filled(rect, RADIUS_ROW, c_row_hover());
                }
                let (chevron, folder) = if collapsed {
                    (ICON_CHEVRON_RIGHT, ICON_FOLDER)
                } else {
                    (ICON_ANGLE_DOWN, ICON_FOLDER_OPEN)
                };
                let x = rect.left() + 6.0 + indent;
                let y = rect.center().y;
                painter.text(
                    egui::pos2(x + 7.0, y),
                    egui::Align2::CENTER_CENTER,
                    chevron,
                    FontId::new(FS_TINY, icon_font()),
                    c_text_faint(),
                );
                let icon = painter.text(
                    egui::pos2(x + 16.0, y),
                    egui::Align2::LEFT_CENTER,
                    folder,
                    FontId::new(FS_SMALL, icon_font()),
                    c_text_muted(),
                );
                let left = icon.right() + 5.0;
                let label = single_line_galley(
                    ui,
                    &dir.label,
                    FontId::proportional(FS_SMALL),
                    c_text(),
                    rect.right() - 6.0 - left,
                );
                painter.galley(egui::pos2(left, y - label.size().y / 2.0), label, c_text());
            }
            let clicked = response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(&dir.path)
                .clicked();
            let collapsed = if clicked {
                if collapsed {
                    self.conv.git_ui.collapsed_change_dirs.remove(&key);
                } else {
                    self.conv.git_ui.collapsed_change_dirs.insert(key);
                }
                !collapsed
            } else {
                collapsed
            };
            if !collapsed {
                self.render_change_tree(
                    ui,
                    &dir.tree,
                    staged,
                    (indent + CHANGE_INDENT).min(MAX_CHANGE_INDENT),
                );
            }
        }
        for entry in &tree.files {
            ui.push_id(&entry.path, |ui| {
                self.render_change_row(ui, entry, staged, indent);
            });
        }
    }

    fn render_section_header(
        &mut self,
        ui: &mut Ui,
        title: &str,
        entries: &[GitEntry],
        staged: bool,
    ) {
        let full_w = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(egui::vec2(full_w, 20.0), Sense::hover());
        fixed_row_ui(ui, rect, Layout::right_to_left(Align::Center), |ui| {
            if staged {
                if crate::ui::chrome::icon_button_inline(ui, ICON_CLOSE, FS_TINY, c_text_faint())
                    .on_hover_text("Unstage all")
                    .clicked()
                {
                    let paths: Vec<String> = entries.iter().map(|e| e.path.clone()).collect();
                    self.request(GitOp::Unstage(paths));
                }
            } else {
                if crate::ui::chrome::icon_button_inline_danger(
                    ui,
                    ICON_TRASH,
                    FS_TINY,
                    c_text_faint(),
                )
                .on_hover_text("Discard all changes")
                .clicked()
                {
                    self.request_confirm(crate::app::state::ConfirmAction::GitDiscard {
                        paths: entries.iter().map(|e| e.path.clone()).collect(),
                    });
                }
                if crate::ui::chrome::icon_button_inline(ui, ICON_PLUS, FS_TINY, c_text_faint())
                    .on_hover_text("Stage all")
                    .clicked()
                {
                    let paths: Vec<String> = entries.iter().map(|e| e.path.clone()).collect();
                    self.request(GitOp::Stage(paths));
                }
            }
            if staged || self.conv.git.staged.is_empty() {
                let (icon, tooltip) = if self.conv.git_ui.changes_tree_view {
                    (ICON_MENU, "Switch to flat list")
                } else {
                    (ICON_FOLDER, "Switch to tree view")
                };
                if crate::ui::chrome::icon_button_inline(ui, icon, FS_TINY, c_text_faint())
                    .on_hover_text(tooltip)
                    .clicked()
                {
                    self.conv.git_ui.changes_tree_view = !self.conv.git_ui.changes_tree_view;
                }
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(strong_rich(title, FS_TINY, c_text_muted())).truncate());
            });
        });
    }

    fn render_change_row(&mut self, ui: &mut Ui, entry: &GitEntry, staged: bool, indent: f32) {
        let full_w = ui.available_width();
        let mut open_file = false;
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(full_w, SIDEBAR_ROW_H), Sense::click());
        let hovered = response.hovered();
        // Pure geometric hover test — `Ui::rect_contains_pointer` also checks layer
        // and clip, which the nested child layouts below fail even with the pointer
        // visually on the row.
        let row_hot = ui
            .input(|i| i.pointer.hover_pos())
            .is_some_and(|p| rect.contains(p));

        // Selection highlight if this is the currently-viewed diff.
        let selected = match self.active_diff_target() {
            Some((path, source)) => {
                path == entry.path
                    && matches!(
                        (source, staged),
                        (crate::app::file_explorer::DiffSource::Staged, true)
                            | (crate::app::file_explorer::DiffSource::WorkTree, false)
                    )
            }
            None => {
                self.conv.diff_view.open
                    && self.conv.editor.diff_tab_active
                    && self.conv.git.current_diff_path.as_deref() == Some(entry.path.as_str())
                    && self.conv.git.current_diff_staged.unwrap_or(false) == staged
            }
        };

        let fill = if selected {
            c_row_active()
        } else if hovered {
            c_row_hover()
        } else {
            Color32::TRANSPARENT
        };
        ui.painter()
            .rect_filled(rect, CornerRadius::same(crate::theme::RADIUS_ROW), fill);

        fixed_row_ui(
            ui,
            rect.shrink2(egui::vec2(6.0, 0.0)),
            Layout::left_to_right(Align::Center),
            |ui| {
                if indent > 0.0 {
                    ui.add_space(indent);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    // Action button: stage (when unstaged) / unstage (when staged)
                    if staged {
                        if crate::ui::chrome::icon_button_inline(
                            ui,
                            ICON_CLOSE,
                            FS_TINY,
                            c_text_muted(),
                        )
                        .on_hover_text("Unstage")
                        .clicked()
                        {
                            self.request(GitOp::Unstage(vec![entry.path.clone()]));
                        }
                    } else if crate::ui::chrome::icon_button_inline(
                        ui,
                        ICON_PLUS,
                        FS_TINY,
                        c_text_muted(),
                    )
                    .on_hover_text("Stage")
                    .clicked()
                    {
                        self.request(GitOp::Stage(vec![entry.path.clone()]));
                    }
                    ui.add_space(6.0);
                    // Fixed-width status slot: proportional letters ("M" vs "?") used to
                    // start each file name at a slightly different x.
                    let (status_rect, _) =
                        ui.allocate_exact_size(egui::vec2(12.0, 16.0), Sense::hover());
                    ui.painter().text(
                        status_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        entry.status,
                        // Same size as the Explorer's status letter for the same file.
                        FontId::monospace(FS_TINY),
                        crate::app::file_explorer::git_status_color(entry.status),
                    );
                    ui.add_space(6.0);
                    let (icon, icon_color) =
                        crate::app::file_explorer::file_icon(std::path::Path::new(&entry.path));
                    ui.label(
                        RichText::new(icon)
                            .font(FontId::new(FS_SMALL, icon_font()))
                            .color(icon_color),
                    );
                    ui.add_space(5.0);
                    // Filename first, parent dir faint after — the name is what you scan for.
                    let (dir, file) = match entry.path.rsplit_once('/') {
                        Some((d, f)) => (Some(d), f),
                        None => (None, entry.path.as_str()),
                    };
                    let mut job = LayoutJob::default();
                    job.append(
                        file,
                        0.0,
                        TextFormat::simple(FontId::proportional(FS_SMALL), c_text()),
                    );
                    if let Some(d) = dir.filter(|_| indent == 0.0) {
                        job.append(
                            d,
                            8.0,
                            TextFormat::simple(FontId::proportional(FS_TINY), c_text_faint()),
                        );
                    }
                    // Always reserve a fixed slot on the right for the hover-only
                    // discard button — a truncating label otherwise swallows the
                    // whole row width and the button never gets space on narrow
                    // panels. Reserving it on staged rows too keeps both sections
                    // truncating at the same column.
                    let action_w = 2.0 * (18.0 + ui.spacing().item_spacing.x);
                    let label_w = (ui.available_width() - action_w).max(0.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(label_w, ui.available_height()),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_width(label_w);
                            ui.add(egui::Label::new(job).truncate());
                        },
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        // Discard is destructive — keep it hover-only so it doesn't
                        // read as part of every row.
                        if row_hot
                            && entry.status != 'D'
                            && crate::ui::chrome::icon_button_inline(
                                ui,
                                ICON_FILE,
                                FS_TINY,
                                c_text_faint(),
                            )
                            .on_hover_text("Open file")
                            .clicked()
                        {
                            open_file = true;
                        }
                        if !staged
                            && row_hot
                            && crate::ui::chrome::icon_button_inline_danger(
                                ui,
                                ICON_TRASH,
                                FS_TINY,
                                c_text_faint(),
                            )
                            .on_hover_text("Discard changes")
                            .clicked()
                        {
                            self.request_confirm(crate::app::state::ConfirmAction::GitDiscard {
                                paths: vec![entry.path.clone()],
                            });
                        }
                    });
                });
            },
        );

        // Like VS Code: a click shows the change as a diff in the file's editor tab (editable
        // for working tree changes); the hover action opens the plain file.
        if open_file {
            self.open_changed_file(&entry.path);
        } else if response.clicked() {
            let source = if staged {
                crate::app::file_explorer::DiffSource::Staged
            } else {
                crate::app::file_explorer::DiffSource::WorkTree
            };
            // A deleted or binary file has no editable text: show its patch instead.
            if !self.open_diff_editor(&entry.path, source, None) {
                self.request(GitOp::ShowDiff {
                    path: entry.path.clone(),
                    staged,
                });
                self.conv.diff_view.open = true;
                self.conv.editor.diff_tab_active = true;
            }
        }
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }

    /// Open a changed file in the editor at its first change, with git changes highlighted.
    pub(crate) fn open_changed_file(&mut self, relative: &str) {
        let path = std::path::PathBuf::from(&self.active_workspace().root_path).join(relative);
        if !path.is_file() {
            return;
        }
        let first_changed_line = self
            .git_gutter_line_changes(relative)
            .and_then(|changes| changes.iter().map(|change| change.line).min());
        self.close_editor_git_diff();
        self.apply_diff_action(crate::ui::diff_view::DiffAction::OpenFile {
            path: relative.to_owned(),
            line: first_changed_line.map(|line| line + 1),
        });
        if let Some(index) = self.conv.editor.active.filter(|&index| {
            self.conv.editor.git_full_highlight_path.as_ref()
                == Some(&self.conv.editor.documents[index].path)
        }) {
            self.close_document_diff(index);
        }
    }
}

/// Rows have fixed geometry: overflowing child content must not widen the scroll
/// area's subsequent rows and push their right-aligned actions beyond the panel.
fn fixed_row_ui<R>(
    ui: &mut Ui,
    rect: egui::Rect,
    layout: Layout,
    contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    let mut row_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(layout));
    row_ui.shrink_clip_rect(rect);
    contents(&mut row_ui)
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn change_tree_compacts_directory_chains_and_keeps_each_file() {
        let entries = [
            "README.md",
            "src/app/sidebar/list.rs",
            "src/app/sidebar/row.rs",
            "src/app/main.rs",
            "tests/ui/cases/render.rs",
        ]
        .map(|path| GitEntry {
            path: path.into(),
            status: 'M',
        });
        let tree = build_change_tree(&entries);
        assert_eq!(tree.files[0].path, "README.md");
        let [src, tests] = tree.dirs.as_slice() else {
            panic!("expected src and tests folders");
        };
        assert_eq!(src.label, "src/app");
        assert_eq!(src.tree.files[0].path, "src/app/main.rs");
        let sidebar = &src.tree.dirs[0];
        assert_eq!(sidebar.label, "sidebar");
        assert_eq!(sidebar.path, "src/app/sidebar");
        assert_eq!(
            sidebar
                .tree
                .files
                .iter()
                .map(|file| file.path.as_str())
                .collect::<Vec<_>>(),
            ["src/app/sidebar/list.rs", "src/app/sidebar/row.rs"],
        );
        assert_eq!(tests.label, "tests/ui/cases");
        assert_eq!(tests.tree.files[0].path, "tests/ui/cases/render.rs");
        assert!(build_change_tree(&[]).dirs.is_empty());
    }

    #[test]
    fn git_rows_keep_bulk_actions_inside_narrow_panels() {
        for width in [224.0, 284.0, 624.0] {
            for scale in [1.0, 1.25, 1.5, 2.0] {
                let mut fonts_ready = false;
                let mut harness = egui_kittest::Harness::builder()
                    .with_size(egui::vec2(width + 16.0, 240.0))
                    .with_pixels_per_point(scale)
                    .with_os(egui::os::OperatingSystem::Windows)
                    .build_ui(move |ui| {
                        if !fonts_ready {
                            crate::theme::setup_style(ui.ctx());
                            fonts_ready = true;
                            return;
                        }
                        ui.set_width(width);
                        ScrollArea::vertical().show(ui, |ui| {
                            let right = ui.max_rect().right();
                            // An overflowing file row used to widen the following
                            // section's available area, putting its actions offscreen.
                            let (rect, _) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), 22.0),
                                Sense::hover(),
                            );
                            fixed_row_ui(ui, rect, Layout::left_to_right(Align::Center), |ui| {
                                ui.add(
                                    egui::Label::new("very_long_directory/".repeat(40))
                                        .wrap_mode(egui::TextWrapMode::Extend),
                                );
                            });
                            assert!(ui.max_rect().right() <= right + 0.5);
                            let (rect, _) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), 20.0),
                                Sense::hover(),
                            );
                            fixed_row_ui(ui, rect, Layout::right_to_left(Align::Center), |ui| {
                                for icon in [ICON_TRASH, ICON_PLUS, ICON_FOLDER] {
                                    let response = crate::ui::chrome::icon_button_inline(
                                        ui,
                                        icon,
                                        FS_TINY,
                                        c_text_faint(),
                                    );
                                    assert!(ui.clip_rect().contains_rect(response.rect));
                                    assert!(response.rect.right() <= right + 0.5);
                                }
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    ui.add(egui::Label::new("Changes").truncate());
                                });
                            });
                        });
                    });
                harness.run_steps(3);
            }
        }
    }
}
