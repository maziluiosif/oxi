//! Files the user attaches to a prompt, from the composer's attach button or dropped on the
//! window. Add to Chat (`add_to_chat`) follows the same rules.
//!
//! - Images go along as images (the model sees them when it supports vision). Non-web formats
//!   like BMP, TIFF, ICO, or HEIC/HEIF (on macOS) are converted to PNG automatically.
//! - Documents (PDF, Word, Excel, PowerPoint, OpenDocument, RTF, EPUB) go along as their
//!   extracted text.
//! - Other text files inside the workspace become an `@path` mention, which the agent resolves
//!   itself; outside it (or in an SSH workspace, where local paths mean nothing) their text is
//!   attached.
//! - Dropped on a chat's pane, on its composer or its transcript, files go to that chat, which
//!   becomes the current one.
//! - Dropped directly onto an open editor pane (and not the composer), workspace files and
//!   previewable documents/media open in a tab instead.
//!
//! Sizes are checked before anything is read, so a stray video never stalls the UI thread.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use eframe::egui::{self, CornerRadius};

use crate::model::UserAttachment;
use crate::theme::{
    FS_SMALL, MAX_IMAGE_ATTACHMENT_BYTES, MAX_PENDING_IMAGES, MAX_TEXT_ATTACHMENT_BYTES,
    RADIUS_PANEL, c_accent, c_bg_elevated, c_text_strong,
};

use super::add_to_chat::{ChatContent, ChatText};
use super::layout::GroupId;
use super::{OxiApp, SessionKey};

/// Documents read for their text up to this size.
const MAX_DOCUMENT_BYTES: u64 = 50 * 1024 * 1024;
/// Extracted document text kept per attachment.
const MAX_DOCUMENT_CHARS: usize = 200_000;

const DOCUMENT_EXTENSIONS: &[&str] = &[
    "pdf", "docx", "docm", "dotx", "doc", "pptx", "pptm", "xlsx", "xlsm", "odt", "odp", "ods",
    "rtf", "epub",
];

fn image_mime(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "tif" | "tiff" => "image/tiff",
        "heic" | "heif" => "image/heic",
        _ => return None,
    })
}

