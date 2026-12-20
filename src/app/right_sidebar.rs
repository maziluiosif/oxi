//! The right sidebar: a tab bar over the panels that sit beside the work. Explorer (Files |
//! Search), Source Control (Changes, Branches, Git History, Compare) and History (every chat,
//! `chat_history.rs`) are its tabs.
//!
//! Its open state, width and selected tab are global and remembered in settings; its content
//! follows the active worktree (the git worker re-roots on every worktree switch, see
//! `refresh_git_cwd`). Distraction Free mode hides it without touching the saved state.

use eframe::egui::{self, CornerRadius, Margin, Sense, Ui};

use crate::settings::{AppSettings, RIGHT_SIDEBAR_W_MAX, RIGHT_SIDEBAR_W_MIN, RightSidebarTab};
use crate::theme::*;

use super::OxiApp;
use super::git_panel::GitTab;

/// What the right sidebar shows on screen. Seeded from settings at startup; the settings keep
/// the saved layout, which Distraction Free mode leaves alone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct RightSidebarState {
    pub open: bool,
    pub width: f32,
    pub tab: RightSidebarTab,
    /// Explorer's Files | Search toggle. Not saved: every launch starts on Files.
    pub explorer: ExplorerView,
}

/// What the Explorer tab shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ExplorerView {
    /// The active worktree's file tree (⌘E).
    #[default]
    Files,
    /// Find in Files (⌘⇧F) and Find References (⇧F12) results.
    Search,
}

impl ExplorerView {
    const ALL: [Self; 2] = [Self::Files, Self::Search];

    fn label(self) -> &'static str {
        match self {
            Self::Files => "Files",
            Self::Search => "Search",
        }
    }
}

impl RightSidebarState {
    pub(crate) fn from_settings(settings: &AppSettings) -> Self {
        Self {
            open: settings.right_sidebar_open,
            width: settings.right_sidebar_width,
            tab: settings.right_sidebar_tab,
            explorer: ExplorerView::default(),
        }
    }

    /// The column width the layout gives an open sidebar.
    pub(crate) fn clamped_width(&self) -> f32 {
        self.width.clamp(RIGHT_SIDEBAR_W_MIN, RIGHT_SIDEBAR_W_MAX)
    }
}

fn tab_icon(tab: RightSidebarTab) -> &'static str {
    match tab {
        RightSidebarTab::Explorer => ICON_EXPLORER,
        RightSidebarTab::SourceControl => ICON_GIT,
        RightSidebarTab::History => ICON_HISTORY,
    }
}

/// The keys that show `tab`, for its hover text.
fn tab_shortcut(tab: RightSidebarTab) -> String {
    match tab {
        RightSidebarTab::Explorer => {
            super::commands::shortcut_label(egui::Modifiers::COMMAND, egui::Key::E)
        }
        RightSidebarTab::SourceControl => super::commands::shortcut_label(
            egui::Modifiers::COMMAND.plus(egui::Modifiers::SHIFT),
            egui::Key::B,
        ),
        RightSidebarTab::History => super::commands::shortcut_label(
            egui::Modifiers::COMMAND.plus(egui::Modifiers::SHIFT),
            egui::Key::H,
        ),
    }
}

impl OxiApp {
    /// Whether Source Control is on screen: the git refresh cadence and the editor's Compare
    /// gutter follow it.
    pub(crate) fn source_control_shown(&self) -> bool {
        self.conv.right_sidebar.open
            && self.conv.right_sidebar.tab == RightSidebarTab::SourceControl
    }

    /// Whether Explorer is on screen showing `view`.
    pub(crate) fn explorer_shown(&self, view: ExplorerView) -> bool {
        let shown = &self.conv.right_sidebar;
        shown.open && shown.tab == RightSidebarTab::Explorer && shown.explorer == view
    }

    /// Open the right sidebar on Explorer's `view`; already showing, it stays. ⌘E shows Files;
    /// Find in Files and Find References show Search (`show_project_search`).
    pub(crate) fn show_explorer(&mut self, view: ExplorerView) {
        self.conv.right_sidebar.explorer = view;
        self.show_right_sidebar_tab(RightSidebarTab::Explorer);
    }

    /// The status bar's Files and Search buttons: Explorer on `view`, hidden again when that
    /// is what shows.
    pub(crate) fn toggle_explorer(&mut self, view: ExplorerView) {
        if self.explorer_shown(view) {
            self.set_right_sidebar(false, RightSidebarTab::Explorer);
            self.focus_active_view_next_frame();
        } else {
            match view {
                ExplorerView::Files => {
                    self.show_explorer(view);
                    self.focus_active_view_next_frame();
                }
                ExplorerView::Search => self.show_project_search(),
            }
        }
    }

