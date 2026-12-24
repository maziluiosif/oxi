//! Find and replace in the editor, driven through the window: the keys and clicks, then what the
//! bar, the text and the matches in it show.

use eframe::egui::{self, Key, Modifiers, Rect};
use egui_kittest::kittest::{NodeT as _, Queryable as _};

use crate::agent::ApprovalDecision;
use crate::app::OxiApp;
use crate::app::add_to_chat::tests::{Folder, app, composer_focused};
use crate::app::conversation::find_tests::{
    CMD, Window, ask_approval, bars, click, close_button, count, fields, press, type_and_enter,
    type_text, window_of,
};
use crate::app::layout::{Command, DiffSource};

const NONE: Modifiers = Modifiers::NONE;

/// What opens the bar with the Replace row.
const REPLACE: (Modifiers, Key) = if cfg!(target_os = "macos") {
    (CMD.plus(Modifiers::ALT), Key::F)
} else {
    (CMD, Key::H)
};

/// The app with `text` in the file in front.
fn editing(folder: &Folder, text: &str) -> OxiApp {
    let path = folder.0.join("text.rs");
    std::fs::write(&path, text).unwrap();
    let mut app = app(folder);
    app.open_editor_file(path);
    app
}

/// 200 lines, of which every tenth is "needle 0", "needle 10", …
fn long_text() -> String {
    let line = |n: usize| match n % 10 {
        0 => format!("needle {n}\n"),
        _ => format!("line {n}\n"),
    };
    (0..200).map(line).collect()
}

/// The text of the file in front.
fn text(window: &Window) -> String {
    let document = window.state().conv.editor.active_document();
    document.unwrap().content.clone()
}

/// Where the text of the file in front is laid out.
fn text_at(window: &Window) -> egui::Pos2 {
    let document = window.state().conv.editor.active_document();
    document.unwrap().tab.galley_pos
}

/// Turns the wheel over the text until it went up by `points`.
fn wheel(window: &mut Window, points: f32) {
    let middle = window.ctx.content_rect().center().y;
    window.hover_at(egui::pos2(text_at(window).x + 20.0, middle));
    window.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -points),
        phase: egui::TouchPhase::Move,
        modifiers: NONE,
    });
    window.run_steps(40);
}

/// The height of a line that doesn't wrap.
fn line_height(window: &Window) -> f32 {
    let document = window.state().conv.editor.active_document().unwrap();
    let laid_out = document.tab.layout_cache.geometry.as_ref().unwrap();
    laid_out.rows[1].rect().top() - laid_out.rows[0].rect().top()
}

/// Clicks on the first character of `line`, which counts from 0, and so puts the caret there.
fn click_line(window: &mut Window, line: usize) {
    let height = line_height(window);
    let line = egui::vec2(1.0, height * (line as f32 + 0.5));
    click(window, text_at(window) + line);
}

/// The card of the only bar.
fn card(window: &Window) -> Rect {
    let fields = fields(window);
    assert_eq!(fields.len(), 1, "one bar shows");
    card_of(window, fields[0].rect())
}

/// The card of the bar with the query field `query`.
fn card_of(window: &Window, query: Rect) -> Rect {
    let card = query.union(close_button(window, query));
    // The Replace row: its field starts where the query does.
    let inputs = window.query_all_by_role(egui::accesskit::Role::TextInput);
    let below = inputs.map(|field| field.rect()).find(|field| {
        field.left() == query.left() && (1.0..60.0).contains(&(field.top() - query.bottom()))
    });
    // The chevron is left of the fields.
    let card = card.with_min_x(query.left() - 34.0);
    below
        .map_or(card, |field| card.union(field))
        .expand2(egui::vec2(9.0, 7.0))
}

/// What the only bar searches for.
fn query(window: &Window) -> String {
    let fields = fields(window);
    assert_eq!(fields.len(), 1, "one bar shows");
    fields[0].value().unwrap_or_default()
}

/// What the only bar found.
fn found(window: &Window) -> String {
    count(window).unwrap_or_default()
}

fn click_on(window: &mut Window, label: &str) {
    window.get_by_label(label).click();
    window.run_steps(5);
}

/// The minimap and the scroll bar are this wide together.
const MINIMAP: f32 = 96.0 + crate::ui::scrollbar::LANE;

#[test]
fn the_bar_floats_at_the_top_right_beside_the_minimap_or_the_change_marks_and_moves_no_text() {
    for diff in [false, true] {
        let folder = Folder::new();
        let mut app = editing(&folder, &long_text());
        if diff {
            assert!(app.open_diff_editor("text.rs", DiffSource::Unsaved, None));
        }
        let mut window = window_of(app);
        let top = text_at(&window).y;
        wheel(&mut window, 900.0);
        let group = window.state().arrangement().groups[0].1;
        let before = text_at(&window);

        press(&mut window, CMD, Key::F);
        type_text(&mut window, "nothing like it");
        assert_ne!(before.y, top, "it is scrolled");
        assert_eq!(text_at(&window), before, "diff: {diff}");
        let card = card(&window);
        let beside = if diff {
            crate::ui::diff_view::RULER_W
        } else {
            MINIMAP
        };
        let gap = group.right() - beside - card.right();
        assert!((0.0..=12.0).contains(&gap), "{gap} in {group:?}");
        let gap = card.top() - top;
        assert!(
            (0.0..=12.0).contains(&gap),
            "{gap} from the top of the text"
        );
        let (modifiers, key) = REPLACE;
        press(&mut window, modifiers, key);
        assert_eq!(text_at(&window), before, "diff: {diff}");
        press(&mut window, NONE, Key::Escape);
        assert!(fields(&window).is_empty());
        assert_eq!(text_at(&window), before, "diff: {diff}");
    }
}

