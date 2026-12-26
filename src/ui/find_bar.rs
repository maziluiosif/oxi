//! The find bar: a card that floats at the top right of the pane it searches, over what is there,
//! so opening it moves nothing. It draws, and tells what the user did. What is searched, the
//! matches and the stepping are the surface's.
//!
//! A surface keeps a [`FindBarState`] and shows a [`FindBar`] with it every frame, after its
//! content.

use std::sync::Arc;

use eframe::egui::{self, Align2, CornerRadius, FontId, Key, Modifiers, Rect, Response, Sense, Ui};

use crate::text_find::{FindOptions, InvalidPattern};
use crate::theme::*;
use crate::ui::chrome::{
    icon_button_plain_enabled, keyboard_focus_ring, menu_item_row, paint_icon_glyph, popup_frame,
};

const CARD_W: f32 = 420.0;
const CARD_MARGIN: egui::Margin = egui::Margin::symmetric(8, 6);
const BORDER: f32 = 1.0;
/// Between the card and the edges of its pane.
const PANE_GAP: f32 = SPACE_SM;
const ROW_H: f32 = CONTROL_HEIGHT;
const ROW_GAP: f32 = 6.0;
/// What is right of the fields: three buttons, each with the gap before it.
const BUTTONS_W: f32 = 3.0 * BUTTON_STEP;
const BUTTON_STEP: f32 = ROW_H + SPACE_XS;
/// Side of the chevron and of a toggle inside the field.
pub const TOGGLE: f32 = 22.0;
const TOGGLE_STEP: f32 = TOGGLE + 2.0;
const CHEVRON_W: f32 = TOGGLE + SPACE_XS;
/// Room for the count, enough for "Invalid pattern", so nothing moves as the count changes.
const COUNT_W: f32 = 84.0;
const TEXT_PAD: f32 = 8.0;
/// The field gives up the options, then the count, to keep this much for the text.
const TEXT_ROOM: f32 = 72.0;
/// The least room for the text that the bar is of use with.
const TEXT_MIN: f32 = 32.0;
/// The menu the options are in when they are folded.
const MENU_W: f32 = 230.0;

/// An option's shortcut is this with its key, and what it is called before the key.
const OPTION_KEYS: (Modifiers, &str) = if cfg!(target_os = "macos") {
    (Modifiers::MAC_CMD.plus(Modifiers::ALT), "⌥⌘")
} else {
    (Modifiers::ALT, "Alt+")
};
const REPLACE_ALL_KEYS: (Modifiers, &str) = if cfg!(target_os = "macos") {
    (Modifiers::MAC_CMD.plus(Modifiers::ALT), "⌥⌘Enter")
} else {
    (Modifiers::CTRL.plus(Modifiers::ALT), "Ctrl+Alt+Enter")
};

/// A find bar's own state, which its surface keeps between frames. Closing the bar keeps the
/// query and the replacement for the next time it opens.
#[derive(Default)]
pub struct FindBarState {
    pub query: String,
    pub replacement: String,
    /// Show the Replace row, where the surface can replace.
    pub replace_open: bool,
    open: bool,
    /// The field that gets the keys when next drawn.
    take_focus: Option<Field>,
    has_focus: bool,
    /// The frame the bar was last drawn or opened in. `None` when its pane had no room for it.
    drawn_in: Option<u64>,
    /// The options' menu, while it is open.
    menu: Option<egui::Id>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    /// With the query selected.
    Query,
    Replacement,
}

impl FindBarState {
    /// Opens the bar with the keys in the query field and the query selected. `query` replaces
    /// the last one.
    pub fn open(&mut self, ctx: &egui::Context, query: Option<String>) {
        if let Some(query) = query {
            self.query = query;
        }
        self.open = true;
        // Keys pressed right after the ones that open it are for the bar already.
        self.drawn_in = Some(ctx.cumulative_frame_nr());
        self.take_focus = Some(Field::Query);
    }

