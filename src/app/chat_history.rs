//! History: the right sidebar's list of every chat, archived ones included and marked,
//! with project and period filters and a search over titles and what was said. It starts on the
//! current project.

use crate::ui::scrollbar::ScrollAreaExt as _;
use eframe::egui::scroll_area::ScrollBarVisibility;
use eframe::egui::{self, Color32, CornerRadius, FontId, RichText, ScrollArea, Sense, Stroke, Ui};

use crate::settings::RightSidebarTab;
use crate::theme::*;

use super::state::{ConfirmAction, SessionKey};
use super::{OxiApp, right_sidebar};

/// Whose chats History lists.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub(crate) enum HistoryProject {
    /// The project in front, whichever that is.
    #[default]
    Current,
    All,
    /// The project with this root, whatever is in front.
    Root(String),
}

/// History's search and filters. Not saved: each launch lists the current project's chats, of
/// any age.
#[derive(Default)]
pub(crate) struct HistoryState {
    /// The search field's text.
    pub query: String,
    /// Focus the search field on its next frame (⌘⇧E).
    pub focus_search: bool,
    /// Whose chats are listed.
    pub project: HistoryProject,
    /// Only chats changed in the last this many days; `None` lists every age.
    pub days: Option<i64>,
    /// Search results per chat, keyed by `(workspace_idx, session_idx)`.
    pub search_cache: std::collections::HashMap<(usize, usize), SearchHit>,
}

/// Whether one chat matched the search, and what that answer was computed from.
pub(crate) struct SearchHit {
    query: String,
    title: String,
    /// Message count and the size of the last message: changes whenever the chat does.
    stamp: (usize, usize),
    hit: bool,
    preview: Option<String>,
}

/// A chat History lists.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct HistoryChat {
    pub key: SessionKey,
    /// Closed: it has no tab, and opening it brings it back.
    pub archived: bool,
}

impl OxiApp {
    /// Whether History is on screen.
    pub(crate) fn history_shown(&self) -> bool {
        self.right_sidebar_shows(RightSidebarTab::History)
    }

    /// ⌘⇧H: the right sidebar on History; already showing, it stays.
    pub(crate) fn show_history(&mut self) {
        self.show_right_sidebar_tab(RightSidebarTab::History);
    }

    /// The "moved to History" notice: History on every project, since any of them can have had
    /// chats moved.
    pub(crate) fn show_all_history(&mut self) {
        self.conv.history.project = HistoryProject::All;
        self.show_history();
    }

    /// ⌘⇧E and the left sidebar's search button: History with its search field focused.
    pub(crate) fn search_history(&mut self) {
        self.show_history();
        self.conv.history.focus_search = true;
    }

    /// "Show N more chats…" under a checkout of project `wi`: History showing only that
    /// project's chats, of any age.
    pub(crate) fn show_project_history(&mut self, wi: usize) {
        let project = self.sidebar_top_project(wi);
        let current = self.sidebar_top_project(self.conv.active_workspace);
        self.conv.history.project = if project == current {
            HistoryProject::Current
        } else {
            HistoryProject::Root(self.conv.workspaces[project].root_path.clone())
        };
        self.conv.history.days = None;
        self.show_history();
    }

    /// The projects History lists chats of: those on the sidebar, and the assistant's
    /// workspace, which has its own row there.
    fn history_projects(&self) -> Vec<usize> {
        let mut projects = self.sidebar_projects();
        if let Some(assistant) = self.assistant_workspace()
            && !projects.contains(&assistant)
        {
            projects.push(assistant);
        }
        projects
    }

    /// The project in front, unless there is none on the sidebar (no project open).
    fn history_current_project(&self) -> Option<usize> {
        let current = self.sidebar_top_project(self.conv.active_workspace);
        self.history_projects()
            .contains(&current)
            .then_some(current)
    }