#[test]
fn a_query_is_searched_from_the_caret_as_it_is_typed_and_the_count_says_what_was_found() {
    let folder = Folder::new();
    let text = "one\ntwo\none two\nthree\none\n";
    let mut window = window_of(editing(&folder, text));
    click_line(&mut window, 2);

    press(&mut window, CMD, Key::F);
    assert_eq!(query(&window), "");
    assert_eq!(found(&window), "", "no count without a query");
    for (typed, count) in [("o", "3 of 5"), ("n", "2 of 3"), ("e", "2 of 3")] {
        type_text(&mut window, typed);
        assert_eq!(found(&window), count, "{typed}");
    }
    press(&mut window, NONE, Key::Enter);
    assert_eq!(found(&window), "3 of 3");
    press(&mut window, NONE, Key::Enter);
    assert_eq!(found(&window), "1 of 3", "around the end");
    press(&mut window, Modifiers::SHIFT, Key::Enter);
    assert_eq!(found(&window), "3 of 3");
    press(&mut window, CMD, Key::G);
    assert_eq!(found(&window), "1 of 3");

    type_text(&mut window, "x");
    assert_eq!(found(&window), "No matches");
    click_on(&mut window, "Regular expression");
    type_text(&mut window, "(");
    assert_eq!(found(&window), "Invalid pattern");
    assert_eq!(self::text(&window), text);
}

/// Where the current match is painted, and is not clipped away.
fn current_match(window: &Window) -> Option<Rect> {
    use crate::theme::{blend_color, c_accent, c_bg_main};
    let tint = blend_color(c_bg_main(), c_accent(), 0.72);
    let shapes = window.output().shapes.iter();
    let rects = shapes.filter_map(|clipped| match &clipped.shape {
        egui::Shape::Rect(shape) if shape.fill == tint => {
            Some(shape.rect.intersect(clipped.clip_rect))
        }
        _ => None,
    });
    rects.filter(|rect| rect.is_positive()).reduce(Rect::union)
}

/// 40 lines with a "needle" each, further to the right in every line until it starts over.
fn needles() -> String {
    let line = |n: usize| format!("{}needle {n}\n", "ab ".repeat(n % 8 * 12));
    (0..40).map(line).collect()
}

#[test]
fn stepping_never_leaves_the_current_match_under_the_bar_or_out_of_view() {
    for size in [(1100.0, 700.0), (640.0, 420.0), (1100.0, 230.0)] {
        for (diff, wrap) in [(false, false), (false, true), (true, false), (true, true)] {
            let folder = Folder::new();
            let mut app = editing(&folder, &needles());
            app.conv.settings.editor.word_wrap = wrap;
            if diff {
                assert!(app.open_diff_editor("text.rs", DiffSource::Unsaved, None));
            }
            let mut window = window_of(app);
            window.set_size(size.into());
            window.run_steps(4);
            press(&mut window, CMD, Key::F);
            type_text(&mut window, "needle");
            for step in 0..90 {
                if step == 45 {
                    let (modifiers, key) = REPLACE;
                    press(&mut window, modifiers, key);
                }
                let at = format!("{size:?} diff {diff} wrap {wrap}, step {step}");
                let card = card(&window);
                let shown = current_match(&window).unwrap_or_else(|| panic!("{at}: no match"));
                assert!(!shown.intersects(card), "{at}: {shown:?} under {card:?}");
                press(&mut window, NONE, Key::Enter);
            }
        }
    }
}

/// Whether the bar is in the lower half of the window.
fn at_the_bottom(window: &Window) -> bool {
    card(window).center().y > window.ctx.content_rect().center().y
}

#[test]
fn a_match_that_cannot_scroll_clear_of_the_bar_sends_it_to_the_bottom_while_it_is_current() {
    let folder = Folder::new();
    let right = "ab ".repeat(25);
    // The fifth line is clear of the bar, but not of its Replace row.
    let text = format!(
        "needle\n{right}needle\n\n\n{right}needle\n{}",
        "\n".repeat(80)
    );
    let mut window = window_of(editing(&folder, &text));
    press(&mut window, CMD, Key::F);
    type_text(&mut window, "needle");
    let mut stands = Vec::new();
    for _ in 0..3 {
        stands.push((found(&window), at_the_bottom(&window)));
        press(&mut window, NONE, Key::Enter);
    }
    let stood = |count: &str, bottom| (count.to_owned(), bottom);
    let expected = [
        stood("1 of 3", false),
        stood("2 of 3", true),
        stood("3 of 3", false),
    ];
    assert_eq!(stands, expected, "the first is beside the bar");

    press(&mut window, Modifiers::SHIFT, Key::Enter);
    assert_eq!(found(&window), "3 of 3");
    click_on(&mut window, "Show Replace");
    assert!(at_the_bottom(&window), "the row would cover the match");
    assert!(!current_match(&window).unwrap().intersects(card(&window)));
    click_on(&mut window, "Hide Replace");
    assert!(!at_the_bottom(&window));
}