    pub fn close(&mut self) {
        self.open = false;
        self.take_focus = None;
        self.has_focus = false;
        self.menu = None;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Whether the open bar shows, as of the last frame. It doesn't while its pane has no room for
    /// it, nor while its surface isn't drawn, like a tab behind another.
    pub fn is_drawn(&self, ctx: &egui::Context) -> bool {
        let frame = ctx.cumulative_frame_nr();
        self.open && self.drawn_in.is_some_and(|drawn| drawn + 1 >= frame)
    }

    /// Whether the open bar shows whenever its surface does: its pane had room for it.
    pub fn has_room(&self) -> bool {
        self.open && self.drawn_in.is_some()
    }

    /// Whether something in the bar had the keys when it was last drawn.
    pub fn has_focus(&self) -> bool {
        self.has_focus
    }

    /// Escape, for a surface that [takes](take_escape) it before the bar is drawn: closes the
    /// options' menu if that is open, else the bar. Whether it closed the bar.
    pub fn escape(&mut self, ctx: &egui::Context) -> bool {
        let Some(menu) = self.menu.take() else {
            self.close();
            return true;
        };
        egui::Popup::close_id(ctx, menu);
        false
    }

    /// How far down from its pane's top the open bar reaches, and a gap: a match shown lower than
    /// that is clear of it.
    pub fn clearance(&self) -> f32 {
        PANE_GAP + card_height(self.replace_open) + PANE_GAP
    }

    /// What the open bar takes of `pane` at its top, with the gap around it: what shows beside
    /// that is clear of it too.
    pub fn top_area(&self, pane: Rect) -> Rect {
        let width = card_width(pane) + 2.0 * PANE_GAP;
        let left_bottom = egui::pos2(pane.right() - width, pane.top() + self.clearance());
        Rect::from_two_pos(left_bottom, pane.right_top())
    }
}

/// What the count says. An empty query has none, whatever this is.
#[derive(Clone, Copy)]
pub enum FindCount {
    /// `current` counts from 0.
    Matches { current: usize, total: usize },
    /// The query is no regular expression.
    InvalidPattern,
}

impl FindCount {
    /// Of a search that is `invalid`, or is at match `current` of `total`.
    pub fn new(invalid: bool, current: usize, total: usize) -> Self {
        if invalid {
            Self::InvalidPattern
        } else {
            Self::Matches { current, total }
        }
    }
}

/// A toggle inside the query field.
pub struct FindOption<'a> {
    pub label: ToggleLabel,
    /// Its tooltip, and what screen readers call it.
    pub name: &'static str,
    /// Switches it with ⌥⌘ (Alt off macOS) while the bar has the keys.
    pub key: Option<Key>,
    pub on: &'a mut bool,
}

impl<'a> FindOption<'a> {
    /// The toggles that every surface has.
    pub(crate) fn all(options: &'a mut FindOptions) -> [Self; 3] {
        [
            Self {
                label: ToggleLabel::Text(".*"),
                name: "Regular expression",
                key: Some(Key::R),
                on: &mut options.regex,
            },
            Self {
                label: ToggleLabel::Text("Aa"),
                name: "Case sensitive",
                key: Some(Key::C),
                on: &mut options.case_sensitive,
            },
            Self {
                label: ToggleLabel::Word,
                name: "Whole word",
                key: Some(Key::W),
                on: &mut options.whole_word,
            },
        ]
    }
}

impl FindOption<'_> {
    fn shortcut(&self) -> Option<String> {
        self.key.map(|key| format!("{}{key:?}", OPTION_KEYS.1))
    }
}

/// One frame of a find bar.
pub struct FindBar<'a> {
    /// The same every frame, and no other bar's: two panes can each show one.
    pub id: egui::Id,
    /// Shown in the empty query field.
    pub hint: &'a str,
    /// Where the bar may draw: the surface without its scroll bar.
    pub pane: Rect,
    pub count: FindCount,
    pub options: &'a mut [FindOption<'a>],
    /// Whether the surface can replace: shows the chevron that opens the Replace row.
    pub replace: bool,
    /// At the bottom right instead, while the current match is too far up to scroll clear.
    pub at_bottom: bool,
}