    /// The root of the only project History lists; `None` when it lists all.
    fn history_project_root(&self) -> Option<&str> {
        match &self.conv.history.project {
            HistoryProject::Current => self
                .history_current_project()
                .map(|wi| self.conv.workspaces[wi].root_path.as_str()),
            HistoryProject::All => None,
            HistoryProject::Root(root) => Some(root),
        }
    }

    /// A click on chat `key` in History, or its Open: its worktree comes forward with the chat
    /// in front. An archived chat is unarchived and opens at the end of its worktree's active
    /// group; an active one's tab is focused.
    pub(crate) fn open_history_chat(&mut self, key: SessionKey) {
        let SessionKey {
            workspace_idx: wi,
            session_idx: si,
        } = key;
        if self
            .conv
            .workspaces
            .get(wi)
            .and_then(|ws| ws.sessions.get(si))
            .is_none()
        {
            return;
        }
        // Opens its tab at the end of the active group (`Place::Active`), or before the
        // worktree's tabs load, just takes it out of the archive.
        self.unarchive_chat(key);
        self.select_session_in_workspace(wi, si);
    }

    /// The chats History lists, newest first: every saved chat of the projects and work trees
    /// on the sidebar that passes the filters and the search.
    pub(crate) fn history_chats(&mut self) -> Vec<HistoryChat> {
        let query = self.history_query();
        let mut projects = self.history_projects();
        if let Some(root) = self.history_project_root() {
            projects.retain(|&wi| self.conv.workspaces[wi].root_path == root);
        }
        let today = chrono::Local::now().date_naive();
        let mut chats: Vec<HistoryChat> = Vec::new();
        for project in projects {
            for wi in std::iter::once(project).chain(self.sidebar_worktrees(project)) {
                for si in 0..self.conv.workspaces[wi].sessions.len() {
                    if !self.history_lists(wi, si)
                        || !self.history_period_has(wi, si, today)
                        || (!query.is_empty() && !self.chat_matches_query(wi, si, &query))
                    {
                        continue;
                    }
                    let ws = &self.conv.workspaces[wi];
                    let archived = ws.sessions[si]
                        .session_file
                        .as_ref()
                        .is_some_and(|file| ws.archived.contains(file));
                    chats.push(HistoryChat {
                        key: self.session_key(wi, si),
                        archived,
                    });
                }
            }
        }
        let modified = |chat: &HistoryChat| self.session_by_key(chat.key).modified;
        chats.sort_by_key(|chat| std::cmp::Reverse(modified(chat)));
        chats
    }

    /// Whether History lists chat `si` of workspace `wi` at all. A worker's chat is left out
    /// while it shows above its lead's composer, as is a blank chat never sent.
    fn history_lists(&self, wi: usize, si: usize) -> bool {
        let session = &self.conv.workspaces[wi].sessions[si];
        !self.hidden_worker_chat(session.session_file.as_deref())
            && !self.sidebar_hides_placeholder(wi, si)
    }

    /// Whether chat `si` of workspace `wi` changed within History's period, counted in days
    /// of the local calendar: Today is since midnight.
    fn history_period_has(&self, wi: usize, si: usize, today: chrono::NaiveDate) -> bool {
        let modified = self.conv.workspaces[wi].sessions[si].modified;
        let day = chrono::DateTime::<chrono::Local>::from(modified).date_naive();
        self.conv
            .history
            .days
            .is_none_or(|days| (today - day).num_days() < days)
    }

    /// History's search, trimmed and lowercased as matches are compared.
    pub(crate) fn history_query(&self) -> String {
        self.conv.history.query.trim().to_lowercase()
    }

    /// The excerpt around the search's first match in chat `key`'s messages, when it matched
    /// there rather than in its title.
    pub(crate) fn history_search_preview(&self, key: SessionKey) -> Option<&str> {
        let query = self.history_query();
        self.chat_query_preview(key.workspace_idx, key.session_idx, &query)
    }