/// Clicks on the character at `column` of `line`, and selects the `length` from there.
fn select(window: &mut Window, line: usize, column: usize, length: usize) {
    let glyph = (window.ctx).fonts_mut(|f| f.glyph_width(&crate::theme::editor_font(), 'n'));
    let height = line_height(window);
    let at = egui::vec2(glyph * column as f32 + 1.0, height * (line as f32 + 0.5));
    click(window, text_at(window) + at);
    for _ in 0..length {
        press(window, Modifiers::SHIFT, Key::ArrowRight);
    }
}

#[test]
fn opening_takes_the_selection_and_goes_out_of_its_way_and_the_next_step_goes_on_from_it() {
    let folder = Folder::new();
    let mut app = editing(&folder, &needles());
    app.conv.settings.editor.word_wrap = false;
    let mut window = window_of(app);
    let top = text_at(&window).y;
    wheel(&mut window, 300.0);
    let height = line_height(&window);
    // Their needles are where the bar goes.
    let mut lines = (0..40).filter(|line| line % 8 == 2);
    let line = lines.find(|line| text_at(&window).y + height * *line as f32 > top);
    let line = line.unwrap();
    let down = text_at(&window).y + height * line as f32 - top;
    wheel(&mut window, down - 6.0);
    select(&mut window, line, 72, "needle".len());
    let before = text_at(&window);

    press(&mut window, CMD, Key::F);
    assert_eq!(query(&window), "needle");
    assert_eq!(found(&window), format!("{} of 40", line + 1));
    assert_eq!(text_at(&window), before);
    assert!(at_the_bottom(&window), "it would cover the selection");
    press(&mut window, NONE, Key::Enter);
    assert_eq!(found(&window), format!("{} of 40", line + 2));
    assert!(!at_the_bottom(&window));
}

#[test]
fn opening_on_the_last_query_changes_nothing_and_a_step_goes_to_a_match_that_does_not_show() {
    let folder = Folder::new();
    let mut window = window_of(editing(&folder, &long_text()));
    press(&mut window, CMD, Key::F);
    type_text(&mut window, "needle");
    press(&mut window, NONE, Key::Escape);
    click_line(&mut window, 3);
    let caret = |window: &Window| window.state().conv.editor.followed.editor_selection_chars;
    let (before, at) = (caret(&window), text_at(&window));

    press(&mut window, CMD, Key::F);
    assert_eq!(query(&window), "needle", "the last query");
    assert_eq!(found(&window), "2 of 20", "the first from the caret");
    press(&mut window, NONE, Key::Escape);
    assert_eq!((caret(&window), text_at(&window)), (before, at));

    // It shows, so the next step goes on from it.
    press(&mut window, CMD, Key::F);
    press(&mut window, NONE, Key::Enter);
    assert_eq!(found(&window), "3 of 20");
    press(&mut window, NONE, Key::Escape);

    // Scrolled away from, it doesn't: the next step goes to it.
    click_line(&mut window, 3);
    wheel(&mut window, 1500.0);
    let at = text_at(&window);
    press(&mut window, CMD, Key::F);
    assert_eq!(found(&window), "2 of 20");
    assert_eq!(text_at(&window), at);
    assert_eq!(current_match(&window), None);
    press(&mut window, NONE, Key::Enter);
    assert_eq!(found(&window), "2 of 20");
    assert!(current_match(&window).is_some());
}

#[test]
fn closing_selects_the_match_gone_to_and_gives_the_keys_back_to_the_text_without_scrolling() {
    for close in ["Escape", "the button"] {
        let folder = Folder::new();
        let mut window = window_of(editing(&folder, &long_text()));
        press(&mut window, CMD, Key::F);
        type_text(&mut window, "needle");
        for _ in 0..9 {
            press(&mut window, NONE, Key::Enter);
        }
        let before = text_at(&window);
        if close == "Escape" {
            press(&mut window, NONE, Key::Escape);
        } else {
            let close = close_button(&window, fields(&window)[0].rect());
            click(&mut window, close.center());
        }
        assert!(fields(&window).is_empty(), "{close}");
        assert_eq!(text_at(&window), before, "{close}");
        type_text(&mut window, "pin");
        let changed = long_text().replacen("needle 90", "pin 90", 1);
        assert_eq!(self::text(&window), changed, "{close}");
        press(&mut window, NONE, Key::F3);
        type_text(&mut window, "pin");
        let changed = changed.replacen("needle 100", "pin 100", 1);
        assert_eq!(self::text(&window), changed, "F3 goes on without the bar");
    }
}

/// The Replace field of the only bar. `None` while its row doesn't show.
fn replacement(window: &Window) -> Option<egui_kittest::Node<'_>> {
    let query = fields(window)[0].rect();
    let inputs = window.query_all_by_role(egui::accesskit::Role::TextInput);
    inputs
        .filter(|field| field.rect().left() == query.left() && field.rect().top() > query.bottom())
        .min_by(|a, b| a.rect().top().total_cmp(&b.rect().top()))
}