/// What the user did in the bar this frame. The bar reports a step or a replace also when there
/// are no matches.
#[derive(Default)]
pub struct FindBarResponse {
    /// The query or an option changed: a new search.
    pub changed: bool,
    /// To the next match (`true`) or the previous one.
    pub step: Option<bool>,
    pub replace: bool,
    pub replace_all: bool,
    /// The surface closes the bar ([`FindBarState::close`]) and takes the keys back.
    pub close: bool,
    /// Where the bar is. `None` while it is closed, or its pane has no room for it.
    pub rect: Option<Rect>,
}

fn card_width(pane: Rect) -> f32 {
    (pane.width() - 2.0 * PANE_GAP).min(CARD_W)
}

fn card_height(replace_row: bool) -> f32 {
    let rows = if replace_row { ROW_H + ROW_GAP } else { 0.0 } + ROW_H;
    CARD_MARGIN.sum().y + 2.0 * BORDER + rows
}

/// How the bar makes do with its pane.
#[derive(Clone, Copy)]
struct Fit {
    card: egui::Vec2,
    /// The options are in a menu behind one button.
    folded: bool,
    /// The room for the count, if it shows.
    count_w: Option<f32>,
    replace_row: bool,
}

impl FindBar<'_> {
    /// `None` when not even the buttons and a little text fit.
    fn fit(&self, count_w: f32, replace_open: bool) -> Option<Fit> {
        let room = self.pane.height() - 2.0 * PANE_GAP;
        let replace_row = self.replace && replace_open && card_height(true) <= room;
        let card = egui::vec2(card_width(self.pane), card_height(replace_row));
        if card.y > room {
            return None;
        }
        let chevron = if self.replace { CHEVRON_W } else { 0.0 };
        let field_w = card.x - CARD_MARGIN.sum().x - 2.0 * BORDER - chevron - BUTTONS_W;
        let fits = |folded: bool, count_w: Option<f32>, text: f32| {
            let fit = Fit {
                card,
                folded,
                count_w,
                replace_row,
            };
            let inside = fit.inside_right(self.options.len()) + TEXT_PAD;
            (field_w - inside >= text).then_some(fit)
        };
        // One option takes no more room than the button it would be behind.
        let foldable = self.options.len() > 1;
        fits(false, Some(count_w), TEXT_ROOM)
            .or_else(|| fits(foldable, Some(count_w), TEXT_ROOM))
            .or_else(|| fits(foldable, None, TEXT_MIN))
    }

    /// Draws the bar while `state` has it open and its pane has room for it.
    pub fn show(self, ctx: &egui::Context, state: &mut FindBarState) -> FindBarResponse {
        let mut response = FindBarResponse::default();
        if !state.open {
            return response;
        }
        let count = self.count_galley(ctx, &state.query);
        let count_w = count.as_ref().map_or(0.0, |count| count.size().x);
        let count_w = (count_w + 2.0 * SPACE_XS).max(COUNT_W);
        let Some(fit) = self.fit(count_w, state.replace_open) else {
            // Not later either, when the pane gets wider and the keys are elsewhere.
            state.take_focus = None;
            state.has_focus = false;
            state.drawn_in = None;
            return response;
        };
        state.drawn_in = Some(ctx.cumulative_frame_nr());
        let pane = self.pane.shrink(PANE_GAP);
        let corner = if self.at_bottom {
            Align2::RIGHT_BOTTOM
        } else {
            Align2::RIGHT_TOP
        };
        let card = corner.align_size_within_rect(fit.card, pane);
        response.rect = Some(card);
        egui::Area::new(self.id)
            .order(egui::Order::Foreground)
            .fixed_pos(card.min)
            // Also clips what it draws.
            .constrain_to(self.pane)
            .show(ctx, |ui| {
                let layer = ui.layer_id();
                ctx.data_mut(|data| data.insert_temp(bar_layer_mark(layer), ()));
                egui::Frame::new()
                    .fill(c_bg_elevated())
                    .stroke(egui::Stroke::new(BORDER, c_border()))
                    .corner_radius(RADIUS_CARD)
                    .shadow(ui.visuals().popup_shadow)
                    .inner_margin(CARD_MARGIN)
                    .show(ui, |ui| {
                        let inner = fit.card - CARD_MARGIN.sum() - egui::Vec2::splat(2.0 * BORDER);
                        let (inner, _) = ui.allocate_exact_size(inner, Sense::hover());
                        self.contents(ui, inner, fit, count, state, &mut response);
                    });
            });
        response
    }

    /// The count for `query`, laid out.
    fn count_galley(&self, ctx: &egui::Context, query: &str) -> Option<Arc<egui::Galley>> {
        if query.is_empty() {
            return None;
        }
        let (text, color) = match self.count {
            FindCount::Matches { total: 0, .. } => ("No matches".to_owned(), c_error_fg()),
            FindCount::Matches { current, total } => {
                (format!("{} of {total}", current + 1), c_text_faint())
            }
            FindCount::InvalidPattern => (InvalidPattern.to_string(), c_error_fg()),
        };
        let font = FontId::proportional(FS_TINY);
        Some(ctx.fonts_mut(|fonts| fonts.layout_no_wrap(text, font, color)))
    }

    fn contents(
        self,
        ui: &mut Ui,
        inner: Rect,
        fit: Fit,
        count: Option<Arc<egui::Galley>>,
        state: &mut FindBarState,
        response: &mut FindBarResponse,
    ) {
        let query_id = self.id.with("query");
        let replacement_id = self.id.with("replacement");
        let found = matches!(self.count, FindCount::Matches { total: 1.., .. });
        let invalid = matches!(self.count, FindCount::InvalidPattern) && !state.query.is_empty();
        // Where things are in the row whose top is `top`.
        let field_left = inner.left() + if self.replace { CHEVRON_W } else { 0.0 };
        let field_right = inner.right() - BUTTONS_W;
        let field_at =
            |top: f32| Rect::from_x_y_ranges(field_left..=field_right, top..=top + ROW_H);
        let button_at = |top: f32, slot: usize| {
            let left = field_right + SPACE_XS + slot as f32 * BUTTON_STEP;
            Rect::from_min_size(egui::pos2(left, top), egui::Vec2::splat(ROW_H))
        };
        let small_at = |left: f32| {
            let left = egui::pos2(left, inner.top() + ROW_H / 2.0);
            Align2::LEFT_CENTER.anchor_size(left, egui::Vec2::splat(TOGGLE))
        };
        // The field that gets the keys once all is drawn.
        let mut keys_to = None;
        // The Replace row was asked for, and shows from the next frame.
        let mut open_row = false;
        let mut buttons = Vec::new();

        if state.menu.is_some() && ui.input_mut(take_escape) {
            state.escape(ui.ctx());
            keys_to = Some(query_id);
        }
        if self.replace {
            let chevron = replace_chevron(ui, small_at(inner.left()), state.replace_open);
            if chevron.clicked() {
                state.replace_open = !state.replace_open;
                if state.replace_open {
                    open_row = true;
                } else {
                    keys_to = Some(query_id);
                }
            }
            buttons.push(chevron);
        }

        if state.take_focus == Some(Field::Query) {
            select_all(ui.ctx(), query_id, &state.query);
            // A surface that let go of the keys has not seen what is typed in this very frame:
            // that goes to the field already.
            ui.memory_mut(|memory| {
                if memory.focused().is_none() {
                    memory.request_focus(query_id);
                }
            });
        }
        let options_left = field_right - fit.options_w(self.options.len());
        let query = query_field(
            ui,
            field_at(inner.top()),
            query_id,
            &mut state.query,
            self.hint,
            fit.inside_right(self.options.len()),
            invalid,
        );
        response.changed |= query.changed();
        if let Some(count) = count.filter(|_| fit.count_w.is_some()) {
            let right = egui::pos2(options_left - SPACE_XS, inner.top() + ROW_H / 2.0);
            let rect = Align2::RIGHT_CENTER.anchor_size(right, count.size());
            ui.put(rect, egui::Label::new(count).selectable(false));
        }

        if fit.folded {
            let menu_id = self.id.with("options");
            let button = small_at(options_left);
            let menu = options_menu(ui, button, inner, menu_id, self.options);
            if menu.button.clicked() || menu.toggled {
                keys_to = Some(query_id);
            }
            response.changed |= menu.toggled;
            state.menu = egui::Popup::is_id_open(ui.ctx(), menu_id).then_some(menu_id);
            buttons.push(menu.button);
        } else {
            state.menu = None;
            let toggles = option_toggles(ui, field_at(inner.top()), self.options);
            if toggles.iter().any(Response::clicked) {
                response.changed = true;
                keys_to = Some(query_id);
            }
            buttons.extend(toggles);
        }

        let steps = [
            (ICON_ARROW_UP, "Previous match", "Shift+Enter", false),
            (ICON_ARROW_DOWN, "Next match", "Enter", true),
        ];
        for (slot, (icon, name, keys, forward)) in steps.into_iter().enumerate() {
            let rect = button_at(inner.top(), slot);
            let button = icon_button(ui, rect, icon, name, Some(keys), found);
            if button.clicked() {
                response.step = Some(forward);
                keys_to = Some(query_id);
            }
            buttons.push(button);
        }
        let rect = button_at(inner.top(), 2);
        let close = icon_button(ui, rect, ICON_CLOSE, "Close", Some("Esc"), true);
        response.close |= close.clicked();
        buttons.push(close);

        let replacement = fit.replace_row.then(|| {
            let top = inner.top() + ROW_H + ROW_GAP;
            let field = query_field(
                ui,
                field_at(top),
                replacement_id,
                &mut state.replacement,
                "Replace",
                0.0,
                false,
            );
            let all_keys = Some(REPLACE_ALL_KEYS.1);
            let one = (
                ICON_REPLACE,
                "Replace",
                Some("Enter"),
                &mut response.replace,
            );
            let all = (
                ICON_REPLACE_ALL,
                "Replace all",
                all_keys,
                &mut response.replace_all,
            );
            for (slot, (icon, name, keys, told)) in [one, all].into_iter().enumerate() {
                let button = icon_button(ui, button_at(top, slot), icon, name, keys, found);
                if button.clicked() {
                    *told = true;
                    keys_to = Some(replacement_id);
                }
                buttons.push(button);
            }
            field
        });

        // The keys. A single-line field lets go of them on Enter, before this.
        let had_keys = |widget: &Response| widget.has_focus() || widget.lost_focus();
        if had_keys(&query) {
            let shift = ui.input(|input| input.modifiers.shift);
            if ui.input_mut(take_enter) {
                response.step = Some(!shift);
                keys_to = Some(query_id);
            }
        }
        if let Some(replacement) = &replacement {
            if had_keys(replacement) {
                let all = |input: &mut egui::InputState| {
                    input.consume_key(REPLACE_ALL_KEYS.0, Key::Enter)
                };
                if ui.input_mut(all) {
                    response.replace_all = true;
                    keys_to = Some(replacement_id);
                } else if ui.input_mut(take_enter) {
                    response.replace = true;
                    keys_to = Some(replacement_id);
                }
            }
            // Between the fields, instead of through every button.
            let take_tab = |input: &mut egui::InputState| {
                input.consume_key(Modifiers::SHIFT, Key::Tab)
                    || input.consume_key(Modifiers::NONE, Key::Tab)
            };
            if query.has_focus() && ui.input_mut(take_tab) {
                keys_to = Some(replacement_id);
            } else if replacement.has_focus() && ui.input_mut(take_tab) {
                keys_to = Some(query_id);
            }
        }
        // Everything that can have the keys, and whether it is a field.
        let mut widgets: Vec<_> = buttons.into_iter().map(|button| (button, false)).collect();
        widgets.push((query, true));
        widgets.extend(replacement.map(|field| (field, true)));
        if widgets.iter().any(|(widget, _)| had_keys(widget)) {
            for option in self.options.iter_mut() {
                let pressed = |input: &mut egui::InputState| {
                    let key = option.key;
                    key.is_some_and(|key| input.consume_key(OPTION_KEYS.0, key))
                };
                if ui.input_mut(pressed) {
                    *option.on = !*option.on;
                    response.changed = true;
                }
            }
            response.close |= ui.input_mut(take_escape);
        }

        match state.take_focus.take() {
            Some(Field::Query) => keys_to = Some(query_id),
            Some(Field::Replacement) if fit.replace_row => keys_to = Some(replacement_id),
            Some(Field::Replacement) | None => {}
        }
        if open_row {
            state.take_focus = Some(Field::Replacement);
            ui.ctx().request_repaint();
        }
        if let Some(field) = keys_to {
            ui.memory_mut(|memory| memory.request_focus(field));
        }
        for (widget, is_field) in &widgets {
            // egui takes the keys from what has them on Escape before anything is drawn, and an
            // approval card drawn before the bar would take the Escape for its own.
            let keeps = egui::EventFilter {
                tab: *is_field && fit.replace_row,
                horizontal_arrows: *is_field,
                vertical_arrows: *is_field,
                escape: true,
            };
            ui.memory_mut(|memory| memory.set_focus_lock_filter(widget.id, keeps));
        }
        state.has_focus = keys_to.is_some() || widgets.iter().any(|(widget, _)| widget.has_focus());
    }
}

