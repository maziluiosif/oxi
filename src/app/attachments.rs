//! Files the user attaches to a prompt, from the composer's attach button or dropped on the
//! window.
//!
//! - Images go along as images (the model sees them when it supports vision).
//! - Documents (PDF, Word, Excel, PowerPoint, OpenDocument) go along as their extracted text.
//! - Other text files inside the workspace become an `@path` mention, which the agent resolves
//!   itself; outside it (or in an SSH workspace, where local paths mean nothing) their text is
//!   attached.
//! - Dropped on an open editor, a workspace text file opens in the editor instead.
//!
//! Sizes are checked before anything is read, so a stray video never stalls the UI thread.

use std::path::{Path, PathBuf};

use eframe::egui;

use crate::model::UserAttachment;
use crate::theme::{MAX_IMAGE_ATTACHMENT_BYTES, MAX_PENDING_IMAGES};

use super::OxiApp;

/// Text files attached as text up to this size.
const MAX_TEXT_BYTES: u64 = 512 * 1024;
/// Documents read for their text up to this size.
const MAX_DOCUMENT_BYTES: u64 = 50 * 1024 * 1024;
/// Extracted document text kept per attachment.
const MAX_DOCUMENT_CHARS: usize = 200_000;

const DOCUMENT_EXTENSIONS: &[&str] = &[
    "pdf", "docx", "docm", "dotx", "pptx", "pptm", "xlsx", "xlsm", "odt", "odp", "ods",
];

