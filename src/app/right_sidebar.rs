//! The right sidebar: a tab bar over the panels that sit beside the work. Explorer (the file
//! tree), Search (Find in Files and Find References), Source Control (Changes, Branches, Git
//! History, Compare) and History (every chat, `chat_history.rs`) are its tabs.
//!
//! Its open state, width and selected tab are global and remembered in settings; its content
//! follows the active worktree (the git worker re-roots on every worktree switch, see
//! `refresh_git_cwd`). Distraction Free mode hides it without touching the saved state.

use eframe::egui::{self, CornerRadius, Margin, Sense, Ui};

use crate::settings::{AppSettings, RIGHT_SIDEBAR_W_MAX, RIGHT_SIDEBAR_W_MIN, RightSidebarTab};
use crate::theme::*;

use super::OxiApp;
use super::git_panel::GitTab;

/// Around the sidebar's content. Its lists' scroll bars sit in it.
pub(super) const PADDING: f32 = 8.0;
/// Under the tab bar, before what a tab starts with.
pub(super) const CONTENT_GAP: f32 = 8.0;
/// Between the fields or controls stacked above a tab's list.
pub(super) const FIELD_GAP: f32 = 4.0;
/// Above a tab's list.
pub(super) const LIST_GAP: f32 = 4.0;
/// The side of an icon button, and what is between two of them.
pub(super) const BUTTON: f32 = 24.0;
pub(super) const BUTTON_GAP: f32 = 2.0;

/// What the right sidebar shows on screen. Seeded from settings at startup; the settings keep
/// the saved layout, which Distraction Free mode leaves alone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct RightSidebarState {
    pub open: bool,
    pub width: f32,
    pub tab: RightSidebarTab,
}

impl RightSidebarState {
    pub(crate) fn from_settings(settings: &AppSettings) -> Self {
        Self {
            open: settings.right_sidebar_open,
            width: settings.right_sidebar_width,
            tab: settings.right_sidebar_tab,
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
        RightSidebarTab::Search => ICON_SEARCH,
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
        RightSidebarTab::Search => super::commands::shortcut_label(
            egui::Modifiers::COMMAND.plus(egui::Modifiers::SHIFT),
            egui::Key::F,
        ),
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
    /// Whether `tab` is on screen.
    pub(crate) fn right_sidebar_shows(&self, tab: RightSidebarTab) -> bool {
        self.conv.right_sidebar.open && self.conv.right_sidebar.tab == tab
    }

    /// Whether Source Control is on screen: the git refresh cadence and the editor's Compare
    /// gutter follow it.
    pub(crate) fn source_control_shown(&self) -> bool {
        self.right_sidebar_shows(RightSidebarTab::SourceControl)
    }

    /// Whether the file tree is on screen.
    pub(crate) fn explorer_shown(&self) -> bool {
        self.right_sidebar_shows(RightSidebarTab::Explorer)
    }

    /// Open the right sidebar on the file tree (⌘E); already showing, it stays.
    pub(crate) fn show_explorer(&mut self) {
        self.show_right_sidebar_tab(RightSidebarTab::Explorer);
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
            RightSidebarTab::Explorer | RightSidebarTab::Search | RightSidebarTab::History => true,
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
            .inner_margin(Margin::same(PADDING as i8))
            .show(ui, |ui| {
                ui.set_min_width(ui.max_rect().width());
                ui.set_min_height(ui.max_rect().height());
                self.render_right_sidebar_tab_bar(ui);
                match tab {
                    RightSidebarTab::Explorer => self.render_file_explorer(ui),
                    RightSidebarTab::Search => self.render_project_search(ui),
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
                    if tab == RightSidebarTab::Search {
                        self.conv.project_search.focus();
                    }
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(crate::ui::window_chrome::RIGHT_CONTROLS_W);
                let mut progress = None;
                if selected == RightSidebarTab::SourceControl {
                    self.render_git_refresh(ui);
                    progress = self.git_progress();
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    tab_title(ui, selected.label(), progress);
                });
            });
        });
    }
}