impl Fit {
    /// The room `options` take at the field's right edge.
    fn options_w(self, options: usize) -> f32 {
        options_width(if self.folded { 1 } else { options })
    }

    /// The room everything inside the field takes there.
    fn inside_right(self, options: usize) -> f32 {
        self.options_w(options) + self.count_w.unwrap_or(0.0)
    }
}

struct OptionsMenu {
    button: Response,
    /// An option was switched.
    toggled: bool,
}

/// The button the options are behind in a narrow pane, tinted while any is on, and its menu, no
/// wider than the bar's `inner` so it stays in the pane too.
fn options_menu(
    ui: &mut Ui,
    rect: Rect,
    inner: Rect,
    id: egui::Id,
    options: &mut [FindOption],
) -> OptionsMenu {
    let any_on = options.iter().any(|option| *option.on);
    let label = ToggleLabel::Icon(ICON_SLIDERS);
    let button = toggle_button(ui, rect, "Search options", any_on, label);
    let button = button.on_hover_text("Search options");
    let mut toggled = false;
    let frame = popup_frame().inner_margin(SPACE_XS);
    let width = MENU_W.min(inner.width() - frame.total_margin().sum().x);
    egui::Popup::menu(&button)
        .id(id)
        .anchor(rect.with_max_x(inner.right()))
        .align(egui::RectAlign::BOTTOM_END)
        .gap(SPACE_XS)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .frame(frame)
        .show(|ui| {
            ui.set_width(width);
            for option in options {
                let shortcut = option.shortcut();
                let hint = shortcut.as_deref();
                if menu_item_row(ui, None, option.name, hint, *option.on, false).clicked() {
                    *option.on = !*option.on;
                    toggled = true;
                }
            }
        });
    OptionsMenu { button, toggled }
}