fn image_mime(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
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

/// What became of one file.
enum Outcome {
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

    /// Files dropped on the window this frame.
    pub(crate) fn consume_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped: Vec<egui::DroppedFile> = ctx.input(|i| i.raw.dropped_files.clone());
        if dropped.is_empty() {
            return;
        }
        let mut paths = Vec::new();
        for file in dropped {
            match (file.path, file.bytes) {
                (Some(path), _) => paths.push(path),
                // Web drops carry bytes only: attach them if they are an image.
                (None, Some(bytes)) => {
                    let outcome = self.attach_image_bytes(&file.name, bytes.to_vec());
                    if let Outcome::Refused(why) = outcome {
                        self.notify_composer(why);
                    }
                }
                (None, None) => {}
            }
        }
        // Dropped on an open document: open text files there rather than in the prompt.
        let into_editor = self.conv.editor.active.is_some();
        self.attach_paths(paths, into_editor);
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
            self.conv.composer.focus_next_frame = true;
            if refused.is_empty() {
                self.conv.composer.notice = None;
            }
        }
        if !refused.is_empty() {
            self.notify_composer(refused.join(" "));
        }
    }

    fn attach_path(&mut self, path: &Path, into_editor: bool) -> Outcome {
        let name = file_name(path);
        let Ok(meta) = std::fs::metadata(path) else {
            return Outcome::Refused(format!("Can't read {name}."));
        };
        let wi = self.conv.active_workspace;
        let remote = self.is_remote_workspace(wi);
        let root = PathBuf::from(self.active_workspace().root_path.trim());
        let inside = !remote
            && std::fs::canonicalize(path)
                .ok()
                .zip(std::fs::canonicalize(&root).ok())
                .is_some_and(|(p, r)| p.starts_with(r));
        let relative = || {
            std::fs::canonicalize(path)
                .ok()
                .zip(std::fs::canonicalize(&root).ok())
                .and_then(|(p, r)| p.strip_prefix(r).ok().map(Path::to_path_buf))
                .map(|p| p.to_string_lossy().replace('\\', "/"))
        };

        if meta.is_dir() {
            return match relative().filter(|r| inside && !r.is_empty() && !r.contains(' ')) {
                Some(rel) => {
                    self.insert_mention(&rel);
                    Outcome::Mentioned
                }
                None => Outcome::Refused(format!(
                    "{name} is a folder outside this workspace; attach its files instead."
                )),
            };
        }

        if image_mime(path).is_some() {
            if meta.len() > MAX_IMAGE_ATTACHMENT_BYTES as u64 {
                return Outcome::Refused(format!(
                    "{name} is too large (images up to {} MB).",
                    MAX_IMAGE_ATTACHMENT_BYTES / (1024 * 1024)
                ));
            }
            return match std::fs::read(path) {
                Ok(bytes) => self.attach_image_bytes(&name, bytes),
                Err(e) => Outcome::Refused(format!("Can't read {name}: {e}.")),
            };
        }

        if is_document(path) {
            if meta.len() > MAX_DOCUMENT_BYTES {
                return Outcome::Refused(format!("{name} is too large to read."));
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
                    self.conv
                        .composer
                        .pending_texts
                        .push(UserAttachment::Text { name, text });
                    Outcome::Attached
                }
                None => Outcome::Refused(format!(
                    "No text found in {name} (a scanned PDF needs OCR first)."
                )),
            };
        }

        // Anything else must be text to be of use.
        if inside {
            let rel = relative().unwrap_or_default();
            if into_editor && meta.len() <= MAX_TEXT_BYTES * 4 {
                self.open_editor_file(path.to_path_buf());
                return Outcome::Opened;
            }
            if !rel.is_empty() && !rel.contains(' ') && looks_like_text(path) {
                self.insert_mention(&rel);
                return Outcome::Mentioned;
            }
        }
        if meta.len() > MAX_TEXT_BYTES {
            return Outcome::Refused(format!(
                "{name} is too large to attach as text (up to {} KB).",
                MAX_TEXT_BYTES / 1024
            ));
        }
        match std::fs::read(path).map(String::from_utf8) {
            Ok(Ok(text)) => {
                let lang = path.extension().and_then(|e| e.to_str()).unwrap_or("");
                self.conv.composer.pending_texts.push(UserAttachment::Text {
                    name,
                    text: format!("```{lang}\n{}\n```", text.trim_end_matches('\n')),
                });
                Outcome::Attached
            }
            Ok(Err(_)) => Outcome::Refused(format!(
                "{name} isn't text, an image or a document, so it can't be attached."
            )),
            Err(e) => Outcome::Refused(format!("Can't read {name}: {e}.")),
        }
    }

    fn attach_image_bytes(&mut self, name: &str, bytes: Vec<u8>) -> Outcome {
        if self.conv.composer.pending_images.len() >= MAX_PENDING_IMAGES {
            return Outcome::Refused(format!("At most {MAX_PENDING_IMAGES} images per message."));
        }
        if bytes.len() > MAX_IMAGE_ATTACHMENT_BYTES {
            return Outcome::Refused(format!(
                "{name} is too large (images up to {} MB).",
                MAX_IMAGE_ATTACHMENT_BYTES / (1024 * 1024)
            ));
        }
        let Ok(format) = image::guess_format(&bytes) else {
            return Outcome::Refused(format!(
                "{name}: only PNG, JPEG, GIF or WebP images can be attached."
            ));
        };
        let mime = match format {
            image::ImageFormat::Png => "image/png",
            image::ImageFormat::Jpeg => "image/jpeg",
            image::ImageFormat::Gif => "image/gif",
            image::ImageFormat::WebP => "image/webp",
            _ => {
                return Outcome::Refused(format!(
                    "{name}: only PNG, JPEG, GIF or WebP images can be attached."
                ));
            }
        };
        self.conv
            .composer
            .pending_images
            .push((mime.to_string(), bytes));
        Outcome::Attached
    }

    /// Put `@rel ` into the draft (with a space before it when needed).
    fn insert_mention(&mut self, rel: &str) {
        let mention = format!("@{rel}");
        let input = &mut self.conv.composer.input;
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
        assert!(!is_document(Path::new("main.rs")));
        assert_eq!(image_mime(Path::new("x.JPG")), Some("image/jpeg"));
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
}