fn enabled(window: &Window, label: &str) -> bool {
    !window.get_by_label(label).accesskit_node().is_disabled()
}

#[test]
fn replacing_goes_match_by_match_or_all_at_once_from_the_keys_and_the_buttons() {
    let folder = Folder::new();
    let text = "let one = 1;\nlet two = 2;\nlet ten = 10;\nlet six = 6;\n";
    let mut window = window_of(editing(&folder, text));
    press(&mut window, CMD, Key::F);
    assert!(replacement(&window).is_none());
    let (modifiers, key) = REPLACE;
    press(&mut window, modifiers, key);
    assert!(replacement(&window).is_some());
    assert!(fields(&window)[0].is_focused());
    for button in ["Replace", "Replace all"] {
        assert!(!enabled(&window, button), "{button} without a match");
    }

    click_on(&mut window, "Regular expression");
    type_text(&mut window, r"let (\w+)");
    assert!(enabled(&window, "Replace") && enabled(&window, "Replace all"));
    press(&mut window, NONE, Key::Tab);
    assert!(replacement(&window).unwrap().is_focused());
    type_text(&mut window, "$1 now");
    press(&mut window, NONE, Key::Enter);
    let text = text.replacen("let one", "one now", 1);
    assert_eq!(self::text(&window), text);
    assert_eq!(found(&window), "1 of 3", "on the next");
    click_on(&mut window, "Replace");
    let text = text.replacen("let two", "two now", 1);
    assert_eq!(self::text(&window), text);
    assert!(replacement(&window).unwrap().is_focused());

    let all = if cfg!(target_os = "macos") {
        CMD.plus(Modifiers::MAC_CMD).plus(Modifiers::ALT)
    } else {
        Modifiers::CTRL.plus(Modifiers::ALT)
    };
    press(&mut window, all, Key::Enter);
    let text = text
        .replace("let ten", "ten now")
        .replace("let six", "six now");
    assert_eq!(self::text(&window), text);
    assert_eq!(found(&window), "No matches");
    press(&mut window, Modifiers::SHIFT, Key::Tab);
    assert!(fields(&window)[0].is_focused());

    // The query, the replacement and the row are still there the next time.
    press(&mut window, NONE, Key::Escape);
    press(&mut window, CMD, Key::F);
    assert_eq!(query(&window), r"let (\w+)");
    let kept = replacement(&window).unwrap().value();
    assert_eq!(kept.as_deref(), Some("$1 now"));
}

#[test]
fn a_match_that_does_not_show_is_gone_to_before_it_is_replaced() {
    let folder = Folder::new();
    let mut window = window_of(editing(&folder, &long_text()));
    press(&mut window, CMD, Key::F);
    type_text(&mut window, "needle");
    press(&mut window, NONE, Key::Escape);
    click_line(&mut window, 3);
    wheel(&mut window, 1500.0);

    let (modifiers, key) = REPLACE;
    press(&mut window, modifiers, key);
    click_on(&mut window, "Replace");
    assert_eq!(self::text(&window), long_text());
    assert!(current_match(&window).is_some());
    click_on(&mut window, "Replace");
    let changed = long_text().replacen("needle 10", " 10", 1);
    assert_eq!(self::text(&window), changed);
}

#[test]
fn replacing_in_the_scratchpad_saves_it() {
    let folder = Folder::new();
    let path = folder.0.join("scratchpad.md");
    std::fs::write(&path, "one two one\n").unwrap();
    let mut app = app(&folder);
    app.open_scratchpad();
    // Not the one all tests share.
    let document = app.conv.editor.active_document_mut().unwrap();
    document.path.clone_from(&path);
    document.content = "one two one\n".into();
    document.saved_content.clone_from(&document.content);
    let mut window = window_of(app);
    let (modifiers, key) = REPLACE;
    press(&mut window, modifiers, key);
    type_text(&mut window, "one");
    press(&mut window, NONE, Key::Tab);
    type_text(&mut window, "1");
    for (button, saved) in [("Replace", "1 two one\n"), ("Replace all", "1 two 1\n")] {
        click_on(&mut window, button);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);
    }
}

#[test]
fn what_is_typed_in_the_frame_that_opens_the_bar_goes_to_the_query_and_not_into_the_file() {
    let folder = Folder::new();
    let mut window = window_of(editing(&folder, &long_text()));
    press(&mut window, CMD, Key::F);
    type_text(&mut window, "line");
    press(&mut window, NONE, Key::Escape);
    let event = |key, pressed, modifiers| egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    };
    let input = window.input_mut();
    input.events.push(event(Key::F, true, CMD));
    input.events.push(event(Key::F, false, CMD));
    input.events.push(egui::Event::Text("nee".into()));
    input.modifiers = CMD;
    window.run_steps(1);
    window.input_mut().modifiers = NONE;
    type_text(&mut window, "dle");
    assert_eq!(query(&window), "needle");
    assert_eq!(self::text(&window), long_text());
}

/// `a.rs` of [`Folder`] in the left group and [`needles`] in the right one, which is focused.
fn side_by_side(folder: &Folder) -> OxiApp {
    std::fs::write(folder.0.join("text.rs"), needles()).unwrap();
    let mut app = app(folder);
    app.open_editor_file(folder.0.join("a.rs"));
    app.preview_editor_file_beside(folder.0.join("text.rs"));
    app
}