fn is_document(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| DOCUMENT_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Whether text of `len` bytes can be attached; `Err` says why not, calling it `name`.
pub(super) fn check_text_size(name: &str, len: u64) -> Result<(), String> {
    if len > MAX_TEXT_ATTACHMENT_BYTES as u64 {
        return Err(too_large_as_text(name));
    }
    Ok(())
}

pub(super) fn too_large_as_text(name: &str) -> String {
    format!(
        "{name} is too large to attach as text (up to {} KB).",
        MAX_TEXT_ATTACHMENT_BYTES / 1024
    )
}

/// What became of one file.
pub(super) enum Outcome {
    Attached,
    Mentioned,
    Opened,
    Refused(String),
}

impl OxiApp {
    /// The composer's attach button: any files, several at once.
    pub(crate) fn pick_attachments(&mut self) {
        let Some(paths) = rfd::FileDialog::new()
            .set_directory(self.active_workspace().root_path.trim())
            .pick_files()
        else {
            return;
        };
        self.attach_paths(paths, false);
    }

    /// Files dropped on the window this frame (from the macOS native DnD bridge or `egui`'s
    /// cross-platform `dropped_files`).
    pub(crate) fn consume_dropped_files(&mut self, ctx: &egui::Context) {
        #[cfg(target_os = "macos")]
        let handled_native = {
            let native_drops = super::macos_dnd::take_drops();
            if native_drops.is_empty() {
                false
            } else {
                let zoom = ctx.zoom_factor().max(0.1);
                for drop in native_drops {
                    let drop_pos = egui::pos2(drop.window_pos.x / zoom, drop.window_pos.y / zoom);
                    let mut raw_attached = false;
                    let mut refused = Vec::new();
                    self.focus_chat_at(Some(drop_pos));
                    for (name, bytes) in drop.raw_images {
                        match self.attach_image_bytes(&name, bytes) {
                            Outcome::Attached => raw_attached = true,
                            Outcome::Refused(why) => refused.push(why),
                            _ => {}
                        }
                    }
                    if raw_attached {
                        self.conv.composers.focus_next_frame = true;
                        if refused.is_empty() {
                            self.current_composer_mut().notice = None;
                        }
                    }
                    if !refused.is_empty() {
                        self.notify_composer(refused.join(" "));
                    }
                    if !drop.paths.is_empty() {
                        self.drop_paths(ctx, drop.paths, Some(drop_pos));
                    }
                }
                true
            }
        };
        #[cfg(not(target_os = "macos"))]
        let handled_native = false;

        let dropped: Vec<egui::DroppedFile> = ctx.input(|i| i.raw.dropped_files.clone());
        if dropped.is_empty() || handled_native {
            return;
        }
        let pointer_pos = ctx.input(|i| i.pointer.hover_pos().or(i.pointer.latest_pos()));
        self.focus_chat_at(pointer_pos);
        let mut paths = Vec::new();
        let mut raw_attached = false;
        for file in dropped {
            match (file.path, file.bytes) {
                (Some(path), _) => paths.push(path),
                // Web drops carry bytes only: attach them if they are an image.
                (None, Some(bytes)) => match self.attach_image_bytes(&file.name, bytes.to_vec()) {
                    Outcome::Attached => raw_attached = true,
                    Outcome::Refused(why) => self.notify_composer(why),
                    _ => {}
                },
                (None, None) => {}
            }
        }
        if raw_attached {
            self.conv.composers.focus_next_frame = true;
            self.current_composer_mut().notice = None;
        }
        if !paths.is_empty() {
            self.drop_paths(ctx, paths, pointer_pos);
        }
    }

    /// The chat whose pane is at `pos`, which takes what is dropped there.
    fn drop_chat(&self, pos: Option<egui::Pos2>) -> Option<SessionKey> {
        let pos = pos.filter(|_| !self.conv.settings_page.open)?;
        self.chat_at(pos)
    }

    fn focus_chat_at(&mut self, pos: Option<egui::Pos2>) {
        if let Some(chat) = self.drop_chat(pos) {
            self.focus_chat(chat);
        }
    }

    /// Files dropped at `pos`: an editor there opens them in its group, else they go to the
    /// current chat, which is the one there if there is one ([`Self::focus_chat_at`]).
    fn drop_paths(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>, pos: Option<egui::Pos2>) {
        let into_editor = self.drop_targets_editor(ctx, pos);
        if into_editor && let Some((group, _)) = self.editor_at(ctx, pos) {
            self.focus_group(group);
        }
        self.attach_paths(paths, into_editor);
    }

    /// Paint a clear drop-target highlight over the composer (or editor pane) while dragging files
    /// over Oxi's window.
    pub(crate) fn render_drag_drop_overlay(&self, ctx: &egui::Context) {
        if self.conv.settings_page.open {
            return;
        }
        let hover = self.active_drag_hover(ctx);
        let Some((pos, count)) = hover else {
            return;
        };
        let into_editor = self.drop_targets_editor(ctx, pos);
        let target_rect = if into_editor {
            self.editor_at(ctx, pos).map(|(_, rect)| rect)
        } else {
            let chat = self.drop_chat(pos).unwrap_or(self.active_session_key());
            self.composer(chat).last_card_rect
        };
        let Some(rect) = target_rect else {
            return;
        };

        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("oxi_drag_drop_overlay"),
        ));
        let accent = c_accent();
        let tint = egui::Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 26);
        let radius = if into_editor {
            CornerRadius::same(6)
        } else {
            CornerRadius::same(RADIUS_PANEL)
        };
        painter.rect_filled(rect, radius, tint);
        painter.rect_stroke(
            rect,
            radius,
            egui::Stroke::new(2.0, accent),
            egui::StrokeKind::Inside,
        );

        let label = if into_editor {
            if count > 1 {
                format!("Drop {count} files to open in Oxi")
            } else {
                "Drop to open in Oxi".to_string()
            }
        } else if count > 1 {
            format!("Drop {count} files to attach")
        } else {
            "Drop to attach to message".to_string()
        };
        let galley =
            painter.layout_no_wrap(label, egui::FontId::proportional(FS_SMALL), c_text_strong());
        let pill_size = galley.size() + egui::vec2(24.0, 12.0);
        let pill_rect = egui::Rect::from_center_size(rect.center(), pill_size);
        painter.rect_filled(pill_rect, CornerRadius::same(14), c_bg_elevated());
        painter.rect_stroke(
            pill_rect,
            CornerRadius::same(14),
            egui::Stroke::new(1.2, accent),
            egui::StrokeKind::Inside,
        );
        painter.galley(
            pill_rect.center() - galley.size() * 0.5,
            galley,
            c_text_strong(),
        );
    }

    fn active_drag_hover(&self, ctx: &egui::Context) -> Option<(Option<egui::Pos2>, usize)> {
        #[cfg(target_os = "macos")]
        if let Some(hover) = super::macos_dnd::current_hover() {
            let zoom = ctx.zoom_factor().max(0.1);
            let pos = egui::pos2(hover.window_pos.x / zoom, hover.window_pos.y / zoom);
            return Some((Some(pos), hover.item_count.max(1)));
        }
        let count = ctx.input(|i| i.raw.hovered_files.len());
        if count > 0 {
            let pos = ctx.input(|i| i.pointer.hover_pos().or(i.pointer.latest_pos()));
            return Some((pos, count));
        }
        None
    }

    /// The editor on screen at `pos` and its group; without a position, the one commands act on.
    /// Not one showing Git's patch or a file that did not open.
    fn editor_at(
        &self,
        ctx: &egui::Context,
        pos: Option<egui::Pos2>,
    ) -> Option<(GroupId, egui::Rect)> {
        let frame_nr = ctx.cumulative_frame_nr();
        self.conv
            .editor
            .drawn_editors(frame_nr)
            .filter(|(group, _)| {
                let pane = self.editor_pane(*group);
                pane.is_some_and(|pane| pane.document.is_some())
            })
            .find(|(_, rect)| pos.is_none_or(|pos| rect.contains(pos)))
    }

    /// True only when the drop explicitly lands on a visible editor pane (and not the composer).
    fn drop_targets_editor(&self, ctx: &egui::Context, drop_pos: Option<egui::Pos2>) -> bool {
        if self.drop_chat(drop_pos).is_some() {
            return false;
        }
        let composer_rect = self.current_composer().last_card_rect;
        match drop_pos {
            Some(pos) => {
                // Dropping over the composer ALWAYS attaches to the prompt, even in split view.
                if composer_rect.is_some_and(|r| r.expand(12.0).contains(pos)) {
                    return false;
                }
                self.editor_at(ctx, Some(pos)).is_some()
            }
            // Without coordinates (some Windows/Linux drags), only open in the editor when the
            // composer is not visible on screen (fullscreen editor, not split with chat).
            None => composer_rect.is_none() && self.conv.editor.active.is_some(),
        }
    }

    fn attach_paths(&mut self, paths: Vec<PathBuf>, into_editor: bool) {
        let mut refused = Vec::new();
        let mut any_attached = false;
        for path in paths {
            match self.attach_path(&path, into_editor) {
                Outcome::Refused(why) => refused.push(why),
                Outcome::Opened => {}
                Outcome::Attached | Outcome::Mentioned => any_attached = true,
            }
        }
        if any_attached {
            self.conv.composers.focus_next_frame = true;
            if refused.is_empty() {
                self.current_composer_mut().notice = None;
            }
        }
        if !refused.is_empty() {
            self.notify_composer(refused.join(" "));
        }
    }

    fn attach_path(&mut self, path: &Path, into_editor: bool) -> Outcome {
        if self.no_project_open() {
            return Outcome::Refused("Open a folder to attach files.".into());
        }
        // Dropping onto an open editor pane opens viewable files directly in an Oxi tab.
        if into_editor
            && let Ok(meta) = std::fs::metadata(path)
            && !meta.is_dir()
        {
            if self.path_in_worktree(path).is_some() {
                self.open_editor_file(path.to_path_buf());
                return Outcome::Opened;
            }
            if super::file_explorer::MediaKind::from_path(path).is_some()
                || (meta.len() <= MAX_TEXT_ATTACHMENT_BYTES as u64 * 4 && looks_like_text(path))
            {
                self.open_external_preview_file(path.to_path_buf(), None);
                return Outcome::Opened;
            }
        }
        match self.path_content(path) {
            Ok(content) => self.attach_content(content),
            Err(why) => Outcome::Refused(why),
        }
    }

    /// Adds `content` to the composer, after what it has.
    pub(super) fn attach_content(&mut self, content: ChatContent) -> Outcome {
        match content {
            ChatContent::Text(text) => self.attach_text(text),
            ChatContent::Image { name, bytes, about } => {
                let outcome = self.attach_image_bytes(&name, bytes);
                if matches!(outcome, Outcome::Refused(_)) {
                    return outcome;
                }
                if let Some(about) = about {
                    self.attach_text(about);
                }
            }
            ChatContent::Path(path) => {
                self.insert_mention(&path);
                return Outcome::Mentioned;
            }
        }
        Outcome::Attached
    }

    fn attach_text(&mut self, ChatText { name, text }: ChatText) {
        self.current_composer_mut()
            .pending_texts
            .push(UserAttachment::Text { name, text });
    }

    /// `path` from the active worktree's root, with `/` separators; empty for the root itself.
    /// `None` outside it, and for a local path in an SSH worktree, where it means nothing.
    fn path_in_worktree(&self, path: &Path) -> Option<String> {
        let root = Path::new(self.active_workspace().root_path.trim());
        if crate::vfs::is_remote(path) != crate::vfs::is_remote(root) {
            return None;
        }
        let path = crate::vfs::canonicalize(path).ok()?;
        let root = crate::vfs::canonicalize(root).ok()?;
        let relative = path.strip_prefix(root).ok()?;
        Some(relative.to_string_lossy().replace('\\', "/"))
    }

    /// What a chat gets for the file or folder at `path`, as it is now: a mention where one
    /// works, else the image or text in it. `Err` says why it can't be attached. The limits of
    /// a message are the chat's and are checked by [`OxiApp::attach_content`].
    pub(super) fn path_content(&self, path: &Path) -> Result<ChatContent, String> {
        let name = file_name(path);
        let relative = self.path_in_worktree(path).filter(|rel| !rel.is_empty());
        let spaced = relative.as_ref().is_some_and(|rel| rel.contains(' '));
        let mention = relative.filter(|_| !spaced);
        // A server's file: nothing on this disk says what it is.
        if crate::vfs::is_remote(path) {
            return match mention {
                Some(rel) => Ok(ChatContent::Path(rel)),
                None if spaced => Err(format!(
                    "{name} has a space in its path, so it can't be mentioned; only an open file can be added as text."
                )),
                None => Err(format!("{name} is outside this project.")),
            };
        }
        let Ok(meta) = std::fs::metadata(path) else {
            return Err(format!("Can't read {name}."));
        };

        if meta.is_dir() {
            return match mention {
                Some(rel) => Ok(ChatContent::Path(rel)),
                None if spaced => Err(format!(
                    "{name} has a space in its path, so it can't be mentioned; attach its files instead."
                )),
                None => Err(format!(
                    "{name} is a folder outside this project; attach its files instead."
                )),
            };
        }

        if image_mime(path).is_some() {
            if meta.len() > MAX_IMAGE_ATTACHMENT_BYTES as u64 {
                return Err(format!(
                    "{name} is too large (images up to {} MB).",
                    MAX_IMAGE_ATTACHMENT_BYTES / (1024 * 1024)
                ));
            }
            return match std::fs::read(path) {
                Ok(bytes) => Ok(ChatContent::Image {
                    name,
                    bytes,
                    about: None,
                }),
                Err(e) => Err(format!("Can't read {name}: {e}.")),
            };
        }

        if is_document(path) {
            if meta.len() > MAX_DOCUMENT_BYTES {
                return Err(format!("{name} is too large to read."));
            }
            let text = std::fs::read(path)
                .ok()
                .and_then(|bytes| crate::documents::extract_text(&name, &bytes));
            return match text {
                Some(text) => {
                    let text = if text.chars().count() > MAX_DOCUMENT_CHARS {
                        let cut: String = text.chars().take(MAX_DOCUMENT_CHARS).collect();
                        format!("{cut}\n\n[… the rest of {name} was cut]")
                    } else {
                        text
                    };
                    Ok(ChatContent::Text(ChatText { name, text }))
                }
                None => Err(format!(
                    "No text found in {name} (a scanned PDF needs OCR first)."
                )),
            };
        }

        // Anything else must be text to be of use.
        if let Some(rel) = mention
            && looks_like_text(path)
        {
            return Ok(ChatContent::Path(rel));
        }
        check_text_size(&name, meta.len())?;
        match std::fs::read(path).map(String::from_utf8) {
            Ok(Ok(text)) => {
                let lang = path.extension().and_then(|e| e.to_str()).unwrap_or("");
                ChatText::fenced(name, lang, &text).map(ChatContent::Text)
            }
            Ok(Err(_)) => Err(format!(
                "{name} isn't text, an image or a document, so it can't be attached."
            )),
            Err(e) => Err(format!("Can't read {name}: {e}.")),
        }
    }

    /// Attaches an image to the composer, within the limits of a message. `name` is what a
    /// refusal calls it.
    pub(super) fn attach_image_bytes(&mut self, name: &str, bytes: Vec<u8>) -> Outcome {
        if self.no_project_open() {
            return Outcome::Refused("Open a folder to attach files.".into());
        }
        if self.current_composer().pending_images.len() >= MAX_PENDING_IMAGES {
            return Outcome::Refused(format!("At most {MAX_PENDING_IMAGES} images per message."));
        }
        if bytes.len() > MAX_IMAGE_ATTACHMENT_BYTES {
            return Outcome::Refused(format!(
                "{name} is too large (images up to {} MB).",
                MAX_IMAGE_ATTACHMENT_BYTES / (1024 * 1024)
            ));
        }
        let (mime, final_bytes) = match image::guess_format(&bytes) {
            Ok(image::ImageFormat::Png) => ("image/png", bytes),
            Ok(image::ImageFormat::Jpeg) => ("image/jpeg", bytes),
            Ok(image::ImageFormat::Gif) => ("image/gif", bytes),
            Ok(image::ImageFormat::WebP) => ("image/webp", bytes),
            Ok(_) => {
                // Convert BMP/ICO/etc. into PNG so every vision-capable model accepts it.
                let Some(png) = transcode_to_png(&bytes) else {
                    return Outcome::Refused(format!(
                        "{name}: only PNG, JPEG, GIF or WebP images can be attached."
                    ));
                };
                if png.len() > MAX_IMAGE_ATTACHMENT_BYTES {
                    return Outcome::Refused(format!(
                        "{name} is too large (images up to {} MB).",
                        MAX_IMAGE_ATTACHMENT_BYTES / (1024 * 1024)
                    ));
                }
                ("image/png", png)
            }
            Err(_) => {
                // On macOS, decode HEIC/HEIF/TIFF via AppKit NSImage -> PNG.
                #[cfg(target_os = "macos")]
                let converted = super::macos_dnd::decode_image_to_png(&bytes);
                #[cfg(not(target_os = "macos"))]
                let converted: Option<Vec<u8>> = None;

                let Some(png) = converted else {
                    return Outcome::Refused(format!(
                        "{name}: only PNG, JPEG, GIF or WebP images can be attached."
                    ));
                };
                if png.len() > MAX_IMAGE_ATTACHMENT_BYTES {
                    return Outcome::Refused(format!(
                        "{name} is too large (images up to {} MB).",
                        MAX_IMAGE_ATTACHMENT_BYTES / (1024 * 1024)
                    ));
                }
                ("image/png", png)
            }
        };
        self.current_composer_mut()
            .pending_images
            .push((mime.to_string(), final_bytes));
        Outcome::Attached
    }

    /// Put `@rel ` into the draft (with a space before it when needed).
    pub(super) fn insert_mention(&mut self, rel: &str) {
        let mention = format!("@{rel}");
        let input = &mut self.current_composer_mut().input;
        if input.split_whitespace().any(|w| w == mention) {
            return;
        }
        if !input.is_empty() && !input.ends_with(char::is_whitespace) {
            input.push(' ');
        }
        input.push_str(&mention);
        input.push(' ');
    }
}