/// The room `count` toggles take at a query field's right edge.
pub fn options_width(count: usize) -> f32 {
    count as f32 * TOGGLE_STEP
}

/// The toggles of `options` inside the right edge of the query field in `field`. A click on one
/// switches its option.
pub fn option_toggles(ui: &mut Ui, field: Rect, options: &mut [FindOption]) -> Vec<Response> {
    let left = field.right() - options_width(options.len());
    let toggles = options.iter_mut().enumerate().map(|(slot, option)| {
        let left = egui::pos2(left + slot as f32 * TOGGLE_STEP, field.center().y);
        let rect = Align2::LEFT_CENTER.anchor_size(left, egui::Vec2::splat(TOGGLE));
        let toggle = toggle_button(ui, rect, option.name, *option.on, option.label);
        if toggle.clicked() {
            *option.on = !*option.on;
        }
        toggle.on_hover_text(tip(option.name, option.shortcut().as_deref()))
    });
    toggles.collect()
}

/// A tooltip: `name`, and the shortcut if there is one.
fn tip(name: &str, shortcut: Option<&str>) -> String {
    match shortcut {
        Some(shortcut) => format!("{name}  ({shortcut})"),
        None => name.to_owned(),
    }
}

/// The pointer, while it is over a find bar. The bar floats in a layer of its own, but the
/// pointer is as much in the bar's pane as beside it.
pub fn pointer_on_a_bar(ctx: &egui::Context) -> Option<egui::Pos2> {
    let pointer = ctx.pointer_interact_pos()?;
    let layer = ctx.layer_id_at(pointer)?;
    is_bar_layer(ctx, layer).then_some(pointer)
}

