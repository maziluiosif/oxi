use super::parse::word_diff;
use super::selection::word_at;
use super::*;

#[test]
fn blocks_know_both_sides_and_where_they_start() {
    let model = parse(
        "diff --git a/f.txt b/f.txt\n--- a/f.txt\n+++ b/f.txt\n@@ -1,6 +1,7 @@\n a\n-b\n+B\n+B2\n c\n-d\n e\n f\n+g\n",
    );
    let file = &model.files[0];
    assert_eq!(file.blocks.len(), 3);
    let modified = file.block(0);
    assert_eq!((modified.old_start, modified.new_start), (2, 2));
    assert_eq!(modified.old_lines, ["b"]);
    assert_eq!(modified.new_lines, ["B", "B2"]);
    // A deletion has no new lines: it would be reinserted after new line 4 ("c").
    let deleted = file.block(1);
    assert_eq!((deleted.old_start, deleted.new_start), (4, 5));
    assert_eq!(deleted.old_lines, ["d"]);
    assert!(deleted.new_lines.is_empty());
    let appended = file.block(2);
    assert_eq!((appended.old_start, appended.new_start), (7, 7));
    assert_eq!(appended.new_lines, ["g"]);
}

fn lines(file: &DiffFile) -> Vec<(Kind, Option<usize>, Option<usize>, &str)> {
    file.items
        .iter()
        .filter_map(|item| match item {
            Item::Line(l) => Some((l.kind, l.old_no, l.new_no, l.text.as_str())),
            Item::Gap { .. } => None,
        })
        .collect()
}

#[test]
fn parses_git_patch_with_line_numbers_and_gaps() {
    let model = parse(
        "diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n\
         @@ -10,3 +10,3 @@ fn main() {\n ctx\n-old\n+new\n tail\n@@ -40,2 +40,3 @@\n x\n+y\n z\n",
    );
    assert_eq!(model.files.len(), 1);
    let file = &model.files[0];
    assert_eq!(file.path(), "src/a.rs");
    assert_eq!(file.status(), 'M');
    assert_eq!((file.added, file.removed), (2, 1));
    assert!(matches!(
        &file.items[0],
        Item::Gap { hidden: Some(9), heading } if heading == "fn main() {"
    ));
    assert!(matches!(
        file.items[5],
        Item::Gap {
            hidden: Some(27),
            ..
        }
    ));
    let l = lines(file);
    assert_eq!(l[1], (Kind::Removed, Some(11), None, "old"));
    assert_eq!(l[2], (Kind::Added, None, Some(11), "new"));
    assert_eq!(l[5], (Kind::Added, None, Some(41), "y"));
}

#[test]
fn removed_line_that_looks_like_a_file_header_stays_in_the_hunk() {
    let model = parse("--- a/q.sql\n+++ b/q.sql\n@@ -1,2 +1,1 @@\n--- comment\n keep\n");
    assert_eq!(model.files.len(), 1);
    assert_eq!(
        lines(&model.files[0])[0],
        (Kind::Removed, Some(1), None, "-- comment")
    );
}

#[test]
fn parses_commit_header_and_new_and_deleted_files() {
    let model = parse(
        "commit abc123\nAuthor: Ana <a@b>\nDate:   Mon\n\n    Add things\n\n    Body\n\n\
         diff --git a/new.txt b/new.txt\nnew file mode 100644\n--- /dev/null\n+++ b/new.txt\n\
         @@ -0,0 +1 @@\n+hi\ndiff --git a/gone.txt b/gone.txt\ndeleted file mode 100644\n\
         --- a/gone.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-bye\n\
         diff --git a/img.png b/img.png\nBinary files a/img.png and b/img.png differ\n",
    );
    let commit = model.commit.as_ref().unwrap();
    assert_eq!(commit.hash, "abc123");
    assert_eq!(commit.message, "Add things\n\nBody");
    let statuses: Vec<char> = model.files.iter().map(DiffFile::status).collect();
    assert_eq!(statuses, ['A', 'D', 'M']);
    assert!(model.files[2].binary);
    assert_eq!(
        lines(&model.files[0])[0],
        (Kind::Added, None, Some(1), "hi")
    );
}

