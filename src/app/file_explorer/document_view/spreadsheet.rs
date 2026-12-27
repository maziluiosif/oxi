//! Fixed-pitch grid so a scroll only lays out the visible cells, even on very wide sheets.
use super::*;
use crate::ui::scrollbar::ScrollAreaExt as _;
use std::ops::Range;

const ROW: f32 = 24.0;
const COL: f32 = 148.0;
const GUTTER: f32 = 64.0;

#[derive(Default)]
pub(super) struct View {
    pub(super) active: usize,
    filter: String,
    columns: usize,
    matches: Option<Vec<usize>>,
    initialized: bool,
}

fn visible(min: f32, max: f32, pitch: f32, len: usize) -> Range<usize> {
    ((min / pitch).floor() as usize).min(len)..((max / pitch).ceil() as usize).min(len)
}

impl View {
    fn update(&mut self, sheet: &SheetData, switched: bool, edited: bool) {
        if !self.initialized || switched {
            self.columns = sheet.rows.iter().map(Vec::len).max().unwrap_or(0);
        } else if !edited {
            return;
        }
        self.initialized = true;
        let needle = self.filter.trim().to_lowercase();
        self.matches = (!needle.is_empty()).then(|| {
            sheet
                .rows
                .iter()
                .enumerate()
                .filter(|(i, row)| {
                    *i == 0 || row.iter().any(|cell| cell.to_lowercase().contains(&needle))
                })
                .map(|(i, _)| i)
                .collect()
        });
    }