fn is_bar_layer(ctx: &egui::Context, layer: egui::LayerId) -> bool {
    let mark = ctx.data(|data| data.get_temp::<()>(bar_layer_mark(layer)));
    mark.is_some()
}

fn bar_layer_mark(layer: egui::LayerId) -> egui::Id {
    layer.id.with("find_bar_layer")
}

/// On macOS the window reports ⌥⌘C like ⌘C: as Copy, without the key. With the keys in a find bar
/// it is the shortcut of the Case option, so this puts the key back. For the start of the frame,
/// before anything copies.
pub fn undo_copy_for_case(ctx: &egui::Context) {
    let shortcut = |input: &egui::InputState| {
        input.events.contains(&egui::Event::Copy)
            && input.modifiers.matches_logically(OPTION_KEYS.0)
    };
    if !ctx.input(shortcut) {
        return;
    }
    let focused = ctx.memory(|memory| memory.focused());
    let Some(focused) = focused.and_then(|id| ctx.read_response(id)) else {
        return;
    };
    if !is_bar_layer(ctx, focused.layer_id) {
        return;
    }
    ctx.input_mut(|input| {
        let modifiers = input.modifiers;
        for event in &mut input.events {
            if *event == egui::Event::Copy {
                *event = egui::Event::Key {
                    key: Key::C,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                };
            }
        }
    });
}