    /// ⌥⌘B (Ctrl+Alt+B) and the window's top-right corner.
    pub(crate) fn toggle_right_sidebar(&mut self) {
        let open = !self.conv.right_sidebar.open;
        self.set_right_sidebar(open, self.conv.right_sidebar.tab);
        self.focus_active_view_next_frame();
    }

    /// Open the right sidebar on `tab`; already showing, it stays. ⌘⇧B shows Source Control.
    pub(crate) fn show_right_sidebar_tab(&mut self, tab: RightSidebarTab) {
        self.set_right_sidebar(true, tab);
    }

    /// The status bar's branch: Source Control on `tab`, hidden again when that is what shows.
    pub(crate) fn toggle_source_control_tab(&mut self, tab: GitTab) {
        if self.source_control_shown() && self.conv.git_ui.tab == tab {
            self.set_right_sidebar(false, RightSidebarTab::SourceControl);
        } else {
            self.conv.git_ui.tab = tab;
            self.show_right_sidebar_tab(RightSidebarTab::SourceControl);
        }
        self.focus_active_view_next_frame();
    }

    /// Show or hide the right sidebar on `tab`, and remember it.
    fn set_right_sidebar(&mut self, open: bool, tab: RightSidebarTab) {
        let shown = &mut self.conv.right_sidebar;
        let changed = shown.open != open || shown.tab != tab;
        shown.open = open;
        shown.tab = tab;
        let saved = &mut self.conv.settings;
        let unsaved = saved.right_sidebar_open != open || saved.right_sidebar_tab != tab;
        saved.right_sidebar_open = open;
        saved.right_sidebar_tab = tab;
        if changed && self.source_control_shown() {
            self.ensure_git_channels();
            let _ = self
                .conv
                .git_ui
                .tx
                .as_ref()
                .map(|t| t.send(crate::git::GitOp::Refresh));
        }
        if unsaved {
            self.save_settings_quietly();
        }
    }

    /// Whether `tab` can be picked: Source Control needs a git repository.
    fn right_sidebar_tab_enabled(&self, tab: RightSidebarTab) -> bool {
        match tab {
            RightSidebarTab::Explorer | RightSidebarTab::History => true,
            RightSidebarTab::SourceControl => self.conv.git.repo || self.conv.git.busy,
        }
    }

    /// The right column: the tab bar, then the selected tab.
    pub(crate) fn render_right_sidebar(&mut self, ui: &mut Ui) {
        let tab = self.conv.right_sidebar.tab;
        if tab == RightSidebarTab::SourceControl && self.conv.git_ui.rx.is_none() {
            // The sidebar can come up open straight from settings, so make sure the worker
            // exists and we don't sit on a stale "Not a git repository" default state.
            self.ensure_git_channels();
            let _ = self
                .conv
                .git_ui
                .tx
                .as_ref()
                .map(|t| t.send(crate::git::GitOp::Refresh));
        }
        ui.set_min_width(ui.max_rect().width());
        ui.set_min_height(ui.max_rect().height());
        egui::Frame::new()
            .fill(c_bg_sidebar())
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.set_min_width(ui.max_rect().width());
                ui.set_min_height(ui.max_rect().height());
                self.render_right_sidebar_tab_bar(ui);
                match tab {
                    RightSidebarTab::Explorer => match self.conv.right_sidebar.explorer {
                        ExplorerView::Files => self.render_file_explorer(ui),
                        ExplorerView::Search => self.render_project_search(ui),
                    },
                    RightSidebarTab::SourceControl => self.render_source_control(ui),
                    RightSidebarTab::History => self.render_history(ui),
                }
            });
        ui.expand_to_include_rect(ui.max_rect());
    }

    /// One button per tab, the selected tab's title and its actions. The top-right corner's
    /// toggle floats over the end of this row.
    fn render_right_sidebar_tab_bar(&mut self, ui: &mut Ui) {
        let selected = self.conv.right_sidebar.tab;
        ui.horizontal(|ui| {
            ui.set_height(SIDEBAR_HEADER_H);
            ui.spacing_mut().item_spacing.x = 6.0;
            for tab in RightSidebarTab::ALL {
                let enabled = self.right_sidebar_tab_enabled(tab);
                if tab_button(ui, tab, tab == selected, enabled).clicked() {
                    self.show_right_sidebar_tab(tab);
                }
            }
            ui.label(strong_rich(selected.label(), FS_SMALL, c_text_strong()));
            match selected {
                RightSidebarTab::Explorer | RightSidebarTab::History => {}
                RightSidebarTab::SourceControl => self.render_git_busy(ui),
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(crate::ui::window_chrome::RIGHT_CONTROLS_W);
                match selected {
                    // Files and Search carry their own actions next to the toggle.
                    RightSidebarTab::Explorer | RightSidebarTab::History => {}
                    RightSidebarTab::SourceControl => self.render_git_refresh(ui),
                }
            });
        });
    }

    /// Explorer's Files | Search toggle, at the start of each view's toolbar row.
    pub(crate) fn render_explorer_view_toggle(&mut self, ui: &mut Ui) {
        let views = ExplorerView::ALL;
        let selected = self.conv.right_sidebar.explorer;
        let labels = views.map(ExplorerView::label);
        let index = views.iter().position(|view| *view == selected).unwrap_or(0);
        if let Some(picked) =
            crate::ui::chrome::segmented_control(ui, "explorer_view", &labels, index, None)
        {
            self.conv.right_sidebar.explorer = views[picked];
            if views[picked] == ExplorerView::Search {
                self.conv.project_search.focus_query = true;
            }
        }
    }
}