    /// Whether a chat's title or loaded messages contain `query` (already lowercased). The
    /// answer is cached per chat until the query or the chat changes: lowercasing every
    /// message of every loaded chat on each frame made typing in the search box crawl once a
    /// long conversation was open.
    fn chat_matches_query(&mut self, wi: usize, si: usize, query: &str) -> bool {
        let session = &self.conv.workspaces[wi].sessions[si];
        let stamp = (
            session.messages.len(),
            session.messages.last().map_or(0, |m| {
                m.text.len()
                    + m.blocks
                        .iter()
                        .map(|b| match b {
                            crate::model::AssistantBlock::Answer(t)
                            | crate::model::AssistantBlock::Thinking(t) => t.len(),
                            crate::model::AssistantBlock::Tool { output, .. } => output.len(),
                        })
                        .sum::<usize>()
            }),
        );
        // Found in its file by the background search (chats not loaded yet included).
        if self.content_search_hit(wi, si, query).is_some() {
            return true;
        }
        if let Some(cached) = self.conv.history.search_cache.get(&(wi, si))
            && cached.query == query
            && cached.title == session.title
            && cached.stamp == stamp
        {
            return cached.hit;
        }
        // Loaded chats can have unsaved matches, or no file at all. Give them the same
        // preview as disk matches without scanning the transcript again each frame.
        let title_hit = session.title.to_lowercase().contains(query);
        let mut preview = None;
        if !title_hit {
            use crate::model::AssistantBlock;
            let excerpt = |text: &str| super::chat_search::excerpt(text, query);
            preview = session.messages.iter().find_map(|m| {
                excerpt(&m.text).or_else(|| {
                    m.blocks.iter().find_map(|b| match b {
                        AssistantBlock::Answer(t) | AssistantBlock::Thinking(t) => excerpt(t),
                        AssistantBlock::Tool { output, .. } => excerpt(output),
                    })
                })
            });
        }
        let hit = title_hit || preview.is_some();
        let title = session.title.clone();
        self.conv.history.search_cache.insert(
            (wi, si),
            SearchHit {
                query: query.to_owned(),
                title,
                stamp,
                hit,
                preview,
            },
        );
        hit
    }

    fn chat_query_preview(&self, wi: usize, si: usize, query: &str) -> Option<&str> {
        self.content_search_hit(wi, si, query).or_else(|| {
            let cached = self.conv.history.search_cache.get(&(wi, si))?;
            cached.preview.as_deref().filter(|_| cached.query == query)
        })
    }