    pub(super) fn show(&mut self, ui: &mut Ui, path: &Path, sheets: &[SheetData]) {
        let prev = self.active;
        let edited = ui
            .horizontal(|ui| {
                if sheets.len() > 1 {
                    egui::ComboBox::from_id_salt(("sheet", path))
                        .selected_text(&sheets[self.active].name)
                        .show_ui(ui, |ui| {
                            for (i, sheet) in sheets.iter().enumerate() {
                                ui.selectable_value(&mut self.active, i, &sheet.name);
                            }
                        });
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .desired_width(180.0)
                        .hint_text("Filter rows…"),
                )
                .changed()
            })
            .inner;
        let sheet = &sheets[self.active];
        self.update(sheet, prev != self.active, edited);
        let rows = self.matches.as_ref().map_or(sheet.rows.len(), Vec::len);
        let mut area = ScrollArea::both()
            .id_salt(("sheet_grid_scroll", path, self.active))
            .auto_shrink([false, false]);
        if edited || prev != self.active {
            area = area.vertical_scroll_offset(0.0);
        }
        area.show_both_ways(ui, |ui, viewport| {
            let origin = ui.max_rect().min;
            let width = GUTTER + self.columns as f32 * COL;
            ui.set_min_size(egui::vec2(width, (rows + 1) as f32 * ROW));
            let columns = visible(
                viewport.left() - GUTTER,
                viewport.right() - GUTTER,
                COL,
                self.columns,
            );
            for r in visible(viewport.top(), viewport.bottom(), ROW, rows + 1) {
                let y = origin.y + r as f32 * ROW;
                let index = r
                    .checked_sub(1)
                    .map(|row| self.matches.as_ref().map_or(row, |m| m[row]));
                if r.is_multiple_of(2) {
                    ui.painter().rect_filled(
                        Rect::from_min_size(egui::pos2(origin.x, y), egui::vec2(width, ROW)),
                        0.0,
                        c_bg_sidebar(),
                    );
                }
                if viewport.left() < GUTTER {
                    let number = index.map_or_else(|| "#".to_owned(), |i| (i + 1).to_string());
                    ui.painter().text(
                        egui::pos2(origin.x + 6.0, y + ROW / 2.0),
                        egui::Align2::LEFT_CENTER,
                        number,
                        egui::FontId::proportional(FS_TINY),
                        c_text_faint(),
                    );
                }
                for c in columns.clone() {
                    let rect = Rect::from_min_size(
                        egui::pos2(origin.x + GUTTER + c as f32 * COL, y),
                        egui::vec2(COL, ROW),
                    )
                    .shrink2(egui::vec2(4.0, 1.0));
                    let Some(i) = index else {
                        ui.place(
                            rect,
                            egui::Label::new(
                                RichText::new(excel_col_name(c))
                                    .size(FS_TINY)
                                    .strong()
                                    .color(c_text_muted()),
                            ),
                        );
                        continue;
                    };
                    let Some(val) = sheet.rows[i].get(c).filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    let text = RichText::new(val).size(FS_SMALL).color(c_text());
                    let label = egui::Label::new(if i == 0 { text.strong() } else { text })
                        .truncate()
                        .sense(egui::Sense::click());
                    if ui.place(rect, label).clicked() {
                        ui.ctx().copy_text(val.clone());
                        crate::ui::chrome::show_toast(ui.ctx(), "Copied cell");
                    }
                }
            }
        });
    }
}
fn excel_col_name(mut col: usize) -> String {
    let mut name = String::new();
    loop {
        name.insert(0, (b'A' + (col % 26) as u8) as char);
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    name
}

pub(super) fn sheet_to_csv(sheet: &SheetData) -> String {
    sheet
        .rows
        .iter()
        .map(|row| {
            row.iter()
                .map(|cell| {
                    if cell.contains(',') || cell.contains('"') || cell.contains('\n') {
                        format!("\"{}\"", cell.replace('"', "\"\""))
                    } else {
                        cell.clone()
                    }
                })
                .collect::<Vec<_>>()
                .join(",")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excel_column_names() {
        assert_eq!(excel_col_name(0), "A");
        assert_eq!(excel_col_name(25), "Z");
        assert_eq!(excel_col_name(26), "AA");
        assert_eq!(excel_col_name(27), "AB");
    }

    #[test]
    fn grid_work_depends_on_viewport_not_sheet_size() {
        assert_eq!(visible(-64., 296., COL, 500), 0..2);
        assert_eq!(visible(14800., 15000., COL, 500), 100..102);
        assert_eq!(visible(240000., 240720., ROW, 1000000), 10000..10030);
        assert_eq!(visible(240000., 240720., ROW, 2), 2..2);
    }
    /// Same egui frames locally and on the Linux runner. Report timings rather than
    /// imposing hardware-dependent pass/fail thresholds; the tests above bound work.
    #[test]
    #[ignore = "timing sample; run explicitly in CI"]
    fn spreadsheet_scroll_sample() {
        let ctx = egui::Context::default();
        let mut view = View::default();
        let sheet = SheetData {
            name: "Data".into(),
            rows: (0..10000).map(|row| vec![row.to_string(); 32]).collect(),
        };
        let sheets = [sheet];
        let mut samples = Vec::new();
        for frame in 0..65 {
            let mut input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1024., 720.),
                )),
                ..Default::default()
            };
            input
                .events
                .push(egui::Event::PointerMoved(egui::pos2(250., 300.)));
            input.events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., -72.),
                modifiers: Default::default(),
                phase: egui::TouchPhase::Move,
            });
            let start = std::time::Instant::now();
            let output = ctx.run_ui(input, |ui| {
                view.show(ui, Path::new("benchmark.xlsx"), &sheets)
            });
            if frame >= 5 {
                samples.push(start.elapsed());
            }
            assert!(!output.shapes.is_empty());
        }
        samples.sort_unstable();
        println!(
            "10k × 32 sheet, 60 egui frames: median {:?}, p95 {:?}",
            samples[30], samples[56]
        );
    }

    #[test]
    fn cached_filter_keeps_source_indices_and_resets_on_switch() {
        let mut sheet = SheetData {
            name: "data".into(),
            rows: vec![vec!["title".into()]; 2500],
        };
        sheet.rows.push(vec!["a".into(), "Șir".into()]);
        let mut view = View {
            filter: "șIR".into(),
            ..Default::default()
        };
        view.update(&sheet, false, false);
        assert_eq!(view.columns, 2);
        assert_eq!(view.matches.as_deref(), Some([0, 2500].as_slice()));
        let before = view.matches.as_ref().unwrap().as_ptr();
        view.update(&sheet, false, false);
        assert_eq!(before, view.matches.as_ref().unwrap().as_ptr());
        sheet.rows.pop();
        view.update(&sheet, true, false);
        assert_eq!(view.columns, 1);
        assert_eq!(view.matches.as_deref(), Some([0].as_slice()));
        view.filter.clear();
        view.update(&sheet, false, true);
        assert!(view.matches.is_none());
    }
}