/// A tab of the right sidebar's tab bar: its icon, filled while selected, dimmed and inert
/// while the tab has nothing to show.
fn tab_button(ui: &mut Ui, tab: RightSidebarTab, selected: bool, enabled: bool) -> egui::Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), sense);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, selected, tab.label())
    });
    let hovered = enabled && (response.hovered() || response.has_focus());
    let radius = CornerRadius::same(RADIUS_CHIP);
    if selected && enabled {
        ui.painter().rect_filled(rect, radius, c_row_active());
    } else if hovered {
        ui.painter().rect_filled(rect, radius, c_row_hover());
    }
    let ink = if !enabled {
        c_text_faint()
    } else if selected || hovered {
        c_accent()
    } else {
        c_sidebar_section()
    };
    crate::ui::chrome::paint_icon_glyph(ui.painter(), rect.center(), tab_icon(tab), FS_SMALL, ink);
    crate::ui::chrome::keyboard_focus_ring(ui, &response, radius);
    let hover = if enabled {
        format!("{} ({})", tab.label(), tab_shortcut(tab))
    } else {
        match tab {
            RightSidebarTab::Explorer | RightSidebarTab::History => tab.label().to_owned(),
            RightSidebarTab::SourceControl => "Source Control: not a git repository".to_owned(),
        }
    };
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
    .on_hover_text(hover)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::git_panel::GitTab;
    use egui::accesskit::Role;
    use egui_kittest::kittest::{NodeT, Queryable};

    fn app() -> OxiApp {
        crate::secrets::use_mock_store();
        OxiApp::new()
    }

    /// The right sidebar alone in a window, its fonts installed before it first draws. A
    /// stand-in channel keeps the git worker from starting: each test sets the git state.
    fn sidebar_harness(mut app: OxiApp) -> egui_kittest::Harness<'static, OxiApp> {
        app.conv.git_ui.rx = Some(std::sync::mpsc::channel().1);
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(360.0, 600.0))
            .build_ui_state(
                |ui, app: &mut OxiApp| match ui.ctx().cumulative_frame_nr() {
                    0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                    1 | 2 => {}
                    _ => app.render_right_sidebar(ui),
                },
                app,
            );
        harness.run_steps(6);
        harness
    }

    #[test]
    fn source_control_is_disabled_with_a_notice_outside_a_git_repository() {
        let mut app = app();
        app.conv.right_sidebar.tab = RightSidebarTab::SourceControl;
        app.conv.git = crate::git::GitState::default();
        let harness = sidebar_harness(app);

        let tab = harness.get_by_role_and_label(Role::Button, "Source Control");
        assert!(tab.accesskit_node().is_disabled());
        harness.get_by_label("Not a git repository");
    }

    #[test]
    fn source_control_shows_changes_branches_git_history_and_compare() {
        let mut app = app();
        app.conv.right_sidebar.tab = RightSidebarTab::SourceControl;
        app.conv.git.repo = true;
        app.conv.git.branch = "main".into();
        let harness = sidebar_harness(app);

        let tab = harness.get_by_role_and_label(Role::Button, "Source Control");
        assert!(!tab.accesskit_node().is_disabled());
        for label in ["Changes", "Branches", "Git History", "Compare"] {
            assert!(
                harness.query_all_by_label(label).next().is_some(),
                "{label} sub-tab"
            );
        }
        assert!(harness.query_by_label("Not a git repository").is_none());
    }

    #[test]
    fn explorer_shows_files_and_search_behind_a_toggle() {
        let root = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-explorer-tab", "d");
        std::fs::create_dir_all(&root).unwrap();
        let mut app = app();
        app.active_workspace_mut().root_path = root.display().to_string();
        app.conv.right_sidebar.open = true;
        app.conv.right_sidebar.tab = RightSidebarTab::Explorer;
        let mut harness = sidebar_harness(app);

        let on = |harness: &egui_kittest::Harness<'_, OxiApp>, label| {
            harness
                .get_by_role_and_label(Role::RadioButton, label)
                .accesskit_node()
                .toggled()
                == Some(egui::accesskit::Toggled::True)
        };
        assert!(on(&harness, "Files"));
        assert!(!on(&harness, "Search"));
        assert!(harness.state().explorer_shown(ExplorerView::Files));
        assert!(
            harness.query_all_by_role(Role::TextInput).next().is_none(),
            "Files shows the tree, not the search field"
        );

        harness
            .get_by_role_and_label(Role::RadioButton, "Search")
            .click();
        harness.run_steps(2);
        assert!(on(&harness, "Search"));
        assert!(harness.state().explorer_shown(ExplorerView::Search));
        assert!(
            harness.query_all_by_role(Role::TextInput).next().is_some(),
            "Search shows its query field"
        );

        harness
            .get_by_role_and_label(Role::RadioButton, "Files")
            .click();
        harness.run_steps(2);
        assert!(harness.state().explorer_shown(ExplorerView::Files));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn opening_a_file_leaves_the_right_sidebar_as_it_is() {
        let root = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-open-file", "d");
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("notes.md");
        std::fs::write(&file, "notes").unwrap();
        let mut app = app();
        app.active_workspace_mut().root_path = root.display().to_string();
        app.conv.right_sidebar.open = false;
        app.conv.right_sidebar.tab = RightSidebarTab::SourceControl;
        let before = app.conv.right_sidebar;

        app.open_editor_file(file);
        assert!(app.conv.editor.active_document().is_some());
        assert_eq!(app.conv.right_sidebar, before);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn toggling_the_right_sidebar_is_remembered_globally() {
        let mut app = app();
        let was_open = app.conv.right_sidebar.open;

        app.toggle_right_sidebar();
        assert_eq!(app.conv.right_sidebar.open, !was_open);
        assert_eq!(app.conv.settings.right_sidebar_open, !was_open);

        app.toggle_right_sidebar();
        assert_eq!(app.conv.right_sidebar.open, was_open);
        assert_eq!(app.conv.settings.right_sidebar_open, was_open);
    }

    #[test]
    fn showing_source_control_opens_it_and_keeps_it_open() {
        let mut app = app();
        if app.conv.right_sidebar.open {
            app.toggle_right_sidebar();
        }

        app.show_right_sidebar_tab(RightSidebarTab::SourceControl);
        assert!(app.source_control_shown());
        assert_eq!(
            app.conv.settings.right_sidebar_tab,
            RightSidebarTab::SourceControl
        );
        app.show_right_sidebar_tab(RightSidebarTab::SourceControl);
        assert!(app.source_control_shown(), "a second press keeps it shown");

        app.toggle_right_sidebar();
        assert!(!app.source_control_shown());
    }

    #[test]
    fn the_branch_button_shows_branches_and_hides_them_again() {
        let mut app = app();
        if app.conv.right_sidebar.open {
            app.toggle_right_sidebar();
        }

        app.toggle_source_control_tab(GitTab::Branches);
        assert!(app.source_control_shown());
        assert_eq!(app.conv.git_ui.tab, GitTab::Branches);

        app.conv.git_ui.tab = GitTab::Changes;
        app.toggle_source_control_tab(GitTab::Branches);
        assert!(
            app.source_control_shown(),
            "another sub-tab showing: switch"
        );
        assert_eq!(app.conv.git_ui.tab, GitTab::Branches);

        app.toggle_source_control_tab(GitTab::Branches);
        assert!(!app.conv.right_sidebar.open, "Branches showing: hide");
        assert!(!app.conv.settings.right_sidebar_open);
    }
}