    /// The History tab's body: the search field, the project and period filters, then the
    /// chats, newest first.
    pub(crate) fn render_history(&mut self, ui: &mut Ui) {
        ui.add_space(right_sidebar::CONTENT_GAP);
        self.render_history_search(ui);
        ui.add_space(right_sidebar::FIELD_GAP);
        self.render_history_filters(ui);
        ui.add_space(right_sidebar::LIST_GAP);
        let chats = self.history_chats();
        let query = self.history_query();
        if !query.is_empty() && !self.render_history_count(ui, &query, chats.len()) {
            return;
        }
        if chats.is_empty() {
            let filtered =
                self.history_project_root().is_some() || self.conv.history.days.is_some();
            let text = if filtered {
                "No chats match these filters"
            } else {
                "No chats yet"
            };
            ui.label(RichText::new(text).size(FS_SMALL).color(c_text_muted()));
            return;
        }
        let current = self.current_chat_key();
        let mut pick = None;
        ScrollArea::vertical()
            .id_salt("history_list")
            .auto_shrink([false, false])
            .scroll_bar_visibility(ScrollBarVisibility::VisibleWhenNeeded)
            .show_in_padding(ui, right_sidebar::PADDING, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for chat in chats {
                    let selected = current == Some(chat.key);
                    if let Some(picked) = self.render_history_row(ui, chat, &query, selected) {
                        pick = Some(picked);
                    }
                }
            });
        match pick {
            Some(Pick::Open(key)) => {
                // Opened from a search that matched what was said: show where.
                let found = !query.is_empty() && self.history_search_preview(key).is_some();
                // As typed: lowercase can be another text to the find ("İ").
                let typed = self.conv.history.query.trim().to_owned();
                self.open_history_chat(key);
                if found {
                    self.find_in_chat(ui.ctx(), &typed);
                }
            }
            Some(Pick::Export(key)) => self.export_chat_markdown(key),
            Some(Pick::Delete(key)) => self.request_confirm(ConfirmAction::DeleteSession {
                wi: key.workspace_idx,
                si: key.session_idx,
                remove_worktree: false,
            }),
            None => {}
        }
    }

    /// The search field. ⌘⇧E focuses it; Escape clears it.
    fn render_history_search(&mut self, ui: &mut Ui) {
        let field = crate::ui::chrome::sidebar_text_field(
            ui,
            &mut self.conv.history.query,
            "Search chats…",
        );
        if std::mem::take(&mut self.conv.history.focus_search) {
            field.request_focus();
        }
        if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.conv.history.query.clear();
            ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        }
    }

    /// The project picker and the period pills.
    fn render_history_filters(&mut self, ui: &mut Ui) {
        let projects: Vec<_> = self
            .history_projects()
            .into_iter()
            .map(|wi| {
                let root = self.conv.workspaces[wi].root_path.clone();
                (root, self.sidebar_project_label(wi))
            })
            .collect();
        let current = self.history_current_project().map_or_else(
            || "Current project".to_owned(),
            |wi| format!("Current project: {}", self.sidebar_project_label(wi)),
        );
        let selected = match &self.conv.history.project {
            HistoryProject::Current => current.clone(),
            HistoryProject::Root(picked) => projects
                .iter()
                .find(|(root, _)| root == picked)
                // Removed since it was picked.
                .map_or_else(
                    || workspace_sidebar_label(picked),
                    |(_, label)| label.clone(),
                ),
            HistoryProject::All => "All projects".into(),
        };
        let menu_w = ui.available_width().max(80.0);
        let picked = crate::ui::select_menu::SelectMenu::new("history_project", &selected)
            .framed(menu_w)
            .show(ui, || {
                let project = &self.conv.history.project;
                let mut opts = Vec::with_capacity(projects.len() + 2);
                opts.push(crate::ui::select_menu::SelectOption::new(
                    current.as_str(),
                    *project == HistoryProject::Current,
                ));
                opts.push(crate::ui::select_menu::SelectOption::new(
                    "All projects",
                    *project == HistoryProject::All,
                ));
                for (root, label) in &projects {
                    let is_sel = matches!(project, HistoryProject::Root(picked) if picked == root);
                    opts.push(crate::ui::select_menu::SelectOption::new(
                        label.as_str(),
                        is_sel,
                    ));
                }
                opts
            });
        if let Some(idx) = picked {
            self.conv.history.project = match idx {
                0 => HistoryProject::Current,
                1 => HistoryProject::All,
                _ => HistoryProject::Root(projects[idx - 2].0.clone()),
            };
        }
        ui.add_space(right_sidebar::FIELD_GAP);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
            for (days, label) in [
                (None, "All"),
                (Some(1), "Today"),
                (Some(7), "7d"),
                (Some(30), "30d"),
            ] {
                let active = self.conv.history.days == days;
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
                let resp = ui.add(btn).on_hover_cursor(egui::CursorIcon::PointingHand);
                crate::ui::chrome::keyboard_focus_ring(ui, &resp, CornerRadius::same(RADIUS_CHIP));
                if resp.clicked() {
                    self.conv.history.days = days;
                }
            }
        });
    }

    /// While searching: how many chats match, or that the chat files are still being read.
    /// False when there is nothing to list.
    fn render_history_count(&mut self, ui: &mut Ui, query: &str, count: usize) -> bool {
        let pending = self.content_search.pending(query);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let label = if pending {
                crate::theme::small_spinner(ui);
                "Searching messages…".to_string()
            } else {
                match count {
                    0 => "No chats found".to_string(),
                    1 => "1 chat found".to_string(),
                    n => format!("{n} chats found"),
                }
            };
            let nothing_found = count == 0 && !pending;
            let size = if nothing_found { FS_SMALL } else { FS_TINY };
            ui.label(RichText::new(label).size(size).color(c_text_muted()));
            if nothing_found && crate::ui::chrome::mini_button(ui, "Clear").clicked() {
                self.conv.history.query.clear();
                self.conv.history.focus_search = true;
            }
        });
        ui.add_space(right_sidebar::LIST_GAP);
        count > 0
    }

    /// One chat: its title and age, then where it lives and whether it is archived, then the
    /// search's excerpt when it matched in what was said. Rows off screen only take their room.
    fn render_history_row(
        &mut self,
        ui: &mut Ui,
        chat: HistoryChat,
        query: &str,
        selected: bool,
    ) -> Option<Pick> {
        const LINE_H: f32 = 18.0;
        const PAD: f32 = 4.0;
        let key = chat.key;
        let preview = self
            .chat_query_preview(key.workspace_idx, key.session_idx, query)
            .map(str::to_owned);
        let lines = if preview.is_some() { 3.0 } else { 2.0 };
        let size = egui::vec2(ui.available_width(), lines * LINE_H + 2.0 * PAD);
        if !ui.is_rect_visible(egui::Rect::from_min_size(ui.cursor().min, size)) {
            ui.add_space(size.y);
            return None;
        }
        let session = self.session_by_key(key);
        let title = sidebar_session_title_display(&session.title);
        let age = format_relative_time(session.modified);
        let place = self.history_place_label(key.workspace_idx);
        let exportable = self.chat_exportable(key);

        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, &title)
        });
        let hovered = ui.rect_contains_pointer(rect) || response.context_menu_opened();
        let radius = CornerRadius::same(RADIUS_ROW);
        if selected {
            ui.painter().rect_filled(rect, radius, c_row_active());
        } else if hovered {
            ui.painter().rect_filled(rect, radius, c_row_hover());
        }
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        crate::ui::chrome::keyboard_focus_ring(ui, &response, radius);

        let inner = rect.shrink2(egui::vec2(8.0, PAD));
        let line = |n: f32| {
            egui::Rect::from_min_size(
                inner.min + egui::vec2(0.0, n * LINE_H),
                egui::vec2(inner.width(), LINE_H),
            )
        };
        // The title and the excerpt are painted: the row itself is their accessible label.
        let painter = ui.painter().clone();
        let paint = |job: egui::text::LayoutJob, rect: egui::Rect, width: f32| {
            let mut job = job;
            job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
            let galley = painter.layout_job(job);
            let pos = egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.0);
            painter.galley(pos, galley, c_text_muted());
        };
        let age = painter.layout_no_wrap(age, FontId::proportional(FS_TINY), c_text_faint());
        let first = line(0.0);
        painter.galley(
            egui::pos2(
                first.right() - age.size().x,
                first.center().y - age.size().y / 2.0,
            ),
            age.clone(),
            c_text_faint(),
        );
        let color = if selected {
            c_text_strong()
        } else {
            c_text_muted()
        };
        let font = FontId::proportional(FS_SMALL);
        let title_job = search_highlight_job(&title, query, font, color);
        paint(title_job, first, first.width() - age.size().x - 8.0);
        ui.scope_builder(egui::UiBuilder::new().max_rect(line(1.0)), |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if chat.archived {
                    ui.label(
                        RichText::new("Archived")
                            .size(FS_TINY)
                            .color(c_text_faint()),
                    )
                    .on_hover_text("Closed: opening it brings it back as a tab");
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(place).size(FS_TINY).color(c_text_faint()))
                            .truncate(),
                    );
                });
            });
        });
        let response = match &preview {
            Some(excerpt) => {
                let font = FontId::proportional(FS_TINY);
                let job = search_highlight_job(excerpt, query, font, c_text_muted());
                paint(job, line(2.0), inner.width());
                response.on_hover_text(excerpt)
            }
            None => response,
        };

        let mut pick = response.clicked().then_some(Pick::Open(key));
        crate::ui::chrome::context_menu(&response, |ui| {
            if ui.button("Open").clicked() {
                pick = Some(Pick::Open(key));
                ui.close();
            }
            let export = ui
                .add_enabled(exportable, egui::Button::new("Export as Markdown…"))
                .on_disabled_hover_text("Open the chat first: it is on another computer");
            if export.clicked() {
                pick = Some(Pick::Export(key));
                ui.close();
            }
            ui.separator();
            // Deleting a running chat stops it first.
            if ui
                .button(RichText::new("Delete chat…").color(c_danger()))
                .clicked()
            {
                pick = Some(Pick::Delete(key));
                ui.close();
            }
        });
        pick
    }

    /// Where a chat of workspace `wi` lives: its project, and the work tree's branch.
    fn history_place_label(&self, wi: usize) -> String {
        let project = self.sidebar_project_label(self.sidebar_top_project(wi));
        match &self.conv.workspaces[wi].worktree {
            Some(info) => format!("{project} · {}", info.branch),
            None => project,
        }
    }
}