fn take_enter(input: &mut egui::InputState) -> bool {
    input.consume_key(Modifiers::SHIFT, Key::Enter)
        || input.consume_key(Modifiers::NONE, Key::Enter)
}

/// Takes Escape out of the input. Whether it was pressed.
pub fn take_escape(input: &mut egui::InputState) -> bool {
    input.consume_key(Modifiers::NONE, Key::Escape)
}

/// Selects all of `text`, which the field `id` shows.
pub fn select_all(ctx: &egui::Context, id: egui::Id, text: &str) {
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    let all = egui::text::CCursorRange::two(
        egui::text::CCursor::new(0),
        egui::text::CCursor::new(text.chars().count()),
    );
    state.cursor.set_char_range(Some(all));
    state.store(ctx, id);
}

/// The button in front of the query field that shows and hides the Replace row.
pub fn replace_chevron(ui: &mut Ui, rect: Rect, open: bool) -> Response {
    let (icon, name) = if open {
        (ICON_ANGLE_DOWN, "Hide Replace")
    } else {
        (ICON_CHEVRON_RIGHT, "Show Replace")
    };
    // One id for both names, so a press from the keyboard leaves the keys on the button.
    let id = ui.id().with("replace_chevron");
    icon_button_with_id(ui, id, rect, icon, name, None, true)
}

/// A square button called `name`, as high as `rect`. Its id doesn't depend on what else is shown.
pub fn icon_button(
    ui: &mut Ui,
    rect: Rect,
    icon: &str,
    name: &str,
    shortcut: Option<&str>,
    enabled: bool,
) -> Response {
    let id = ui.id().with(name);
    icon_button_with_id(ui, id, rect, icon, name, shortcut, enabled)
}