/// The name of the file the keys and commands are for.
fn followed(window: &Window) -> String {
    let document = window.state().conv.editor.active_document().unwrap();
    let name = document.path.file_name().unwrap();
    name.to_string_lossy().into_owned()
}

#[test]
fn files_side_by_side_each_have_a_bar_and_a_click_on_one_brings_the_keys_to_its_file() {
    let folder = Folder::new();
    let mut window = window_of(side_by_side(&folder));
    press(&mut window, CMD, Key::F);
    type_text(&mut window, "needle");
    let left = window.state().shown_groups()[0];
    window.state_mut().focus_group(left);
    window.run_steps(3);
    assert_eq!(followed(&window), "a.rs");
    press(&mut window, CMD, Key::F);
    type_text(&mut window, "fn");
    let both = || vec!["fn".to_owned(), "needle".to_owned()];
    assert_eq!(bars(&window), (both(), Some(0)));
    for (at, (_, group)) in window.state().arrangement().groups.iter().enumerate() {
        let query = fields(&window)[at].rect();
        assert!(group.contains_rect(card_of(&window, query)), "side {at}");
    }

    let field = fields(&window)[1].rect().center();
    click(&mut window, field);
    assert_eq!(followed(&window), "text.rs");
    assert_eq!(bars(&window), (both(), Some(1)));
    press(&mut window, CMD, Key::G);
    let active = |window: &Window| window.state().conv.editor.followed.find.current;
    assert_eq!(active(&window), 1);
    press(&mut window, NONE, Key::Escape);
    assert_eq!(bars(&window), (vec!["fn".to_owned()], None));
    assert_eq!(followed(&window), "text.rs");

    let close = close_button(&window, fields(&window)[0].rect());
    click(&mut window, close.center());
    assert_eq!(bars(&window), (Vec::new(), None));
    assert_eq!(followed(&window), "a.rs");
}

#[test]
fn a_new_group_starts_without_the_query_and_options_of_the_other() {
    let folder = Folder::new();
    let mut window = window_of(editing(&folder, &needles()));
    press(&mut window, CMD, Key::F);
    type_text(&mut window, "needle");
    click_on(&mut window, "Whole word");
    let beside = folder.0.join("a.rs");
    window.state_mut().preview_editor_file_beside(beside);
    window.run_steps(4);
    assert_eq!(followed(&window), "a.rs");
    press(&mut window, CMD, Key::F);
    assert_eq!(bars(&window), (vec!["needle".into(), "".into()], Some(1)));
    let options = window.state().conv.editor.followed.find.options;
    assert_eq!(options, Default::default());
}

#[test]
fn a_bar_keeps_no_keys_once_another_group_is_in_focus() {
    let folder = Folder::new();
    let mut app = side_by_side(&folder);
    let image = image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 255]));
    image.save(folder.0.join("pic.png")).unwrap();
    app.open_editor_file(folder.0.join("pic.png"));
    let mut window = window_of(app);
    let left = window.state().shown_groups()[0];
    let right = window.state().shown_groups()[1];
    window.state_mut().focus_group(left);
    window.run_steps(3);
    press(&mut window, CMD, Key::F);
    type_text(&mut window, "fn");
    // The image has no keys of its own to take.
    window.state_mut().focus_group(right);
    window.run_steps(3);
    type_text(&mut window, "x");
    press(&mut window, NONE, Key::Enter);
    assert_eq!(bars(&window), (vec!["fn".to_owned()], None));
}

#[test]
fn enter_and_escape_in_the_bar_answer_no_approval_of_the_chat_beside_it() {
    let folder = Folder::new();
    let mut app = editing(&folder, &needles());
    let file = app.front_tab().unwrap().0;
    app.apply_layout(0, Command::MoveToOther(file));
    app.select_session_in_workspace(0, 0);
    app.show_tab(file);
    let answers = ask_approval(&mut app, 0);
    let mut window = window_of(app);
    window.get_by_label("Allow once");
    let (modifiers, key) = REPLACE;
    press(&mut window, modifiers, key);
    press(&mut window, NONE, Key::Enter);
    type_text(&mut window, "needle");
    for keys in [
        (NONE, Key::Enter),
        (Modifiers::SHIFT, Key::Enter),
        (NONE, Key::Tab),
        (NONE, Key::Enter),
        (NONE, Key::Escape),
    ] {
        press(&mut window, keys.0, keys.1);
        assert!(answers.try_recv().is_err(), "{keys:?} answered it");
    }
    assert!(fields(&window).is_empty());
}

/// "One" in the left group, whose agent asks to run a command, and in the right one the
/// [`needles`], which are searched, and then what `cover` puts in front of them.
fn covered(
    folder: &Folder,
    cover: impl FnOnce(&mut Window),
) -> (Window, std::sync::mpsc::Receiver<ApprovalDecision>) {
    let mut app = editing(folder, &needles());
    let file = app.front_tab().unwrap().0;
    app.apply_layout(0, Command::MoveToOther(file));
    app.select_session_in_workspace(0, 0);
    app.show_tab(file);
    let answers = ask_approval(&mut app, 0);
    let mut window = window_of(app);
    press(&mut window, CMD, Key::F);
    type_text(&mut window, "needle");
    cover(&mut window);
    window.run_steps(4);
    assert!(fields(&window).is_empty(), "the bar is covered");
    // As after a click on something without keys.
    window.ctx.memory_mut(|memory| memory.stop_text_input());
    (window, answers)
}