/// What a History row asked for this frame; carried out once the list is drawn, since it can
/// move rows.
enum Pick {
    Open(SessionKey),
    Export(SessionKey),
    Delete(SessionKey),
}

/// Byte range of the first case-insensitive occurrence of `needle` in `haystack`, on char
/// boundaries of `haystack` (lowercasing can change byte lengths, so no index arithmetic on a
/// lowercased copy).
fn find_ignore_case(haystack: &str, needle: &str) -> Option<std::ops::Range<usize>> {
    if needle.is_empty() {
        return None;
    }
    let lower = |c: char| c.to_lowercase();
    haystack.char_indices().find_map(|(start, _)| {
        let mut rest = haystack[start..].char_indices();
        let mut end = start;
        let mut wanted = needle.chars().flat_map(lower);
        let mut pending = None::<char>;
        loop {
            let next_wanted = pending.take().or_else(|| wanted.next());
            let Some(w) = next_wanted else {
                return Some(start..end);
            };
            let (offset, c) = rest.next()?;
            let mut got = lower(c);
            if got.next() != Some(w) {
                return None;
            }
            // Multi-char lowercase forms must match the following needle chars too.
            for g in got {
                if wanted.next() != Some(g) {
                    return None;
                }
            }
            end = start + offset + c.len_utf8();
        }
    })
}

