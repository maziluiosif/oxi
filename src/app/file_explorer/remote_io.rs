//! Opening and saving files of a remote workspace off the UI thread: each takes one or two
//! round trips to the host, which on a slow link would freeze the window for seconds.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::SystemTime;

use eframe::egui;

use super::super::OxiApp;
use super::super::layout::{TabId, TabKey};
use super::documents::{LoadedDocument, load_document};

enum Done {
    Opened {
        path: PathBuf,
        reveal: bool,
        result: Result<LoadedDocument, String>,
    },
    Saved {
        path: PathBuf,
        written: String,
        outcome: SaveOutcome,
    },
}

enum SaveOutcome {
    Written(std::io::Result<Option<SystemTime>>),
    /// The disk no longer held what the tab last saved, so nothing was written.
    DiskChanged(std::io::Result<Vec<u8>>),
}

/// A file being read.
struct Opening {
    path: PathBuf,
    /// Whether to show it then: a tab's own file only loads.
    show: bool,
    /// The chat tab whose link asked for it last.
    from: Option<TabId>,
}

/// Remote opens and saves in flight.
pub(crate) struct RemoteIo {
    tx: mpsc::Sender<Done>,
    rx: mpsc::Receiver<Done>,
    opening: Vec<Opening>,
    /// Paths being saved, and whether Save was pressed again meanwhile.
    saving: Vec<(PathBuf, bool)>,
    ctx: Option<egui::Context>,
}

impl Default for RemoteIo {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            tx,
            rx,
            opening: Vec::new(),
            saving: Vec::new(),
            ctx: None,
        }
    }
}

impl RemoteIo {
    pub(crate) fn is_saving(&self, path: &std::path::Path) -> bool {
        self.saving.iter().any(|(p, _)| p == path)
    }

    /// Reads `path` and shows it, as a link of the chat tab `from` if there is one.
    pub(super) fn open(&mut self, path: PathBuf, reveal: bool, from: Option<TabId>) {
        let show = true;
        self.read(Opening { path, show, from }, reveal);
    }

    /// Reads `path` for the tab that has it, which stays where it is.
    pub(super) fn load_for_tab(&mut self, path: PathBuf) {
        let (show, from) = (false, None);
        self.read(Opening { path, show, from }, false);
    }

    fn read(&mut self, asked: Opening, reveal: bool) {
        if let Some(opening) = self.opening.iter_mut().find(|o| o.path == asked.path) {
            if asked.show {
                *opening = asked;
            }
            return;
        }
        let path = asked.path.clone();
        self.opening.push(asked);
        let job_path = path.clone();
        if !self.spawn(move || {
            let path = job_path;
            let result = load_document(&path);
            Done::Opened {
                path,
                reveal,
                result,
            }
        }) {
            self.opening.retain(|o| o.path != path);
        }
    }

    /// Write `content` unless the disk no longer holds `expected` (`None`: overwrite).
    pub(super) fn save(&mut self, path: PathBuf, expected: Option<String>, content: String) {
        if let Some((_, again)) = self.saving.iter_mut().find(|(p, _)| *p == path) {
            *again = true;
            return;
        }
        self.saving.push((path.clone(), false));
        let job_path = path.clone();
        if !self.spawn(move || {
            let path = job_path;
            let disk = expected.map(|expected| (crate::vfs::read(&path), expected));
            let outcome = match disk {
                Some((Ok(bytes), expected)) if bytes == expected.as_bytes() => None,
                Some((disk, _)) => Some(SaveOutcome::DiskChanged(disk)),
                None => None,
            }
            .unwrap_or_else(|| {
                SaveOutcome::Written(
                    crate::vfs::write(&path, content.as_bytes())
                        .map(|()| crate::vfs::modified(&path)),
                )
            });
            Done::Saved {
                path,
                written: content,
                outcome,
            }
        }) {
            self.saving.retain(|(p, _)| *p != path);
        }
    }

    /// Whether the worker started.
    fn spawn(&self, job: impl FnOnce() -> Done + Send + 'static) -> bool {
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::Builder::new()
            .name("oxi-remote-io".into())
            .spawn(move || {
                let _ = tx.send(job());
                if let Some(ctx) = ctx {
                    ctx.request_repaint();
                }
            })
            .is_ok()
    }
}

impl OxiApp {
    /// Apply remote opens and saves that finished since the last frame.
    pub(crate) fn poll_remote_io(&mut self, ctx: &egui::Context) {
        let io = &mut self.conv.editor.remote_io;
        if io.ctx.is_none() {
            io.ctx = Some(ctx.clone());
        }
        while let Ok(done) = self.conv.editor.remote_io.rx.try_recv() {
            match done {
                Done::Opened {
                    path,
                    reveal,
                    result,
                } => {
                    let opening = &mut self.conv.editor.remote_io.opening;
                    let asked = opening.iter().position(|o| o.path == path);
                    let asked = asked.map(|at| opening.remove(at));
                    if asked.as_ref().is_none_or(|asked| asked.show) {
                        let from = asked.and_then(|asked| asked.from);
                        self.routed_from(from, |app| app.finish_remote_open(path, reveal, result));
                    } else {
                        self.finish_tab_load(path, result);
                    }
                }
                Done::Saved {
                    path,
                    written,
                    outcome,
                } => {
                    let io = &mut self.conv.editor.remote_io;
                    let again = io
                        .saving
                        .iter()
                        .position(|(p, _)| *p == path)
                        .is_some_and(|at| io.saving.remove(at).1);
                    self.finish_remote_save(path, written, outcome, again);
                }
            }
        }
    }