fn transcode_to_png(bytes: &[u8]) -> Option<Vec<u8>> {
    let img = image::load_from_memory(bytes).ok()?;
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// A quick sniff: the first few KB hold no NUL byte and are valid UTF-8 (allowing a char cut
/// at the end).
fn looks_like_text(path: &Path) -> bool {
    use std::io::Read;
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let mut head = Vec::new();
    if file.take(8192).read_to_end(&mut head).is_err() {
        return false;
    }
    if head.contains(&0) {
        return false;
    }
    match std::str::from_utf8(&head) {
        Ok(_) => true,
        Err(e) => e.error_len().is_none(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_and_images_are_told_apart_by_extension() {
        assert!(is_document(Path::new("a/Report.PDF")));
        assert!(is_document(Path::new("sheet.xlsx")));
        assert!(is_document(Path::new("notes.rtf")));
        assert!(is_document(Path::new("book.epub")));
        assert!(is_document(Path::new("legacy.doc")));
        assert!(!is_document(Path::new("main.rs")));
        assert_eq!(image_mime(Path::new("x.JPG")), Some("image/jpeg"));
        assert_eq!(image_mime(Path::new("x.HEIC")), Some("image/heic"));
        assert_eq!(image_mime(Path::new("x.svg")), None);
    }

    #[test]
    fn text_sniff_rejects_binary() {
        let dir = std::env::temp_dir().join(format!("oxi-attach-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let text = dir.join("a.txt");
        let binary = dir.join("a.bin");
        std::fs::write(&text, "héllo\nworld").unwrap();
        std::fs::write(&binary, [0u8, 1, 2, 3]).unwrap();
        assert!(looks_like_text(&text));
        assert!(!looks_like_text(&binary));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn transcode_bmp_to_png_produces_valid_png() {
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 255]));
        let mut bmp = Cursor::new(Vec::new());
        img.write_to(&mut bmp, image::ImageFormat::Bmp).unwrap();
        let png = transcode_to_png(&bmp.into_inner()).unwrap();
        assert_eq!(image::guess_format(&png).unwrap(), image::ImageFormat::Png);
    }

    #[test]
    fn drop_routing_prefers_composer_over_split_editor() {
        crate::app_dirs::isolate_config_dir("dnd-route");
        let ctx = egui::Context::default();
        let mut app = OxiApp::new();
        let dir = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-dnd-route", "d");
        std::fs::create_dir_all(&dir).unwrap();
        let ws_file = dir.join("hello.txt");
        std::fs::write(&ws_file, "hello").unwrap();
        app.conv.workspaces[0].root_path = dir.to_string_lossy().into_owned();
        app.open_editor_file_only(ws_file);

        let composer_rect =
            egui::Rect::from_min_max(egui::pos2(20.0, 400.0), egui::pos2(420.0, 520.0));
        let editor_rect =
            egui::Rect::from_min_max(egui::pos2(440.0, 0.0), egui::pos2(900.0, 600.0));
        app.current_composer_mut().last_card_rect = Some(composer_rect);
        app.conv.editor.followed.editor_area = Some((ctx.cumulative_frame_nr(), editor_rect));

        // Dropping onto the Composer attaches rather than opening in the editor.
        assert!(!app.drop_targets_editor(&ctx, Some(composer_rect.center())));
        // Dropping onto the Editor pane opens in the editor.
        assert!(app.drop_targets_editor(&ctx, Some(editor_rect.center())));
        // Without coordinates, when the composer is visible (split view), default to attaching.
        assert!(!app.drop_targets_editor(&ctx, None));
        // When the composer is hidden (fullscreen editor), default to opening in the editor.
        app.current_composer_mut().last_card_rect = None;
        assert!(app.drop_targets_editor(&ctx, None));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dropped_files_are_mentioned_attached_or_refused() {
        use crate::app::add_to_chat::tests::{Folder, app, attached};

        let folder = Folder::new();
        let elsewhere = Folder::new();
        let readme = elsewhere.0.join("README.md");
        std::fs::write(&readme, "Run it:\n```sh\nmake\n```\n").unwrap();
        let binary = folder.0.join("data.bin");
        std::fs::write(&binary, [0u8, 1, 2, 3, 255]).unwrap();
        let mut app = app(&folder);

        let files = vec![
            folder.0.join("a.rs"),
            readme,
            binary,
            elsewhere.0.clone(),
            folder.0.join("gone.rs"),
        ];
        app.attach_paths(files, false);

        assert_eq!(app.current_composer().input, "@a.rs ");
        assert_eq!(attached(&app), ["README.md"]);
        let UserAttachment::Text { text, .. } = &app.current_composer().pending_texts[0] else {
            unreachable!("attached() checks this");
        };
        // The code block inside doesn't end the fence.
        assert_eq!(text, "````md\nRun it:\n```sh\nmake\n```\n````");
        let (notice, _) = app.current_composer().notice.as_ref().unwrap();
        let outside = file_name(&elsewhere.0);
        assert_eq!(
            *notice,
            format!(
                "data.bin isn't text, an image or a document, so it can't be attached. \
                 {outside} is a folder outside this project; attach its files instead. \
                 Can't read gone.rs."
            )
        );
    }
}