#[test]
fn double_click_word_spans_one_character_class() {
    let text = "let foo_bar = x.len();";
    assert_eq!(word_at(text, 5), (4, 11));
    assert_eq!(word_at(text, 3), (3, 4));
    assert_eq!(word_at(text, 15), (15, 16));
    assert_eq!(word_at(text, 99), (19, 22));
    assert_eq!(word_at("", 0), (0, 0));
}

#[test]
fn selected_text_stays_in_one_pane() {
    let mut slot = None;
    DiffView::sync(
        &mut slot,
        "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,3 +1,3 @@\n keep one\n-old two\n+new two\n keep three\n",
    );
    let view = slot.as_mut().unwrap();
    view.ensure_layout(true, &egui::Context::default());
    let first = (0..view.layout.rows.len())
        .find(|&row| view.pane_line(row, 1).is_some())
        .unwrap();
    view.selection = Some(TextSelection {
        pane: 1,
        anchor: (first, 5),
        cursor: (first + 2, 4),
    });
    assert_eq!(view.selected_text().as_deref(), Some("one\nnew two\nkeep"));
    view.selection = Some(TextSelection {
        pane: 0,
        anchor: (first + 1, 0),
        cursor: (first + 1, usize::MAX),
    });
    assert_eq!(view.selected_text().as_deref(), Some("old two"));
}

#[test]
fn word_diff_marks_only_the_changed_token() {
    let (old, new) = word_diff("let total = sum(values);", "let total = mean(values);");
    assert_eq!(old, vec![12..15]);
    assert_eq!(new, vec![12..16]);
    let (old, new) = word_diff("alpha beta", "gamma delta");
    assert!(old.is_empty() && new.is_empty());
}

#[test]
fn split_rows_pair_changes_and_fold_long_unchanged_runs() {
    let mut text = String::from("--- a/f\n+++ b/f\n@@ -1,22 +1,22 @@\n");
    for i in 0..10 {
        text.push_str(&format!(" a{i}\n"));
    }
    text.push_str("-old1\n-old2\n+new1\n");
    for i in 0..10 {
        text.push_str(&format!(" b{i}\n"));
    }
    text.push_str("+tail\n");
    let model = parse(&text);
    let layout = build_rows(
        &model,
        true,
        true,
        &HashSet::new(),
        &HashSet::new(),
        &mut |_, _, _| 1,
    );
    let folds: Vec<_> = layout
        .rows
        .iter()
        .filter_map(|r| match r {
            Row::Fold { start, end, .. } => Some((*start, *end)),
            _ => None,
        })
        .collect();
    // Leading run keeps only its trailing context; the middle run keeps both edges.
    assert_eq!(folds, [(0, 7), (16, 20)]);
    assert!(layout.rows.contains(&Row::Split {
        file: 0,
        left: Some(10),
        right: Some(12)
    }));
    assert!(layout.rows.contains(&Row::Split {
        file: 0,
        left: Some(11),
        right: None
    }));
    assert_eq!(layout.changes.len(), 2);
    let expanded = HashSet::from([(0, 0)]);
    let layout = build_rows(
        &model,
        true,
        true,
        &expanded,
        &HashSet::new(),
        &mut |_, _, _| 1,
    );
    assert_eq!(
        layout
            .rows
            .iter()
            .filter(|r| matches!(r, Row::Fold { .. }))
            .count(),
        1
    );
}

#[test]
fn wrapped_rows_take_the_taller_side() {
    let model = parse("--- a/f\n+++ b/f\n@@ -1,3 +1,3 @@\n keep\n-old\n+new\n end\n");
    // Old line `old` (item 1) wraps into three rows, new line `new` (item 2) into two.
    let mut line_rows = |_: usize, item: usize, pane: usize| match (item, pane) {
        (1, _) => 3,
        (2, _) => 2,
        _ => 1,
    };
    let layout = build_rows(
        &model,
        true,
        false,
        &HashSet::new(),
        &HashSet::new(),
        &mut line_rows,
    );
    let h = line_height();
    assert_eq!(layout.ys, [0.0, h, 4.0 * h]);
    assert_eq!(layout.total, 5.0 * h);
    assert_eq!((layout.changes[0].y, layout.changes[0].h), (h, 3.0 * h));
    // Inline, each line takes its own rows.
    let layout = build_rows(
        &model,
        false,
        false,
        &HashSet::new(),
        &HashSet::new(),
        &mut line_rows,
    );
    assert_eq!(layout.ys, [0.0, h, 4.0 * h, 6.0 * h]);
}