/// `text` laid out in `font`/`color`, with every case-insensitive match of `query` marked like
/// the project search marks its hits.
fn search_highlight_job(
    text: &str,
    query: &str,
    font: FontId,
    color: Color32,
) -> egui::text::LayoutJob {
    let plain = egui::text::TextFormat::simple(font.clone(), color);
    let mut marked = egui::text::TextFormat::simple(font, c_text_strong());
    marked.background = crate::theme::blend_color(c_bg_sidebar(), c_warning_fg(), 0.38);
    let mut job = egui::text::LayoutJob::default();
    let mut rest = 0;
    while let Some(hit) = find_ignore_case(&text[rest..], query) {
        let (start, end) = (rest + hit.start, rest + hit.end);
        if end == start {
            break;
        }
        job.append(&text[rest..start], 0.0, plain.clone());
        job.append(&text[start..end], 0.0, marked.clone());
        rest = end;
    }
    job.append(&text[rest..], 0.0, plain);
    job
}

#[cfg(test)]
mod search_highlight_tests {
    use super::find_ignore_case;

    #[test]
    fn finds_case_insensitive_ranges_on_original_boundaries() {
        assert_eq!(find_ignore_case("Add CSV export", "csv"), Some(4..7));
        assert_eq!(find_ignore_case("Ștergere ȘIR", "șir"), Some(10..14));
        assert_eq!(find_ignore_case("abc", "abcd"), None);
        assert_eq!(find_ignore_case("abc", ""), None);
        assert_eq!(find_ignore_case("xx İstanbul", "i̇st"), Some(3..7));
    }
}

#[cfg(test)]
mod tests;