fn open_in_front(window: &mut Window, name: &str) {
    let app = window.state_mut();
    let path = app.layout_root(0).join(name);
    app.open_editor_file(path);
    window.run_steps(4);
}

#[test]
fn a_covered_bar_leaves_the_keys_to_what_shows_and_comes_back_with_its_file() {
    let show_chat = |window: &mut Window| {
        let two = window.state().chat_tab_of(0, 1).unwrap();
        window
            .state_mut()
            .apply_layout(0, Command::MoveToOther(two));
        window.state_mut().select_session_in_workspace(0, 1);
    };
    let show_image = |window: &mut Window| open_in_front(window, "pic.png");
    let show_preview = |window: &mut Window| {
        open_in_front(window, "notes.md");
        click_on(window, "Preview");
    };
    let show_staged = |window: &mut Window| {
        let app = window.state_mut();
        assert!(app.open_diff_editor("a.rs", DiffSource::Staged, None));
    };
    type Cover = fn(&mut Window);
    let covers: [(&str, Cover); 4] = [
        ("a chat", show_chat),
        ("an image", show_image),
        ("a preview", show_preview),
        ("a staged diff", show_staged),
    ];
    for (name, cover) in covers {
        for (key, expected) in [
            (Key::Enter, ApprovalDecision::Approve),
            (Key::Escape, ApprovalDecision::Deny),
        ] {
            let folder = Folder::new();
            std::fs::write(folder.0.join("notes.md"), "# The title\n").unwrap();
            let image = image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 255]));
            image.save(folder.0.join("pic.png")).unwrap();
            let (mut window, answers) = covered(&folder, cover);

            press(&mut window, NONE, key);
            assert_eq!(answers.try_recv(), Ok(expected), "{key:?} beside {name}");
            press(&mut window, NONE, Key::Escape);
            open_in_front(&mut window, "text.rs");
            assert_eq!(query(&window), "needle", "after {key:?} in {name}");
            assert_eq!(found(&window), "1 of 40", "after {key:?} in {name}");
        }
    }
}

#[test]
fn a_covered_bar_leaves_escape_to_the_settings() {
    let folder = Folder::new();
    let mut window = window_of(editing(&folder, &needles()));
    press(&mut window, CMD, Key::F);
    type_text(&mut window, "needle");
    window.state_mut().conv.settings_page.open = true;
    press(&mut window, NONE, Key::Escape);
    assert!(!window.state().conv.settings_page.open);
    assert_eq!(query(&window), "needle");
}

/// How many carets the file in front has besides its own.
fn extra_carets(window: &Window) -> usize {
    let document = window.state().conv.editor.active_document();
    document.unwrap().tab.extra.len()
}

#[test]
fn escape_drops_the_extra_carets_before_it_closes_a_search_whose_bar_does_not_show() {
    let folder = Folder::new();
    let mut window = window_of(editing(&folder, &long_text()));
    // The chat behind the file is searched too.
    let one = window.state().chat_tab_of(0, 0).unwrap();
    let file = window.state().front_tab().unwrap().0;
    window.state_mut().show_tab(one);
    window.run_steps(3);
    press(&mut window, CMD, Key::F);
    type_text(&mut window, "one");
    window.state_mut().show_tab(file);
    window.run_steps(3);
    let two_carets = |window: &mut Window| {
        select(window, 3, 0, "line".len());
        press(window, CMD, Key::D);
        assert_eq!(extra_carets(window), 1);
    };
    let file_find = |window: &Window| window.state().conv.editor.followed.find.is_open();

    two_carets(&mut window);
    press(&mut window, NONE, Key::Escape);
    assert_eq!(
        extra_carets(&window),
        0,
        "the chat's bar is behind the file"
    );

    press(&mut window, CMD, Key::F);
    type_text(&mut window, "line");
    window.set_size(egui::vec2(260.0, 500.0));
    window.run_steps(4);
    assert!(fields(&window).is_empty(), "no room for the file's bar");
    two_carets(&mut window);
    press(&mut window, NONE, Key::Escape);
    assert_eq!(extra_carets(&window), 0);
    assert!(file_find(&window), "only the carets");
    press(&mut window, NONE, Key::Escape);
    assert!(!file_find(&window));

    window.set_size(egui::vec2(1100.0, 700.0));
    window.state_mut().show_tab(one);
    window.run_steps(4);
    assert_eq!(query(&window), "one", "the chat's comes back");
}