    pub(super) fn finish_remote_open(
        &mut self,
        path: PathBuf,
        reveal: bool,
        result: Result<super::documents::LoadedDocument, String>,
    ) {
        // The user went to a worktree without tabs meanwhile: nowhere to show it.
        if self.active_layout().is_none() {
            self.cancel_preview_open();
            self.forget_pending_search_hit();
            return;
        }
        if let Some(index) = self
            .conv
            .editor
            .documents
            .iter()
            .position(|d| d.path == path)
        {
            self.show_document(index);
            return;
        }
        match result {
            Ok(loaded) => self.push_loaded_document(path, loaded, reveal),
            Err(error) => {
                // A tab waiting for it shows the error instead of asking again every frame.
                self.conv.editor.file_tabs.failed(path);
                self.conv.editor.error = Some(error);
            }
        }
    }

    /// The file of a tab arrived. Another worktree can be shown by now, or the tab closed.
    pub(super) fn finish_tab_load(
        &mut self,
        path: PathBuf,
        result: Result<super::documents::LoadedDocument, String>,
    ) {
        let key = TabKey::File(path.clone());
        let wanted = self
            .active_layout()
            .is_some_and(|layout| layout.find(&key).is_some());
        if !wanted || self.document_of_tab(&key).is_some() {
            return;
        }
        match result {
            Ok(loaded) => {
                self.insert_loaded_document(path, loaded);
                self.tab_loaded(&key, None);
                self.refollow_file_tabs();
            }
            Err(error) => {
                self.conv.editor.file_tabs.failed(path);
                self.tab_loaded(&key, Some(error));
            }
        }
    }

    fn finish_remote_save(
        &mut self,
        path: PathBuf,
        written: String,
        outcome: SaveOutcome,
        again: bool,
    ) {
        // A tab closed meanwhile: what was written stays written.
        let Some(index) = self
            .conv
            .editor
            .documents
            .iter()
            .position(|d| d.path == path && d.media.is_none())
        else {
            return;
        };
        let document = &mut self.conv.editor.documents[index];
        let error = match outcome {
            SaveOutcome::Written(Ok(modified)) => {
                document.mark_saved(written, modified);
                self.conv.editor.error = None;
                if let Some(tx) = &self.conv.git_ui.tx {
                    let _ = tx.send(crate::git::GitOp::Refresh);
                }
                if !(again && document.is_dirty()) {
                    return;
                }
                None
            }
            SaveOutcome::Written(Err(error)) => Some(format!("Could not save file: {error}")),
            SaveOutcome::DiskChanged(disk) => document.take_in_disk_before_save(disk).err(),
        };
        if let Some(error) = error {
            if document.externally_modified {
                self.conv.editor.prompt = Some(super::super::state::EditorPrompt::Overwrite {
                    path,
                    close_after: false,
                });
            }
            self.conv.editor.error = Some(error);
            return;
        }
        // Merged with the disk's new text, or edited again while saving: save what it is now.
        let expected = Some(document.saved_content.clone());
        let content = document.content.clone();
        self.conv.editor.remote_io.save(path, expected, content);
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::app::add_to_chat::tests::{Folder, app};
    use crate::app::layout::GroupId;

    /// Chat One, which has the focus, beside chat Two. Opens `a.rs` as if it were on a remote
    /// host, on a click in One (`linked`) or from elsewhere. Returns One's group, Two's and the
    /// file's.
    fn open_beside_two(linked: bool) -> [GroupId; 3] {
        let folder = Folder::new();
        let mut app = app(&folder);
        app.open_chat_beside(app.session_key(0, 1));
        let path = folder.0.join("a.rs");
        let open = |app: &mut OxiApp| {
            let from = app.route_source();
            let io = &mut app.conv.editor.remote_io;
            io.open(path.clone(), false, from);
        };
        if linked {
            app.routed_from_chat(open);
        } else {
            open(&mut app);
        }
        let key = TabKey::File(path.clone());
        let deadline = Instant::now() + Duration::from_secs(10);
        let file = loop {
            app.poll_remote_io(&egui::Context::default());
            if let Some(tab) = app.active_layout().unwrap().find(&key) {
                break tab;
            }
            assert!(Instant::now() < deadline, "the file never came");
            std::thread::sleep(Duration::from_millis(5));
        };
        let [one, two] = [0, 1].map(|si| app.chat_tab_of(0, si).unwrap());
        let layout = app.active_layout().unwrap();
        [one, two, file].map(|tab| layout.group_of(tab).unwrap())
    }

    #[test]
    fn a_file_a_chat_links_to_opens_beside_the_chat_when_it_arrives() {
        let [_, two, file] = open_beside_two(true);
        assert_eq!(file, two);

        let [one, _, file] = open_beside_two(false);
        assert_eq!(file, one, "any other opens in the focused group");
    }
}