#[test]
fn rewrapping_keeps_the_same_point_of_the_top_row_in_view() {
    let model = parse("--- a/f\n+++ b/f\n@@ -1,3 +1,3 @@\n keep\n-old\n+new\n end\n");
    let layout = |rows: usize| {
        build_rows(
            &model,
            false,
            false,
            &HashSet::new(),
            &HashSet::new(),
            &mut |_, item, _| if item == 0 { rows } else { 1 },
        )
    };
    let h = line_height();
    let close = |a: f32, b: f32| (a - b).abs() < 1e-3;
    // Half way into the second row (`old`), below a first row that then wraps into three.
    let unwrapped = layout(1);
    let (row, fraction) = unwrapped.anchor(1.5 * h).unwrap();
    assert!(row == 1 && close(fraction, 0.5));
    assert!(close(
        layout(3).anchored_y((row, fraction)).unwrap(),
        3.5 * h
    ));
    // Inside a wrapped row, the same fraction of it.
    let (row, fraction) = layout(3).anchor(1.5 * h).unwrap();
    assert!(row == 0 && close(fraction, 0.5));
    assert!(close(unwrapped.anchored_y((0, 0.5)).unwrap(), 0.5 * h));
    assert_eq!(unwrapped.anchored_y((9, 0.0)), None);
}

#[test]
fn selection_covers_each_row_a_line_wraps_into() {
    let ctx = egui::Context::default();
    let mut galley = None;
    let _ = ctx.run_ui(Default::default(), |ui| {
        let job = LayoutJob::simple(
            "alpha beta gamma delta epsilon zeta".to_owned(),
            code_font(),
            Color32::WHITE,
            f32::INFINITY,
        );
        galley = Some(super::paint::line_galley(ui.ctx(), job, Some(80.0), 20.0));
    });
    let galley = galley.unwrap();
    assert!(galley.rows.len() > 2);
    // Rows sit one line height apart.
    assert!((galley.rows[1].pos.y - galley.rows[0].pos.y - 20.0).abs() < 0.01);
    // From the middle of the first row on past the line's end: every row, the last one
    // with the newline.
    let spans = super::paint::selection_spans(&galley, 3, usize::MAX, 20.0);
    assert_eq!(spans.len(), galley.rows.len());
    assert!(spans[0].1 > 0.0);
    assert!(spans[1].1 <= galley.rows[1].pos.x + 0.01);
    let last = galley.rows.last().unwrap();
    assert!(spans.last().unwrap().2 > last.pos.x + last.rect().width());
    // Within the first row only.
    assert_eq!(super::paint::selection_spans(&galley, 0, 2, 20.0).len(), 1);
}

fn text_shapes(output: &egui::FullOutput) -> Vec<(String, Rect, bool)> {
    fn collect(shape: &Shape, out: &mut Vec<(String, Rect, bool)>) {
        match shape {
            Shape::Text(text) => {
                let rect = text.galley.rect.translate(text.pos.to_vec2());
                out.push((text.galley.text().to_owned(), rect, text.galley.elided));
            }
            Shape::Vec(shapes) => {
                for s in shapes {
                    collect(s, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for clipped in &output.shapes {
        collect(&clipped.shape, &mut out);
    }
    out
}

fn themed_ctx() -> egui::Context {
    let ctx = egui::Context::default();
    crate::theme::apply_theme(&ctx, "dark");
    ctx
}

#[test]
fn toolbar_truncates_long_commit_summary_before_buttons() {
    let mut slot = None;
    let long_msg = "Refactor diff toolbar layout so extremely long commit summaries truncate cleanly with an ellipsis instead of overlapping Wrap Split Inline";
    let patch = format!(
        "commit abcdef1234567890\nAuthor: Ana <a@b>\nDate:   Mon\n\n    {long_msg}\n\n\
         diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,2 +1,2 @@\n-old\n+new\n keep\n"
    );
    DiffView::sync(&mut slot, &patch);
    let view = slot.as_mut().unwrap();

    let ctx = themed_ctx();
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(520.0, 240.0))),
        ..Default::default()
    };
    let output = ctx.run_ui(input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            view.show(ui, "", &|_| true, &[], false);
        });
    });

    let shapes = text_shapes(&output);
    let (_, title_rect, elided) = shapes
        .iter()
        .find(|(text, rect, _)| text.starts_with("abcdef1") && rect.top() < TOOLBAR_H)
        .expect("commit toolbar title should be painted");
    assert!(elided, "long commit summary should be elided with ellipsis");

    let leftmost_control_x = shapes
        .iter()
        .filter(|(text, rect, _)| {
            rect.top() < TOOLBAR_H
                && matches!(text.as_str(), "Inline" | "Split" | "Wrap" | "+1" | "−1")
        })
        .map(|(_, rect, _)| rect.left())
        .fold(f32::INFINITY, f32::min);
    assert!(
        leftmost_control_x.is_finite(),
        "toolbar controls should be painted"
    );
    assert!(
        title_rect.right() < leftmost_control_x,
        "title right ({}) must stay strictly left of toolbar controls ({leftmost_control_x})",
        title_rect.right()
    );
}