#[test]
fn a_files_bar_without_room_leaves_the_keys_to_the_approval_of_the_chat_beside_it() {
    for chat_on_the_left in [true, false] {
        let folder = Folder::new();
        let mut app = editing(&folder, &needles());
        let file = app.front_tab().unwrap().0;
        let chat = app.chat_tab_of(0, 0).unwrap();
        let on_the_right = if chat_on_the_left { file } else { chat };
        app.apply_layout(0, Command::MoveToOther(on_the_right));
        app.show_tab(chat);
        app.show_tab(file);
        let answers = ask_approval(&mut app, 0);
        let mut window = window_of(app);
        press(&mut window, CMD, Key::F);
        type_text(&mut window, "needle");
        window.set_size(egui::vec2(420.0, 700.0));
        window.run_steps(4);
        assert!(fields(&window).is_empty(), "no room for it");
        window.ctx.memory_mut(|memory| memory.stop_text_input());

        press(&mut window, NONE, Key::Escape);
        let answer = answers.try_recv();
        assert_eq!(
            answer,
            Ok(ApprovalDecision::Deny),
            "left: {chat_on_the_left}"
        );
        let find_open = |window: &Window| window.state().conv.editor.followed.find.is_open();
        assert!(find_open(&window));
        press(&mut window, NONE, Key::Escape);
        assert!(!find_open(&window));
    }
}

/// "One" in the left group and the [`needles`] with an open bar in the right one, with the keys
/// in the composer of the chat.
fn composing_beside_a_searched_file(folder: &Folder) -> Window {
    let mut app = editing(folder, &needles());
    let file = app.front_tab().unwrap().0;
    app.apply_layout(0, Command::MoveToOther(file));
    app.show_tab(file);
    let mut window = window_of(app);
    press(&mut window, CMD, Key::F);
    type_text(&mut window, "needle");
    window.state_mut().select_session_in_workspace(0, 0);
    window.run_steps(3);
    assert!(composer_focused(&window));
    window
}

#[test]
fn escape_in_the_composer_leaves_the_bar_of_the_file_beside_it_and_the_keys_where_they_are() {
    let folder = Folder::new();
    let mut window = composing_beside_a_searched_file(&folder);
    press(&mut window, NONE, Key::Escape);
    assert_eq!(bars(&window), (vec!["needle".to_owned()], None));
    assert!(composer_focused(&window));
    type_text(&mut window, "hi");
    assert_eq!(window.state().conv.composer.input, "hi");
    assert_eq!(text(&window), needles());

    // Nor does the bar keep it from the chat's own approval.
    window.state_mut().conv.composer.input.clear();
    let answers = ask_approval(window.state_mut(), 0);
    window.run_steps(4);
    press(&mut window, NONE, Key::Escape);
    assert_eq!(answers.try_recv(), Ok(ApprovalDecision::Deny));
    assert_eq!(bars(&window).0, ["needle"]);
}

#[test]
fn escape_closes_the_folded_options_before_the_bar() {
    let folder = Folder::new();
    let mut window = window_of(editing(&folder, &needles()));
    window.set_size(egui::vec2(420.0, 500.0));
    window.run_steps(4);
    press(&mut window, CMD, Key::F);
    type_text(&mut window, "NEEDLE");
    click_on(&mut window, "Search options");
    click_on(&mut window, "Case sensitive");
    press(&mut window, NONE, Key::Escape);
    assert!(window.query_by_label("Case sensitive").is_none());
    assert_eq!(query(&window), "NEEDLE");
    assert!(
        window
            .state()
            .conv
            .editor
            .followed
            .find
            .options
            .case_sensitive
    );
    press(&mut window, NONE, Key::Escape);
    assert!(fields(&window).is_empty());
}

#[cfg(target_os = "macos")]
#[test]
fn option_cmd_c_in_the_replace_field_switches_case_and_copies_nothing() {
    use crate::app::conversation::find_tests::copy;
    let folder = Folder::new();
    let mut window = window_of(editing(&folder, "Needle\nneedle\n"));
    let (modifiers, key) = REPLACE;
    press(&mut window, modifiers, key);
    type_text(&mut window, "needle");
    press(&mut window, NONE, Key::Tab);
    type_text(&mut window, "pin");
    press(&mut window, CMD, Key::A);
    assert_eq!(found(&window), "1 of 2");
    assert_eq!(copy(&mut window, Modifiers::ALT), None);
    assert_eq!(found(&window), "1 of 1");
    assert_eq!(copy(&mut window, NONE).as_deref(), Some("pin"));
}

#[test]
fn nothing_opens_over_a_file_without_a_text_to_search() {
    let folder = Folder::new();
    std::fs::write(folder.0.join("notes.md"), "# The title\n").unwrap();
    let image = image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 255]));
    image.save(folder.0.join("pic.png")).unwrap();
    for name in ["notes.md", "pic.png"] {
        let mut app = app(&folder);
        app.open_editor_file(folder.0.join(name));
        let mut window = window_of(app);
        if name == "notes.md" {
            click_on(&mut window, "Preview");
        }
        press(&mut window, CMD, Key::F);
        assert!(
            !window.state().conv.editor.followed.find.is_open(),
            "{name}"
        );
    }

    let mut app = app(&folder);
    assert!(app.open_diff_editor("a.rs", DiffSource::Staged, None));
    let mut window = window_of(app);
    press(&mut window, CMD, Key::F);
    let find = &window.state().conv.editor.followed.find;
    assert!(!find.is_open(), "both sides are Git's");
}