fn icon_button_with_id(
    ui: &mut Ui,
    id: egui::Id,
    rect: Rect,
    icon: &str,
    name: &str,
    shortcut: Option<&str>,
    enabled: bool,
) -> Response {
    let builder = egui::UiBuilder::new().id(id).max_rect(rect);
    let button = ui.scope_builder(builder, |ui| {
        if !enabled {
            // Its color alone hardly differs from an enabled button's.
            ui.multiply_opacity(0.5);
        }
        icon_button_plain_enabled(ui, icon, rect.height(), false, enabled)
    });
    let button = button.inner;
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, name));
    button.on_hover_text(tip(name, shortcut))
}

/// A single-line query field in `rect`. What is drawn over its last `inside_right` points stays
/// clear of the text. `invalid` gives it a red border.
pub fn query_field(
    ui: &mut Ui,
    rect: Rect,
    id: egui::Id,
    text: &mut String,
    hint: &str,
    inside_right: f32,
    invalid: bool,
) -> Response {
    // Behind the text: a click beside it goes to the field too. Tab doesn't stop at it.
    let frame = ui
        .interact(rect, id.with("frame"), Sense::CLICK)
        .on_hover_cursor(egui::CursorIcon::Text);
    let text_rect = Rect::from_min_max(
        rect.min + egui::vec2(TEXT_PAD, 0.0),
        egui::pos2(rect.right() - inside_right.max(TEXT_PAD), rect.bottom()),
    );
    let focused = ui.memory(|memory| memory.has_focus(id));
    let border = if invalid {
        c_error_stroke()
    } else if focused {
        c_composer_focus_border()
    } else if frame.contains_pointer() {
        c_border()
    } else {
        c_border_subtle()
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(RADIUS_BUTTON),
        c_bg_input(),
        egui::Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    let field = ui.put(
        text_rect,
        egui::TextEdit::singleline(text)
            .id(id)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .font(FontId::proportional(FS_SMALL))
            .vertical_align(egui::Align::Center)
            .desired_width(text_rect.width())
            .min_size(text_rect.size())
            .hint_text(hint),
    );
    if frame.clicked() {
        field.request_focus();
    }
    field.union(frame)
}

#[derive(Clone, Copy)]
pub enum ToggleLabel {
    Text(&'static str),
    Icon(&'static str),
    /// "ab" with a bracket underneath, the usual whole-word glyph.
    Word,
}

/// Small square toggle called `name`: accent-tinted when on, a hover fill otherwise.
fn toggle_button(ui: &mut Ui, rect: Rect, name: &str, on: bool, label: ToggleLabel) -> Response {
    let response = ui.interact(rect, ui.id().with(name), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, name));
    let painter = ui.painter();
    if on {
        painter.rect(
            rect,
            4.0,
            c_pill_selected_bg(),
            egui::Stroke::new(1.0, c_pill_selected_border()),
            egui::StrokeKind::Inside,
        );
    } else if response.hovered() {
        painter.rect_filled(rect, 4.0, c_row_hover());
    }
    let color = if !ui.is_enabled() {
        c_text_faint()
    } else if on || response.hovered() {
        c_text()
    } else {
        c_text_muted()
    };
    let center = rect.center();
    match label {
        ToggleLabel::Text(text) => {
            painter.text(
                center,
                Align2::CENTER_CENTER,
                text,
                FontId::monospace(FS_SMALL),
                color,
            );
        }
        ToggleLabel::Icon(icon) => {
            paint_icon_glyph(painter, center, icon, FS_TINY, color);
        }
        ToggleLabel::Word => {
            let text_center = center - egui::vec2(0.0, 3.0);
            painter.text(
                text_center,
                Align2::CENTER_CENTER,
                "ab",
                FontId::monospace(FS_SMALL),
                color,
            );
            let y = center.y + 7.0;
            let stroke = egui::Stroke::new(1.0, color);
            painter.line_segment(
                [egui::pos2(center.x - 7.0, y), egui::pos2(center.x + 7.0, y)],
                stroke,
            );
            for x in [center.x - 7.0, center.x + 7.0] {
                painter.line_segment([egui::pos2(x, y - 2.5), egui::pos2(x, y)], stroke);
            }
        }
    }
    keyboard_focus_ring(ui, &response, CornerRadius::same(4));
    response
}

#[cfg(test)]
mod tests;