#[test]
fn toolbar_and_file_header_truncate_long_paths_without_overlap() {
    let mut slot = None;
    let long_path = "crates/very/deeply/nested/workspace/module/subdirectory/extremely_long_diff_target_filename_for_testing_truncation.rs";
    let patch = format!(
        "diff --git a/{long_path} b/{long_path}\n--- a/{long_path}\n+++ b/{long_path}\n@@ -1,2 +1,2 @@\n-old\n+new\n keep\n\
         diff --git a/b.rs b/b.rs\n--- a/b.rs\n+++ b/b.rs\n@@ -1,2 +1,2 @@\n-x\n+y\n z\n"
    );
    DiffView::sync(&mut slot, &patch);
    let view = slot.as_mut().unwrap();

    let ctx = themed_ctx();
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(440.0, 240.0))),
        ..Default::default()
    };
    let output = ctx.run_ui(input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            view.show(ui, "Working Tree", &|_| true, &[], false);
        });
    });

    let shapes = text_shapes(&output);
    let (_, header_rect, header_elided) = shapes
        .iter()
        .find(|(text, rect, _)| {
            text.contains("extremely_long_diff_target_filename") && rect.top() >= TOOLBAR_H
        })
        .expect("file header title should be painted");
    assert!(header_elided, "long file header path should be elided");

    let header_stats_left = shapes
        .iter()
        .filter(|(text, rect, _)| {
            (rect.center().y - header_rect.center().y).abs() < 6.0
                && matches!(text.as_str(), "+1" | "−1")
        })
        .map(|(_, rect, _)| rect.left())
        .fold(f32::INFINITY, f32::min);
    assert!(
        header_rect.right() < header_stats_left,
        "file header path right ({}) must stay left of stats ({header_stats_left})",
        header_rect.right()
    );
}

#[test]
fn toolbar_truncates_long_single_file_path_before_buttons() {
    let mut slot = None;
    let long_path = "crates/very/deeply/nested/workspace/module/subdirectory/extremely_long_diff_target_filename_for_testing_truncation.rs";
    let patch = format!(
        "diff --git a/{long_path} b/{long_path}\n--- a/{long_path}\n+++ b/{long_path}\n@@ -1,2 +1,2 @@\n-old\n+new\n keep\n"
    );
    DiffView::sync(&mut slot, &patch);
    let view = slot.as_mut().unwrap();

    let ctx = themed_ctx();
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(520.0, 240.0))),
        ..Default::default()
    };
    let output = ctx.run_ui(input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            view.show(ui, "Working Tree", &|_| true, &[], false);
        });
    });

    let shapes = text_shapes(&output);
    let (_, title_rect, elided) = shapes
        .iter()
        .find(|(text, rect, _)| {
            text.contains("extremely_long_diff_target_filename") && rect.top() < TOOLBAR_H
        })
        .expect("single-file toolbar title should be painted");
    assert!(elided, "long file path in toolbar should be elided");

    let leftmost_control_x = shapes
        .iter()
        .filter(|(text, rect, _)| {
            rect.top() < TOOLBAR_H
                && matches!(
                    text.as_str(),
                    "Working Tree" | "Inline" | "Split" | "Wrap" | "+1" | "−1"
                )
        })
        .map(|(_, rect, _)| rect.left())
        .fold(f32::INFINITY, f32::min);
    assert!(
        title_rect.right() < leftmost_control_x,
        "single-file toolbar title right ({}) must stay left of controls ({leftmost_control_x})",
        title_rect.right()
    );
}
