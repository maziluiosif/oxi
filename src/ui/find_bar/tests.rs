//! The bar over a pane of nothing, with everything a surface can ask for: what it shows, and what
//! it tells its surface.

use eframe::egui::{self, Key, Modifiers, Rect, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

use super::*;

const NONE: Modifiers = Modifiers::NONE;

/// A surface with a bar over `pane`. It has 12 matches of every query, and stands on the third.
struct Surface {
    pane: Rect,
    find: FindBarState,
    count: FindCount,
    regex: bool,
    case_sensitive: bool,
    whole_word: bool,
    tools: bool,
    replace: bool,
    at_bottom: bool,
    rect: Option<Rect>,
    /// What the bar told, in order.
    told: Vec<String>,
}

impl Surface {
    fn new(width: f32) -> Self {
        let mut find = FindBarState::default();
        find.open(&egui::Context::default(), Some("query".into()));
        Self {
            pane: Rect::from_min_size(pos2(40.0, 30.0), vec2(width, 300.0)),
            find,
            count: FindCount::Matches {
                current: 2,
                total: 12,
            },
            regex: false,
            case_sensitive: false,
            whole_word: false,
            tools: false,
            replace: false,
            at_bottom: false,
            rect: None,
            told: Vec::new(),
        }
    }

    fn show(&mut self, ctx: &egui::Context) {
        let told = FindBar {
            id: egui::Id::new("bar"),
            hint: "Find",
            pane: self.pane,
            count: self.count,
            options: &mut [
                FindOption::regex(&mut self.regex),
                FindOption::case_sensitive(&mut self.case_sensitive),
                FindOption::whole_word(&mut self.whole_word),
                FindOption {
                    label: ToggleLabel::Icon(ICON_TERMINAL),
                    name: "Include tool outputs",
                    key: None,
                    on: &mut self.tools,
                },
            ],
            replace: self.replace,
            at_bottom: self.at_bottom,
        }
        .show(ctx, &mut self.find);
        self.rect = told.rect;
        let mut tell = |what: &str| self.told.push(what.to_owned());
        if told.changed {
            tell("changed");
        }
        match told.step {
            Some(true) => tell("next"),
            Some(false) => tell("previous"),
            None => {}
        }
        if told.replace {
            tell("replace");
        }
        if told.replace_all {
            tell("replace all");
        }
        if told.close {
            tell("close");
        }
    }
}

type Window = Harness<'static, Surface>;

fn window(surface: Surface) -> Window {
    let mut window = Harness::builder()
        .with_size(vec2(900.0, 400.0))
        .build_ui_state(
            |ui, surface: &mut Surface| match ui.ctx().cumulative_frame_nr() {
                0 => crate::theme::apply_theme(ui.ctx(), "dark"),
                1 | 2 => {}
                _ => surface.show(ui.ctx()),
            },
            surface,
        );
    window.run_steps(8);
    window
}

fn has(window: &Window, label: &str) -> bool {
    window.query_by_label(label).is_some()
}

fn click(window: &mut Window, label: &str) {
    window.get_by_label(label).click();
    window.run_steps(3);
}

fn press(window: &mut Window, modifiers: Modifiers, key: Key) {
    window.key_press_modifiers(modifiers, key);
    window.run_steps(3);
}

fn type_text(window: &mut Window, text: &str) {
    window.event(egui::Event::Text(text.to_owned()));
    window.run_steps(3);
}

/// What the bar told since the last look.
fn told(window: &mut Window) -> Vec<String> {
    std::mem::take(&mut window.state_mut().told)
}

fn is_on(window: &Window, label: &str) -> bool {
    let toggled = window.get_by_label(label).accesskit_node().toggled();
    toggled == Some(egui::accesskit::Toggled::True)
}

/// The query field and, while it shows, the Replace field: where each is and what it holds.
fn fields(window: &Window) -> Vec<(Rect, String)> {
    let fields = window.query_all_by_role(egui::accesskit::Role::TextInput);
    let mut fields: Vec<_> = fields
        .map(|field| (field.rect(), field.value().unwrap_or_default()))
        .collect();
    fields.sort_by(|a, b| a.0.top().total_cmp(&b.0.top()));
    fields
}

/// Which of [`fields`] has the keys.
fn focused(window: &Window) -> Option<usize> {
    let fields = fields(window);
    let node = window.query_all_by_role(egui::accesskit::Role::TextInput);
    let focused = node
        .filter(|field| field.is_focused())
        .map(|field| field.rect())
        .next()?;
    fields.iter().position(|(rect, _)| *rect == focused)
}

/// Where each thing the bar paints shows.
fn painted(window: &Window) -> Vec<Rect> {
    let shapes = window.output().shapes.iter();
    let shown = shapes.map(|clipped| {
        let bounds = clipped.shape.visual_bounding_rect();
        bounds.intersect(clipped.clip_rect)
    });
    shown.filter(|rect| rect.is_positive()).collect()
}

#[test]
fn as_the_pane_narrows_the_field_shrinks_then_the_options_fold_then_the_count_goes() {
    // Each step, with the widest and the narrowest the text's room gets in it.
    let mut steps: Vec<(&str, f32, f32)> = Vec::new();
    for width in (60..=800).rev().step_by(4) {
        let window = window(Surface::new(width as f32));
        let pane = window.state().pane;
        for rect in painted(&window) {
            assert!(pane.contains_rect(rect), "{rect:?} outside of {pane:?}");
        }
        let options = has(&window, "Regular expression");
        let count = has(&window, "3 of 12");
        let buttons = ["Previous match", "Next match", "Close"].map(|name| has(&window, name));
        let step = match (options, has(&window, "Search options"), count, buttons) {
            (true, false, true, [true, true, true]) => "all",
            (false, true, true, [true, true, true]) => "folded",
            (false, true, false, [true, true, true]) => "no count",
            (false, false, false, [false, false, false]) => "gone",
            other => panic!("{other:?} at {width}"),
        };
        let field = window.query_by_role(egui::accesskit::Role::TextInput);
        let text = field.map_or(0.0, |field| field.rect().width());
        assert_eq!(text > 0.0, step != "gone");
        match steps.last_mut() {
            Some((last, _, narrowest)) if *last == step => *narrowest = text,
            _ => steps.push((step, text, text)),
        }
    }
    let names: Vec<_> = steps.iter().map(|(name, ..)| *name).collect();
    assert_eq!(names, ["all", "folded", "no count", "gone"]);
    for (name, widest, narrowest) in &steps[..3] {
        assert!(narrowest < widest, "the field shrinks first: {name}");
    }
}

/// Too narrow for the options.
const FOLDED: f32 = 340.0;

#[test]
fn folded_options_are_in_a_menu_whose_button_is_tinted_while_any_is_on() {
    let mut window = window(Surface::new(FOLDED));
    assert!(!is_on(&window, "Search options"));
    click(&mut window, "Search options");
    assert!(!is_on(&window, "Regular expression"));
    click(&mut window, "Regular expression");
    assert!(window.state().regex);
    click(&mut window, "Include tool outputs");
    assert!(window.state().tools, "the menu stays open");
    assert!(is_on(&window, "Search options"));
    assert_eq!(told(&mut window), ["changed", "changed"]);

    press(&mut window, NONE, Key::Escape);
    assert!(
        !has(&window, "Regular expression"),
        "Escape closes the menu"
    );
    assert_eq!(told(&mut window), [""; 0]);
    assert_eq!(focused(&window), Some(0));
    press(&mut window, NONE, Key::Escape);
    assert_eq!(told(&mut window), ["close"], "and then the bar");
}

#[test]
fn the_options_menu_stays_inside_the_pane() {
    for width in [FOLDED, 230.0] {
        let mut window = window(Surface::new(width));
        click(&mut window, "Search options");
        let pane = window.state().pane;
        for option in ["Regular expression", "Include tool outputs"] {
            let row = window.get_by_label(option).rect();
            assert!(pane.contains_rect(row), "{row:?} outside of {pane:?}");
        }
    }
}

#[test]
fn a_surface_that_takes_escape_itself_closes_the_menu_first() {
    let mut window = window(Surface::new(FOLDED));
    click(&mut window, "Search options");
    let ctx = window.ctx.clone();
    assert!(window.state_mut().find.close_menu(&ctx));
    window.run_steps(3);
    assert!(!has(&window, "Regular expression"));
    assert!(
        !window.state_mut().find.close_menu(&ctx),
        "nothing to close"
    );
}

#[test]
fn an_options_shortcut_works_while_the_bar_has_the_keys_and_only_then() {
    let mods = if cfg!(target_os = "macos") {
        Modifiers::MAC_CMD | Modifiers::COMMAND | Modifiers::ALT
    } else {
        Modifiers::ALT
    };
    for width in [800.0, FOLDED] {
        let mut window = window(Surface::new(width));
        assert!(window.state().find.has_focus());
        press(&mut window, mods, Key::R);
        press(&mut window, mods, Key::W);
        press(&mut window, mods, Key::W);
        press(&mut window, mods, Key::C);
        let on = |window: &Window| {
            let surface = window.state();
            (surface.regex, surface.case_sensitive, surface.whole_word)
        };
        assert_eq!(on(&window), (true, true, false));
        assert_eq!(told(&mut window), ["changed"; 4]);

        window.ctx.memory_mut(|memory| memory.stop_text_input());
        window.run_steps(2);
        assert!(!window.state().find.has_focus());
        press(&mut window, mods, Key::R);
        assert_eq!(on(&window), (true, true, false));
        assert_eq!(told(&mut window), [""; 0]);
    }
}

#[test]
fn the_chevron_shows_where_replace_works_and_opens_a_row_aligned_under_the_query() {
    let mut without = window(Surface::new(800.0));
    assert!(!has(&without, "Show Replace"));
    without.state_mut().find.replace_open = true;
    without.run_steps(2);
    assert_eq!(fields(&without).len(), 1);

    let mut window = window(Surface {
        replace: true,
        ..Surface::new(800.0)
    });
    assert_eq!(fields(&window).len(), 1);
    let closed = (
        window.state().rect.unwrap(),
        window.state().find.clearance(),
    );
    click(&mut window, "Show Replace");
    let [(query, _), (replacement, _)] = &fields(&window)[..] else {
        panic!("two fields")
    };
    assert_eq!(query.left(), replacement.left());
    assert!(replacement.top() > query.bottom());
    assert_eq!(focused(&window), Some(1));
    let open = (
        window.state().rect.unwrap(),
        window.state().find.clearance(),
    );
    assert_eq!(open.0.top(), closed.0.top(), "it grows down");
    assert_eq!(open.0.height() - closed.0.height(), open.1 - closed.1);
    let reaches = window.state().pane.top() + open.1;
    assert!(reaches > open.0.bottom());

    click(&mut window, "Hide Replace");
    assert_eq!(fields(&window).len(), 1);
    assert_eq!(focused(&window), Some(0));
}

#[test]
fn the_replace_row_tells_replace_and_replace_all_and_tab_moves_between_the_fields() {
    let mut window = window(Surface {
        replace: true,
        ..Surface::new(800.0)
    });
    window.state_mut().find.replace_open = true;
    window.run_steps(2);
    press(&mut window, NONE, Key::Tab);
    assert_eq!(focused(&window), Some(1));
    type_text(&mut window, "answer");
    assert_eq!(window.state().find.replacement, "answer");
    assert_eq!(told(&mut window), [""; 0], "not a new search");

    let all = if cfg!(target_os = "macos") {
        Modifiers::MAC_CMD | Modifiers::COMMAND | Modifiers::ALT
    } else {
        Modifiers::CTRL | Modifiers::COMMAND | Modifiers::ALT
    };
    press(&mut window, NONE, Key::Enter);
    press(&mut window, all, Key::Enter);
    assert_eq!(told(&mut window), ["replace", "replace all"]);
    assert_eq!(focused(&window), Some(1), "the keys stay");
    click(&mut window, "Replace");
    click(&mut window, "Replace all");
    assert_eq!(told(&mut window), ["replace", "replace all"]);

    let ctx = window.ctx.clone();
    window.state_mut().find.open(&ctx, None);
    window.run_steps(2);
    for (modifiers, field) in [
        (NONE, 1),
        (NONE, 0),
        (Modifiers::SHIFT, 1),
        (Modifiers::SHIFT, 0),
    ] {
        press(&mut window, modifiers, Key::Tab);
        assert_eq!(focused(&window), Some(field));
    }
    press(&mut window, NONE, Key::Enter);
    assert_eq!(told(&mut window), ["next"], "from the query field");
}

#[test]
fn without_matches_the_buttons_are_off_and_an_invalid_pattern_says_so_on_a_red_field() {
    let mut window = window(Surface {
        replace: true,
        ..Surface::new(800.0)
    });
    window.state_mut().find.replace_open = true;
    window.run_steps(2);
    let buttons = ["Previous match", "Next match", "Replace", "Replace all"];
    let disabled = |window: &Window| {
        buttons.map(|name| window.get_by_label(name).accesskit_node().is_disabled())
    };
    let red_borders = |window: &Window| {
        let shapes = window.output().shapes.iter();
        let red = shapes.filter(|clipped| {
            matches!(&clipped.shape, egui::Shape::Rect(shape) if shape.stroke.color == c_error_stroke())
        });
        red.count()
    };
    assert_eq!(disabled(&window), [false; 4]);

    window.state_mut().count = FindCount::Matches {
        current: 0,
        total: 0,
    };
    window.run_steps(2);
    assert!(has(&window, "No matches"));
    assert_eq!((disabled(&window), red_borders(&window)), ([true; 4], 0));

    window.state_mut().count = FindCount::InvalidPattern;
    window.run_steps(2);
    assert!(has(&window, "Invalid pattern"));
    assert_eq!((disabled(&window), red_borders(&window)), ([true; 4], 1));

    window.state_mut().find.query.clear();
    window.run_steps(2);
    assert!(
        !has(&window, "Invalid pattern"),
        "an empty query shows none"
    );
    assert_eq!(red_borders(&window), 0);
}

#[test]
fn at_the_bottom_the_bar_keeps_the_same_gap_and_a_pane_too_low_for_two_rows_shows_one() {
    let mut window = window(Surface {
        replace: true,
        ..Surface::new(800.0)
    });
    window.state_mut().find.replace_open = true;
    window.run_steps(2);
    let (pane, top) = (window.state().pane, window.state().rect.unwrap());
    window.state_mut().at_bottom = true;
    window.run_steps(2);
    let bottom = window.state().rect.unwrap();
    assert_eq!(bottom.size(), top.size());
    assert_eq!(pane.bottom() - bottom.bottom(), top.top() - pane.top());
    assert_eq!(bottom.right(), top.right());
    assert!(bottom.contains_rect(fields(&window)[1].0));

    for (height, rows) in [(80.0, 1), (40.0, 0)] {
        window.state_mut().pane = pane.with_max_y(pane.top() + height);
        window.run_steps(3);
        assert_eq!(fields(&window).len(), rows, "{height} high");
        assert_eq!(window.state().rect.is_some(), rows > 0);
    }
}