/// The selected tab's title and what it is busy with, in the room the tab bar's buttons leave:
/// the text on the `progress` gives way first, then the title.
fn tab_title(ui: &mut Ui, title: &str, progress: Option<&str>) {
    const SPINNER: f32 = 12.0;
    /// Less than this shows nothing of the text but its "…".
    const PROGRESS_MIN: f32 = 24.0;
    let spinner = progress.map_or(0.0, |_| SPINNER + ui.spacing().item_spacing.x);
    let title = egui::WidgetText::from(strong_rich(title, FS_SMALL, c_text_strong())).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        ui.available_width() - spinner,
        egui::TextStyle::Body,
    );
    ui.label(title);
    let Some(progress) = progress else {
        return;
    };
    let name = "Git operation in progress";
    let spinner = crate::theme::spinner(ui, SPINNER, c_text_muted());
    spinner
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ProgressIndicator, true, name));
    spinner.on_hover_text(format!("{name}: {progress}"));
    if ui.available_width() >= PROGRESS_MIN {
        let text = egui::RichText::new(progress)
            .size(FS_TINY)
            .color(c_text_muted());
        ui.add(egui::Label::new(text).truncate())
            .on_hover_text(name);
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
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(BUTTON), sense);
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
            RightSidebarTab::Explorer | RightSidebarTab::Search | RightSidebarTab::History => {
                tab.label().to_owned()
            }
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
    use crate::app::add_to_chat::{self, tests::Folder};
    use crate::app::conversation::find_tests::{Window, click_button};
    use crate::app::git_panel::GitTab;
    use egui::accesskit::Role;
    use egui_kittest::kittest::{NodeT, Queryable};

    /// With settings of its own, which hold the sidebar's state.
    fn app() -> OxiApp {
        crate::app_dirs::isolate_config_dir("right-sidebar");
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

    /// The whole window on `folder` with the right sidebar open. The settings its clicks save are
    /// this test's own.
    fn sidebar_window(folder: &Folder) -> Window {
        crate::app_dirs::isolate_config_dir("right-sidebar");
        let mut app = add_to_chat::tests::app(folder);
        app.conv.right_sidebar.open = true;
        add_to_chat::tests::window(app)
    }

    /// The tab bar's tabs, left to right, each with whether it is selected.
    fn tabs(window: &Window) -> Vec<(String, bool)> {
        let row = window.get_by_role_and_label(Role::Button, "Source Control");
        let row = row.rect().y_range();
        let mut tabs: Vec<_> = window
            .query_all_by_role(Role::Button)
            .filter(|button| button.rect().y_range() == row)
            .filter_map(|button| {
                let node = button.accesskit_node();
                let selected = node.toggled()? == egui::accesskit::Toggled::True;
                Some((button.rect().left(), node.label()?, selected))
            })
            .collect();
        tabs.sort_by(|a, b| a.0.total_cmp(&b.0));
        tabs.into_iter()
            .map(|(_, label, selected)| (label, selected))
            .collect()
    }

    #[test]
    fn explorer_search_source_control_and_history_are_tabs_side_by_side() {
        let folder = Folder::new();
        let mut window = sidebar_window(&folder);
        let with_selected = |selected: &str| {
            ["Explorer", "Search", "Source Control", "History"]
                .map(|tab| (tab.to_owned(), tab == selected))
        };
        assert_eq!(tabs(&window), with_selected("Explorer"));
        assert!(window.query_by_label("New folder").is_some(), "the tree");
        assert!(
            window.query_all_by_role(Role::RadioButton).next().is_none(),
            "no toggle in Explorer"
        );

        click_button(&mut window, "Search");
        assert_eq!(tabs(&window), with_selected("Search"));
        assert!(window.query_by_label("New folder").is_none());
        assert!(
            window.query_by_label("Case sensitive").is_some(),
            "the form"
        );
        assert!(
            window.query_all_by_role(Role::RadioButton).next().is_none(),
            "no toggle in Search"
        );

        click_button(&mut window, "Explorer");
        assert_eq!(tabs(&window), with_selected("Explorer"));
        assert!(window.query_by_label("New folder").is_some());
    }

    #[test]
    fn explorers_buttons_end_the_roots_row_and_act_on_the_tree() {
        let folder = Folder::new();
        let mut window = sidebar_window(&folder);
        let icon = egui::FontId::new(FS_SMALL, icon_font());
        for glyph in [ICON_COLLAPSE_ALL, ICON_EXPAND_ALL] {
            let glyph = glyph.chars().next().unwrap();
            assert!(window.ctx.fonts_mut(|fonts| fonts.has_glyph(&icon, glyph)));
        }

        let root_path = window.state().active_workspace().root_path.clone();
        let root_name = std::path::Path::new(&root_path).file_name().unwrap();
        let root_name = root_name.to_str().unwrap().to_owned();
        for width in [240.0, 360.0] {
            window.state_mut().conv.right_sidebar.width = width;
            window.run_steps(3);
            let root = window.get_by_label(&root_name).rect();
            let mut left = root.right();
            for name in ["New file", "New folder", "Collapse all", "Refresh"] {
                let button = window.get_by_label(name).rect();
                assert_eq!(button.y_range(), root.y_range(), "{name} at {width}");
                assert_eq!(button.width(), BUTTON);
                assert_eq!(button.left() - left, BUTTON_GAP, "{name} at {width}");
                left = button.right();
            }
            // The paddings of the sidebar and the harness.
            assert_eq!(window.ctx.content_rect().right() - left, 16.0);
        }
        for gone in ["Filter files", "Reveal active file"] {
            assert!(window.query_by_label(gone).is_none(), "{gone}");
        }

        let folder = std::path::PathBuf::from(&root_path).join("folder");
        window.state_mut().conv.explorer.expanded.insert(folder);
        click_button(&mut window, "Collapse all");
        assert!(window.state().conv.explorer.expanded.is_empty());

        // The root folds by its name, and a new file unfolds it.
        let root = std::path::PathBuf::from(&root_path);
        window.get_by_label(&root_name).click();
        window.run_steps(3);
        assert!(window.state().conv.explorer.collapsed_roots.contains(&root));
        click_button(&mut window, "New file");
        assert!(window.state().conv.explorer.collapsed_roots.is_empty());
        window.event(egui::Event::Text("made.txt".into()));
        window.run_steps(1);
        window.key_press(egui::Key::Enter);
        window.run_steps(3);
        assert!(root.join("made.txt").is_file());
    }

    #[test]
    fn every_tab_starts_at_the_same_height() {
        let folder = Folder::new();
        let mut window = source_control_window(&folder);
        let mut top = |tab: RightSidebarTab, first: &str| {
            window.state_mut().conv.right_sidebar.tab = tab;
            window.run_steps(3);
            let bar = window.get_by_role_and_label(Role::Button, "Source Control");
            let below = bar.rect().bottom();
            let first = if first.is_empty() {
                let fields = window.query_all_by_role(Role::TextInput);
                let fields = fields.map(|field| field.rect());
                let fields = fields.filter(|field| field.left() > bar.rect().left() - 80.0);
                fields.map(|field| field.top()).fold(f32::MAX, f32::min)
            } else {
                window.get_by_label(first).rect().top()
            };
            first - below
        };
        let explorer = top(RightSidebarTab::Explorer, "Refresh");
        let source_control = top(RightSidebarTab::SourceControl, ICON_CLOUD_DOWNLOAD);
        assert_eq!(explorer, source_control);
        // The text starts inside its field's frame.
        for tab in [RightSidebarTab::Search, RightSidebarTab::History] {
            let inside = top(tab, "") - explorer;
            assert!((0.0..=5.0).contains(&inside), "{tab:?}: {inside}");
        }
    }

    /// The window with Source Control selected in a git repository. A stand-in channel keeps the
    /// git worker from starting.
    fn source_control_window(folder: &Folder) -> Window {
        let mut window = sidebar_window(folder);
        let conv = &mut window.state_mut().conv;
        conv.git_ui.rx = Some(std::sync::mpsc::channel().1);
        conv.git.repo = true;
        conv.git.branch = "main".into();
        conv.right_sidebar.tab = RightSidebarTab::SourceControl;
        window
    }

    /// What a tab bar had room for.
    #[derive(Debug)]
    struct TabBarTexts {
        title_cut: bool,
        /// Whether what git does is there to read.
        progress_shown: bool,
    }

    /// Makes the sidebar `width` wide while git is `busy` with something, and checks that all of
    /// the tab bar is in the sidebar, clear of the window's toggle and of each other.
    #[track_caller]
    fn check_tab_bar(window: &mut Window, width: f32, busy: Option<&str>) -> TabBarTexts {
        let conv = &mut window.state_mut().conv;
        conv.right_sidebar.width = width;
        conv.git.busy = busy.is_some();
        conv.git.last_op = busy.map(str::to_owned);
        window.run_steps(3);

        let row = window.get_by_role_and_label(Role::Button, "History").rect();
        let in_row = |node: &egui_kittest::Node<'_>| row.y_range().contains(node.rect().center().y);
        let labels = window.query_all_by_role(Role::Label).filter(in_row);
        let labels = labels.filter(|label| label.rect().left() > row.right());
        let mut parts: Vec<_> = labels
            .map(|label| (label.value().unwrap_or_default(), label.rect()))
            .collect();
        assert_eq!(parts[0].0, "Source Control");
        let progress_shown = parts.len() > 1;
        for name in ["Explorer", "Search", "Source Control", "History", "Refresh"] {
            let buttons = window.query_all_by_role_and_label(Role::Button, name);
            let button = buttons.filter(in_row).map(|button| button.rect()).next();
            parts.push((format!("the {name} button"), button.expect(name)));
        }
        if busy.is_some() {
            let spinner = window.get_by_label("Git operation in progress").rect();
            parts.push(("the spinner".into(), spinner));
        }

        // The harness has a margin of 8.
        let sidebar_right = window.ctx.content_rect().right() - 8.0;
        let left = sidebar_right - width;
        let right = sidebar_right - crate::ui::window_chrome::RIGHT_CONTROLS_W;
        parts.sort_by(|a, b| a.1.left().total_cmp(&b.1.left()));
        assert!(parts[0].1.left() >= left, "{width} {busy:?}: {parts:?}");
        assert!(
            parts.last().unwrap().1.right() <= right,
            "{width} {busy:?}: {parts:?}"
        );
        for pair in parts.windows(2) {
            assert!(
                pair[0].1.right() <= pair[1].1.left(),
                "{width} {busy:?}: {parts:?}"
            );
        }

        let mut shapes = window.output().shapes.iter();
        let title_cut = shapes.find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.text() == "Source Control" => {
                Some(text.galley.elided)
            }
            _ => None,
        });
        TabBarTexts {
            title_cut: title_cut.expect("the title is drawn"),
            progress_shown,
        }
    }

    #[test]
    fn a_narrow_tab_bar_cuts_its_title_and_keeps_its_buttons() {
        let folder = Folder::new();
        let mut window = source_control_window(&folder);
        for width in [260.0, 280.0, 300.0, 320.0, 340.0, 400.0] {
            for busy in [None, Some("refresh"), Some("collect commit diff")] {
                check_tab_bar(&mut window, width, busy);
            }
        }
        let wide = check_tab_bar(&mut window, 360.0, None);
        assert!(!wide.title_cut);
        let wide_busy = check_tab_bar(&mut window, 360.0, Some("refresh"));
        assert!(!wide_busy.title_cut && wide_busy.progress_shown);
        let narrow = check_tab_bar(&mut window, 240.0, None);
        assert!(narrow.title_cut);
        let narrow_busy = check_tab_bar(&mut window, 240.0, Some("refresh"));
        assert!(narrow_busy.title_cut && !narrow_busy.progress_shown);
        // The text gives way before the title: there is a width with a whole title and no text.
        let between = check_tab_bar(&mut window, 320.0, Some("refresh"));
        assert!(!between.title_cut && !between.progress_shown, "{between:?}");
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