#[test]
fn without_room_for_the_bar_cmd_f_types_nothing_into_the_file_and_cmd_g_still_steps() {
    let folder = Folder::new();
    let mut window = window_of(editing(&folder, &long_text()));
    press(&mut window, CMD, Key::F);
    type_text(&mut window, "needle");
    press(&mut window, NONE, Key::Escape);
    click_line(&mut window, 3);
    window.set_size(egui::vec2(260.0, 500.0));
    window.run_steps(4);

    press(&mut window, CMD, Key::F);
    assert!(fields(&window).is_empty());
    type_text(&mut window, "x");
    assert_eq!(self::text(&window), long_text());
    for _ in 0..5 {
        press(&mut window, CMD, Key::G);
        assert!(current_match(&window).is_some());
    }
    window.set_size(egui::vec2(1100.0, 700.0));
    window.run_steps(4);
    assert_eq!(found(&window), "7 of 20");
}

#[test]
fn another_file_in_front_under_the_open_bar_is_searched_from_its_start_and_its_match_stays_clear() {
    let folder = Folder::new();
    let right = "ab ".repeat(25);
    let other = format!("\n\n\n\n{right}needle\nneedle\nneedle\n");
    std::fs::write(folder.0.join("other.rs"), &other).unwrap();
    let mut app = app(&folder);
    app.open_editor_file(folder.0.join("other.rs"));
    let first = app.front_tab().unwrap().0;
    std::fs::write(folder.0.join("text.rs"), long_text()).unwrap();
    app.open_editor_file(folder.0.join("text.rs"));
    let mut window = window_of(app);
    let (modifiers, key) = REPLACE;
    press(&mut window, modifiers, key);
    type_text(&mut window, "needle");
    press(&mut window, NONE, Key::Enter);
    assert_eq!(found(&window), "2 of 20");

    window.state_mut().show_tab(first);
    window.run_steps(4);
    assert_eq!(found(&window), "1 of 3");
    let (shown, card) = (current_match(&window).unwrap(), card(&window));
    assert!(!shown.intersects(card), "{shown:?} under {card:?}");
}

#[test]
fn closing_the_bar_moves_no_caret_in_another_file_that_came_to_the_front() {
    let escape = egui::Event::Key {
        key: Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: NONE,
    };
    for close in ["Escape", "the button"] {
        let folder = Folder::new();
        std::fs::write(folder.0.join("other.rs"), "one\nneedle\nneedle\n").unwrap();
        let mut app = app(&folder);
        app.open_editor_file(folder.0.join("other.rs"));
        let other = app.front_tab().unwrap().0;
        let mut window = window_of(app);
        click_line(&mut window, 0);
        std::fs::write(folder.0.join("text.rs"), long_text()).unwrap();
        open_in_front(&mut window, "text.rs");
        press(&mut window, CMD, Key::F);
        type_text(&mut window, "needle");
        press(&mut window, NONE, Key::Enter);
        assert_eq!(found(&window), "2 of 20");

        // The other file comes to the front in the frame before or after the one that closes it.
        if close == "Escape" {
            window.state_mut().show_tab(other);
            window.input_mut().events.push(escape.clone());
        } else {
            let at = close_button(&window, fields(&window)[0].rect()).center();
            window.hover_at(at);
            window.step();
            for pressed in [true, false] {
                window.input_mut().events.push(egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: NONE,
                });
                window.step();
            }
            window.state_mut().show_tab(other);
        }
        window.run_steps(4);
        assert!(fields(&window).is_empty(), "{close}");
        type_text(&mut window, "x");
        let expected = "xone\nneedle\nneedle\n";
        assert_eq!(self::text(&window), expected, "after {close}");
    }
}

#[test]
fn enter_in_the_frame_that_changes_the_query_steps_in_the_new_matches() {
    let folder = Folder::new();
    let mut window = window_of(editing(&folder, "one\nneedle\nneedle\nneedle\n"));
    press(&mut window, CMD, Key::F);
    type_and_enter(&mut window, "needle");
    assert_eq!(found(&window), "2 of 3");
}

#[test]
fn a_selection_of_up_to_1000_characters_becomes_the_query() {
    for (length, taken) in [(1000, true), (1001, false)] {
        let folder = Folder::new();
        // Two bytes for each.
        let line = "ă".repeat(length);
        let mut window = window_of(editing(&folder, &line));
        click_line(&mut window, 0);
        press(&mut window, CMD, Key::A);
        press(&mut window, CMD, Key::F);
        let expected = if taken { &*line } else { "" };
        assert!(query(&window) == expected, "{length}");
    }
}

#[test]
fn the_text_can_be_edited_while_the_bar_is_open() {
    let folder = Folder::new();
    let mut window = window_of(editing(&folder, "é needle é é\nneedle"));
    press(&mut window, CMD, Key::F);
    type_text(&mut window, "needle");
    press(&mut window, NONE, Key::Enter);
    assert_eq!(found(&window), "2 of 2");
    click_line(&mut window, 0);
    type_text(&mut window, "x");
    press(&mut window, NONE, Key::Backspace);
    press(&mut window, NONE, Key::Delete);
    assert_eq!(self::text(&window), " needle é é\nneedle");
    assert_eq!(found(&window), "2 of 2");
    press(&mut window, CMD, Key::A);
    press(&mut window, NONE, Key::Backspace);
    assert_eq!(self::text(&window), "");
    assert_eq!(found(&window), "No matches");
}
