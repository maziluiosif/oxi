//! Poppler / MuPDF. Count from the page tree, never the number of images in a batch.
use super::*;
use std::process::{Command, Stdio};
use std::sync::Weak;
use std::time::{Duration, Instant};

pub(super) struct Renderer {
    scratch: PathBuf,
    file: PathBuf,
}

impl Drop for Renderer {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.scratch);
    }
}

// MediaBox and Rotate can be inherited. A malformed page still gets a slot, so page
// numbers don't shift, and the renderer can try to recover the page independently.
fn page_size(doc: &pdf_extract::Document, mut id: pdf_extract::ObjectId) -> Option<Vec2> {
    let mut size = None;
    let mut rotation = None;
    for _ in 0..64 {
        let dict = doc.get_dictionary(id).ok()?;
        if rotation.is_none() {
            rotation = dict.get(b"Rotate").and_then(|v| v.as_i64()).ok();
        }
        if size.is_none()
            && let Ok(v) = dict.get(b"MediaBox")
        {
            let array = doc.dereference(v).ok()?.1.as_array().ok()?;
            let [x, y, x2, y2] = array.as_slice() else {
                return None;
            };
            size = Some(egui::vec2(
                (x2.as_float().ok()? - x.as_float().ok()?).abs(),
                (y2.as_float().ok()? - y.as_float().ok()?).abs(),
            ));
        }
        if rotation.is_some() && size.is_some() {
            break;
        }
        let Ok(parent) = dict.get(b"Parent").and_then(|v| v.as_reference()) else {
            break;
        };
        id = parent;
    }
    let size = size.filter(|v| v.x > 0. && v.y > 0. && v.is_finite())?;
    Some(if rotation.unwrap_or_default().rem_euclid(180) == 90 {
        egui::vec2(size.y, size.x)
    } else {
        size
    })
}

fn sizes(bytes: &[u8]) -> Option<Vec<Vec2>> {
    let doc = pdf_extract::Document::load_mem(bytes).ok()?;
    let pages: Vec<_> = doc
        .page_iter()
        .map(|id| page_size(&doc, id).unwrap_or(egui::vec2(612., 792.)))
        .collect();
    (!pages.is_empty()).then_some(pages)
}

fn run(cmd: &mut Command, alive: &Weak<()>) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    if alive.strong_count() == 0 {
        return false;
    }
    let Ok(mut child) = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let start = Instant::now();
    while alive.strong_count() != 0 && start.elapsed() < Duration::from_secs(30) {
        match child.try_wait() {
            Ok(Some(s)) => return s.success(),
            Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    false
}

impl Renderer {
    pub(super) fn open(
        path: &Path,
        bytes: &[u8],
        _alive: &Weak<()>,
    ) -> Result<(Self, Vec<Vec2>), String> {
        let pages = std::panic::catch_unwind(|| sizes(bytes))
            .ok()
            .flatten()
            .ok_or("Could not read the PDF page tree.")?;
        let scratch = crate::fsutil::unique_temp_path(&std::env::temp_dir(), "oxi-pdf", "dir");
        std::fs::create_dir(&scratch).map_err(|e| e.to_string())?;
        let mut renderer = Self {
            scratch,
            file: path.to_owned(),
        };
        if crate::vfs::is_remote(path) || !path.is_file() {
            renderer.file = renderer.scratch.join("input.pdf");
            crate::fsutil::write_atomic_private(&renderer.file, bytes)?;
        }
        Ok((renderer, pages))
    }
    pub(super) fn render(&self, r: Request, alive: &Weak<()>) -> Result<ColorImage, String> {
        let page = (r.index + 1).to_string();
        let side = r.side.to_string();
        let prefix = self.scratch.join("page");
        let png = prefix.with_extension("png");
        let _cleanup = crate::fsutil::RemoveOnDrop::new(&png);
        let ok = run(
            Command::new("pdftoppm")
                .args([
                    "-png",
                    "-singlefile",
                    "-scale-to",
                    &side,
                    "-f",
                    &page,
                    "-l",
                    &page,
                ])
                .arg(&self.file)
                .arg(&prefix),
            alive,
        ) || run(
            Command::new("mutool")
                .args(["draw", "-w", &side, "-h", &side, "-o"])
                .arg(&png)
                .arg(&self.file)
                .arg(&page),
            alive,
        );
        if !ok {
            return Err("Could not render page. Check pdftoppm or mutool.".into());
        }
        let img = image::open(&png).map_err(|e| e.to_string())?.into_rgba8();
        Ok(ColorImage::from_rgba_unmultiplied(
            [img.width() as usize, img.height() as usize],
            img.as_raw(),
        ))
    }
}
