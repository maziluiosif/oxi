//! The scroll bars drawn beside a text, a diff and a terminal, driven through the window.

use eframe::egui::{self, Rect, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;

use crate::app::OxiApp;
use crate::app::add_to_chat::tests::shortcut::whole_window;
use crate::app::add_to_chat::tests::{Folder, app};
use crate::app::layout::DiffSource;
use crate::ui::scrollbar::LANE;

type Window = Harness<'static, OxiApp>;

/// 300 lines, one of them too long for any window.
fn text() -> String {
    let mut text: String = (1..=300).map(|line| format!("line {line}\n")).collect();
    text.insert_str(0, &format!("{}\n", "wide ".repeat(200)));
    text
}

fn window(folder: &Folder, wrap: bool, minimap: bool, diff: bool) -> Window {
    std::fs::write(folder.0.join("long.txt"), text()).unwrap();
    let mut app = app(folder);
    app.conv.settings.editor.word_wrap = wrap;
    app.conv.settings.editor.minimap = minimap;
    app.open_editor_file(folder.0.join("long.txt"));
    if diff {
        app.preview_diff_beside("long.txt", DiffSource::Unsaved);
    }
    let mut window = whole_window(app);
    window.run_steps(5);
    window
}

/// The scroll bars in the last (rightmost) group: those standing, and those lying down.
fn bars(window: &Window) -> (Vec<Rect>, Vec<Rect>) {
    let text = texts(window).pop().unwrap();
    window
        .query_all_by_role(egui::accesskit::Role::ScrollBar)
        .map(|node| node.rect())
        .filter(|bar| bar.left() >= text.left() - 20.0 && bar.top() >= text.top() - 20.0)
        .partition(|bar| bar.height() > bar.width())
}

fn texts(window: &Window) -> Vec<Rect> {
    let mut rects: Vec<_> = window
        .query_all_by_role(egui::accesskit::Role::MultilineTextInput)
        .map(|node| node.rect())
        .collect();
    rects.sort_by(|a, b| a.left().total_cmp(&b.left()));
    rects
}

fn drag(window: &mut Window, from: egui::Pos2, to: egui::Pos2) {
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    for event in [
        egui::Event::PointerMoved(from),
        button(from, true),
        egui::Event::PointerMoved(to),
        button(to, false),
    ] {
        window.event(event);
        window.run_steps(2);
    }
}

fn galley_pos(window: &Window) -> egui::Pos2 {
    window.state().conv.editor.documents[0].tab.galley_pos
}

#[test]
fn an_editors_bar_has_its_own_lane_with_and_without_the_minimap() {
    for minimap in [true, false] {
        let folder = Folder::new();
        let mut window = window(&folder, true, minimap, false);
        let (standing, lying) = bars(&window);
        assert_eq!((standing.len(), lying.len()), (1, 0), "wrapped text fits");
        let bar = standing[0];
        assert_eq!(bar.width(), LANE);
        let top = galley_pos(&window);
        let x = bar.center().x;
        // From the handle's top end to the bottom of the bar, and back.
        drag(&mut window, pos2(x, bar.top() + 4.0), bar.center_bottom());
        let bottom = galley_pos(&window);
        assert!(bottom.y < top.y - 3000.0, "{minimap}: {top} {bottom}");
        drag(
            &mut window,
            pos2(x, bar.bottom() - 4.0),
            pos2(x, bar.top() - 50.0),
        );
        assert_eq!(galley_pos(&window), top, "{minimap}");
    }
}

#[test]
fn unwrapped_text_has_a_sideways_bar_under_it() {
    let folder = Folder::new();
    let mut window = window(&folder, false, true, false);
    let (standing, lying) = bars(&window);
    assert_eq!((standing.len(), lying.len()), (1, 1));
    let bar = lying[0];
    assert_eq!(bar.height(), LANE);
    assert!(standing[0].bottom() <= bar.top() + 0.5, "they don't cross");
    let start = galley_pos(&window);
    let y = bar.center().y;
    drag(&mut window, pos2(bar.left() + 4.0, y), bar.right_center());
    let end = galley_pos(&window);
    assert!(end.x < start.x - 500.0, "{start} {end}");
    assert_eq!(end.y, start.y);
}

#[test]
fn a_diffs_bar_is_beside_its_change_marks() {
    for wrap in [true, false] {
        let folder = Folder::new();
        let mut window = window(&folder, wrap, true, true);
        let (standing, lying) = bars(&window);
        assert_eq!((standing.len(), lying.len()), (1, usize::from(!wrap)));
        let bar = standing[0];
        assert_eq!(bar.width(), LANE);
        let shown = |window: &Window| {
            let mut documents = window.state().conv.editor.documents.iter();
            documents
                .find_map(|d| d.tab.diff.as_ref())
                .unwrap()
                .scrolled()
        };
        assert_eq!(shown(&window), 0.0);
        let x = bar.center().x;
        drag(&mut window, pos2(x, bar.top() + 4.0), bar.center_bottom());
        assert!(shown(&window) > 3000.0, "{}", shown(&window));
    }
}
