//! The composer's model picker: one button for provider *and* model.
//!
//! The list opens with a rail of providers on the left (a star for favorites first), a search
//! field on top and the chosen provider's models below, each with a star to pin it to
//! Favorites. Typing searches every provider at once. Picking a model of another provider
//! switches both in one step, which is why the composer no longer needs a separate provider
//! dropdown.

use crate::ui::scrollbar::ScrollAreaExt as _;
use eframe::egui::{
    self, CornerRadius, Frame, Id, Margin, PopupCloseBehavior, RectAlign, Response, RichText,
    Sense, Stroke, TextEdit, Ui,
};

use crate::settings::LlmProviderKind;
use crate::theme::*;
use crate::ui::provider_icon::{IconTone, paint_provider_icon};

const RAIL_W: f32 = 52.0;
const RAIL_ITEM: f32 = 36.0;
const ROW_H: f32 = 46.0;
const POPUP_W: f32 = 470.0;
const POPUP_MAX_H: f32 = 440.0;
const BADGE_W: f32 = 16.0;
const BADGE_H: f32 = 16.0;
const CHEVRON_W: f32 = 14.0;

/// A provider in the rail.
#[derive(Clone, Debug)]
pub struct PickerProvider {
    pub kind: LlmProviderKind,
    pub label: String,
    /// Its model list is being fetched.
    pub loading: bool,
}

/// One model row.
#[derive(Clone, Debug)]
pub struct PickerModel {
    /// Index into the providers passed to [`ModelPicker::show`].
    pub provider: usize,
    pub name: String,
    /// Second line under the name, after the provider's name.
    pub detail: String,
    pub selected: bool,
    pub favorite: bool,
    /// Can be starred (not for Router strategies and the like).
    pub can_favorite: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerEvent {
    /// The model at this index was picked; the list closes.
    Picked(usize),
    /// Its star was clicked.
    ToggleFavorite(usize),
    /// This provider's tab was opened (fetch its models if there are none yet).
    ShowProvider(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Favorites,
    Provider(usize),
}

#[derive(Clone)]
struct State {
    tab: Tab,
    query: String,
    highlighted: usize,
    scroll: bool,
}

pub struct ModelPicker<'a> {
    id: Id,
    text: &'a str,
    hover: &'a str,
    max_w: f32,
    provider: LlmProviderKind,
}

/// Width of the closed button for `text`, capped at `max_w`.
pub fn button_width(ui: &Ui, text: &str, max_w: f32) -> f32 {
    // (The closed button never gets narrower than its badge and chevron.)
    let label = ui.painter().layout_no_wrap(
        text.to_owned(),
        egui::FontId::proportional(FS_SMALL),
        c_text(),
    );
    (label.size().x + BADGE_W + 6.0 + CHEVRON_W + 2.0 * ui.spacing().button_padding.x).min(max_w)
}

impl<'a> ModelPicker<'a> {
    pub fn new(
        id_salt: impl std::hash::Hash + std::fmt::Debug,
        text: &'a str,
        provider: LlmProviderKind,
    ) -> Self {
        Self {
            id: Id::new(("model_picker", id_salt)),
            text,
            hover: "",
            max_w: 240.0,
            provider,
        }
    }

    pub fn hover(mut self, hover: &'a str) -> Self {
        self.hover = hover;
        self
    }

    pub fn max_width(mut self, max_w: f32) -> Self {
        self.max_w = max_w;
        self
    }

    /// `active` is the provider the chat uses now (its tab opens first). `models` only runs
    /// while the list is open.
    pub fn show(
        self,
        ui: &mut Ui,
        active: usize,
        providers: &[PickerProvider],
        models: impl FnOnce() -> Vec<PickerModel>,
    ) -> Vec<PickerEvent> {
        let popup_id = self.id.with("popup");
        let open = egui::Popup::is_id_open(ui.ctx(), popup_id);
        let button = self.button(ui, open);
        let button = if self.hover.is_empty() || open {
            button
        } else {
            button.on_hover_text(self.hover)
        };
        if button.clicked() && !open {
            ui.ctx().data_mut(|d| d.remove::<State>(popup_id));
        }
        if open == button.clicked() {
            egui::Popup::from_toggle_button_response(&button)
                .id(popup_id)
                .show(|_| ());
            return Vec::new();
        }
        let models = models();
        let screen = ui.ctx().content_rect();
        let room =
            (button.rect.top() - screen.top()).max(screen.bottom() - button.rect.bottom()) - 16.0;
        let height = POPUP_MAX_H.min(room).max(200.0);
        let width = POPUP_W.min(screen.width() - 16.0).max(300.0);
        let mut events = Vec::new();
        egui::Popup::from_toggle_button_response(&button)
            .id(popup_id)
            .align(RectAlign::TOP_START)
            .align_alternatives(&[
                RectAlign::BOTTOM_START,
                RectAlign::TOP_END,
                RectAlign::BOTTOM_END,
            ])
            .gap(4.0)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .frame(popup_frame())
            .show(|ui| {
                ui.set_width(width);
                ui.set_height(height);
                events = body(ui, popup_id, active, providers, &models, height);
            });
        if events.iter().any(|e| matches!(e, PickerEvent::Picked(_))) {
            egui::Popup::close_id(ui.ctx(), popup_id);
        }
        events
    }

    fn button(&self, ui: &mut Ui, open: bool) -> Response {
        let max_w = self.max_w.min(ui.available_width()).max(1.0);
        let pad = ui.spacing().button_padding;
        let color = if open { c_text_strong() } else { c_text() };
        let mut job = egui::text::LayoutJob::single_section(
            self.text.to_owned(),
            egui::TextFormat::simple(egui::FontId::proportional(FS_SMALL), color),
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(
            (max_w - BADGE_W - 6.0 - CHEVRON_W - 2.0 * pad.x).max(0.0),
        );
        let galley = ui.painter().layout_job(job);
        let height = ui
            .spacing()
            .interact_size
            .y
            .max(galley.size().y + 2.0 * pad.y);
        // Too narrow for a readable name: just the provider badge and the chevron.
        let bare_w = BADGE_W + 4.0 + CHEVRON_W + 2.0 * pad.x;
        let show_label = max_w - bare_w >= 28.0;
        let size = if show_label {
            egui::vec2(
                (galley.size().x + BADGE_W + 6.0 + CHEVRON_W + 2.0 * pad.x).min(max_w),
                height,
            )
        } else {
            egui::vec2(bare_w, height)
        };
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let resp = ui
            .interact(rect, self.id.with("button"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, ui.is_enabled(), self.text)
        });
        if ui.is_rect_visible(rect) {
            let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
            if open || resp.hovered() || resp.has_focus() {
                painter.rect_filled(
                    rect,
                    CornerRadius::same(RADIUS_BUTTON),
                    if open { c_row_active() } else { c_row_hover() },
                );
            }
            let badge = egui::Rect::from_center_size(
                egui::pos2(rect.left() + pad.x + BADGE_W * 0.5, rect.center().y),
                egui::vec2(BADGE_W, BADGE_H),
            );
            paint_provider_icon(ui.ctx(), &painter, badge, self.provider, IconTone::Active);
            if show_label {
                painter.galley(
                    egui::pos2(badge.right() + 6.0, rect.center().y - galley.size().y * 0.5),
                    galley,
                    color,
                );
            }
            painter.text(
                egui::pos2(rect.right() - pad.x - CHEVRON_W * 0.5, rect.center().y),
                egui::Align2::CENTER_CENTER,
                if open { ICON_ANGLE_UP } else { ICON_ANGLE_DOWN },
                egui::FontId::new(FS_MICRO, icon_font()),
                if resp.hovered() || open {
                    color
                } else {
                    c_text_faint()
                },
            );
        }
        crate::ui::chrome::keyboard_focus_ring(ui, &resp, CornerRadius::same(RADIUS_BUTTON));
        resp
    }
}

fn popup_frame() -> Frame {
    crate::ui::chrome::popup_frame().inner_margin(Margin::same(0))
}

/// Indices of the rows the current tab and query show.
fn visible(models: &[PickerModel], providers: &[PickerProvider], state: &State) -> Vec<usize> {
    let query = state.query.trim().to_lowercase();
    if !query.is_empty() {
        let words: Vec<&str> = query.split_whitespace().collect();
        return models
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                let hay = format!(
                    "{} {} {}",
                    m.name.to_lowercase(),
                    m.detail.to_lowercase(),
                    providers
                        .get(m.provider)
                        .map(|p| p.label.to_lowercase())
                        .unwrap_or_default()
                );
                words.iter().all(|w| hay.contains(w))
            })
            .map(|(i, _)| i)
            .collect();
    }
    models
        .iter()
        .enumerate()
        .filter(|(_, m)| match state.tab {
            Tab::Favorites => m.favorite,
            Tab::Provider(p) => m.provider == p,
        })
        .map(|(i, _)| i)
        .collect()
}

fn body(
    ui: &mut Ui,
    popup_id: Id,
    active: usize,
    providers: &[PickerProvider],
    models: &[PickerModel],
    height: f32,
) -> Vec<PickerEvent> {
    let mut events = Vec::new();
    let mut state = ui
        .ctx()
        .data(|d| d.get_temp::<State>(popup_id))
        .unwrap_or_else(|| {
            let tab = Tab::Provider(active.min(providers.len().saturating_sub(1)));
            let mut state = State {
                tab,
                query: String::new(),
                highlighted: 0,
                scroll: true,
            };
            let rows = visible(models, providers, &state);
            state.highlighted = rows.iter().position(|&i| models[i].selected).unwrap_or(0);
            if let Tab::Provider(p) = tab {
                events.push(PickerEvent::ShowProvider(p));
            }
            state
        });

    // Keys before the search field takes them.
    let rows = visible(models, providers, &state);
    let none = egui::Modifiers::NONE;
    let (down, up, enter, escape, tab_next, tab_prev) = ui.input_mut(|i| {
        (
            i.consume_key(none, egui::Key::ArrowDown),
            i.consume_key(none, egui::Key::ArrowUp),
            i.consume_key(none, egui::Key::Enter),
            i.consume_key(none, egui::Key::Escape),
            i.consume_key(none, egui::Key::Tab),
            i.consume_key(egui::Modifiers::SHIFT, egui::Key::Tab),
        )
    });
    if escape {
        egui::Popup::close_id(ui.ctx(), popup_id);
    }
    if !rows.is_empty() {
        state.highlighted = state.highlighted.min(rows.len() - 1);
        if down {
            state.highlighted = (state.highlighted + 1) % rows.len();
            state.scroll = true;
        }
        if up {
            state.highlighted = (state.highlighted + rows.len() - 1) % rows.len();
            state.scroll = true;
        }
        if enter {
            events.push(PickerEvent::Picked(rows[state.highlighted]));
        }
    }
    // Tab / Shift+Tab step through the rail: Favorites, then each provider.
    if (tab_next || tab_prev) && !providers.is_empty() {
        let count = providers.len() + 1;
        let pos = match state.tab {
            Tab::Favorites => 0,
            Tab::Provider(p) => p + 1,
        };
        let pos = if tab_next {
            (pos + 1) % count
        } else {
            (pos + count - 1) % count
        };
        state.tab = if pos == 0 {
            Tab::Favorites
        } else {
            events.push(PickerEvent::ShowProvider(pos - 1));
            Tab::Provider(pos - 1)
        };
        state.query.clear();
        let next_rows = visible(models, providers, &state);
        state.highlighted = next_rows
            .iter()
            .position(|&i| models[i].selected)
            .unwrap_or(0);
        state.scroll = true;
    }

    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
        // ── Rail ──
        let (rail_rect, _) = ui.allocate_exact_size(egui::vec2(RAIL_W, height), Sense::hover());
        ui.painter().vline(
            rail_rect.right(),
            rail_rect.y_range(),
            Stroke::new(1.0, c_border_subtle()),
        );
        let mut rail = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rail_rect.shrink2(egui::vec2(8.0, 8.0)))
                .layout(egui::Layout::top_down(egui::Align::Center)),
        );
        egui::ScrollArea::vertical()
            .id_salt(popup_id.with("rail"))
            .content_margin(egui::Margin::ZERO)
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(&mut rail, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                let fav = rail_item(
                    ui,
                    state.tab == Tab::Favorites,
                    "Favorites",
                    |painter, r, on, hovered| {
                        painter.text(
                            r.center(),
                            egui::Align2::CENTER_CENTER,
                            if on { ICON_STAR } else { ICON_STAR_OUTLINE },
                            egui::FontId::new(FS_H3, icon_font()),
                            if on {
                                c_accent()
                            } else if hovered {
                                c_text_strong()
                            } else {
                                c_text_muted()
                            },
                        );
                    },
                );
                if fav.clicked() {
                    state.tab = Tab::Favorites;
                    state.query.clear();
                    let next_rows = visible(models, providers, &state);
                    state.highlighted = next_rows
                        .iter()
                        .position(|&i| models[i].selected)
                        .unwrap_or(0);
                    state.scroll = true;
                }
                let sep_y = ui.cursor().top() + 2.0;
                ui.painter().hline(
                    (ui.max_rect().left() + 6.0)..=(ui.max_rect().right() - 6.0),
                    sep_y,
                    Stroke::new(1.0, c_border_subtle()),
                );
                ui.add_space(6.0);
                for (p, provider) in providers.iter().enumerate() {
                    let on = state.tab == Tab::Provider(p);
                    let ctx = ui.ctx().clone();
                    let resp = rail_item(ui, on, &provider.label, |painter, r, on, hovered| {
                        let icon = egui::Rect::from_center_size(r.center(), egui::vec2(20.0, 20.0));
                        paint_provider_icon(
                            &ctx,
                            painter,
                            icon,
                            provider.kind,
                            if on || hovered {
                                IconTone::Active
                            } else {
                                IconTone::Subtle
                            },
                        );
                    });
                    if resp.clicked() {
                        state.tab = Tab::Provider(p);
                        state.query.clear();
                        let next_rows = visible(models, providers, &state);
                        state.highlighted = next_rows
                            .iter()
                            .position(|&i| models[i].selected)
                            .unwrap_or(0);
                        state.scroll = true;
                        events.push(PickerEvent::ShowProvider(p));
                    }
                }
            });

        // ── Search + list ──
        let list_rect = egui::Rect::from_min_max(
            egui::pos2(rail_rect.right() + 1.0, rail_rect.top()),
            egui::pos2(ui.max_rect().right(), rail_rect.bottom()),
        );
        let mut right = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(list_rect.shrink2(egui::vec2(8.0, 8.0)))
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        let search = search_field(&mut right, popup_id, &mut state.query);
        if search.changed() {
            state.highlighted = 0;
            state.scroll = true;
        }
        right.add_space(6.0);
        let rows = visible(models, providers, &state);
        state.highlighted = state.highlighted.min(rows.len().saturating_sub(1));
        let searching = !state.query.trim().is_empty();
        egui::ScrollArea::vertical()
            .id_salt(popup_id.with("list"))
            .auto_shrink([false, false])
            .show_in_padding(&mut right, 8.0, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                if rows.is_empty() {
                    let text = if searching {
                        "No models match".to_string()
                    } else {
                        match state.tab {
                            Tab::Favorites => {
                                "Star a model to keep it here, across providers.".to_string()
                            }
                            Tab::Provider(p) if providers.get(p).is_some_and(|p| p.loading) => {
                                "Loading models\u{2026}".to_string()
                            }
                            Tab::Provider(_) => "No models listed yet.".to_string(),
                        }
                    };
                    ui.add_space(10.0);
                    ui.label(RichText::new(text).size(FS_SMALL).color(c_text_faint()));
                    return;
                }
                for (n, &i) in rows.iter().enumerate() {
                    let model = &models[i];
                    let provider = providers.get(model.provider);
                    let (resp, star) = model_row(ui, model, provider, n == state.highlighted);
                    if n == state.highlighted && state.scroll {
                        resp.scroll_to_me(None);
                    }
                    if resp.hovered()
                        && ui
                            .ctx()
                            .input(|inp| inp.pointer.delta() != egui::Vec2::ZERO)
                    {
                        state.highlighted = n;
                    }
                    if star {
                        events.push(PickerEvent::ToggleFavorite(i));
                    } else if resp.clicked() {
                        events.push(PickerEvent::Picked(i));
                    }
                }
            });
    });
    state.scroll = false;
    ui.ctx().data_mut(|d| d.insert_temp(popup_id, state));
    events
}

fn rail_item(
    ui: &mut Ui,
    on: bool,
    hover: &str,
    paint: impl FnOnce(&egui::Painter, egui::Rect, bool, bool),
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(RAIL_ITEM, RAIL_ITEM), Sense::click());
    let resp = resp
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hover);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, hover));
    let hovered = resp.hovered() || resp.has_focus();
    let radius = CornerRadius::same(RADIUS_BUTTON);
    if on || hovered {
        ui.painter().rect_filled(
            rect,
            radius,
            if on { c_row_active() } else { c_row_hover() },
        );
    }
    crate::ui::chrome::keyboard_focus_ring(ui, &resp, radius);
    paint(ui.painter(), rect, on, hovered);
    resp
}

fn search_field(ui: &mut Ui, popup_id: Id, query: &mut String) -> Response {
    let id = popup_id.with("search");
    let focused = ui.ctx().memory(|m| m.has_focus(id));
    let resp = Frame::new()
        .fill(c_bg_input())
        .stroke(Stroke::new(
            1.0,
            if focused {
                c_composer_focus_border()
            } else {
                c_border_subtle()
            },
        ))
        .corner_radius(CornerRadius::same(RADIUS_BUTTON))
        .inner_margin(Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(crate::ui::chrome::icon_glyph_rich(
                    ICON_SEARCH,
                    FS_SMALL,
                    c_text_faint(),
                ));
                ui.add(
                    TextEdit::singleline(query)
                        .id(id)
                        .hint_text(
                            RichText::new("Search models\u{2026}  (Tab: next provider)")
                                .size(FS_BODY)
                                .color(c_text_faint()),
                        )
                        .font(egui::FontId::proportional(FS_BODY))
                        .frame(Frame::NONE)
                        .desired_width(f32::INFINITY),
                )
            })
            .inner
        })
        .inner;
    if !resp.has_focus() {
        resp.request_focus();
    }
    resp
}

/// One model: name on top, provider monogram + name + detail below, star and check on the
/// right. Returns the row and whether its star was clicked.
fn model_row(
    ui: &mut Ui,
    model: &PickerModel,
    provider: Option<&PickerProvider>,
    highlighted: bool,
) -> (Response, bool) {
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_H), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            true,
            model.selected,
            &model.name,
        )
    });
    let star_rect = egui::Rect::from_center_size(
        egui::pos2(rect.right() - 18.0, rect.center().y),
        egui::vec2(26.0, 26.0),
    );
    let star = model.can_favorite.then(|| {
        ui.interact(star_rect, resp.id.with("star"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(if model.favorite {
                "Remove from Favorites"
            } else {
                "Add to Favorites"
            })
    });
    let star_clicked = star.as_ref().is_some_and(Response::clicked);
    if !ui.is_rect_visible(rect) {
        return (resp, star_clicked);
    }
    let painter = ui.painter();
    if highlighted {
        painter.rect_filled(rect, CornerRadius::same(RADIUS_ROW), c_row_hover());
    }
    let left = rect.left() + 10.0;
    let text_w = (rect.width() - 10.0 - 64.0).max(0.0);
    let mut name = egui::text::LayoutJob::single_section(
        model.name.clone(),
        egui::TextFormat::simple(egui::FontId::new(FS_BODY, strong_font()), c_text_strong()),
    );
    name.wrap = egui::text::TextWrapping::truncate_at_width(text_w);
    let name = painter.layout_job(name);
    let name_h = name.size().y;
    let top = rect.center().y - (name_h + 2.0 + FS_TINY * 1.3) * 0.5;
    painter.galley(egui::pos2(left, top), name, c_text_strong());

    let line_y = top + name_h + 2.0 + FS_TINY * 0.65;
    let mut x = left;
    if let Some(provider) = provider {
        let icon =
            egui::Rect::from_center_size(egui::pos2(x + 6.0, line_y), egui::vec2(12.0, 12.0));
        paint_provider_icon(ui.ctx(), painter, icon, provider.kind, IconTone::Active);
        x += 17.0;
    }
    let second = match (provider, model.detail.is_empty()) {
        (Some(p), true) => p.label.clone(),
        (Some(p), false) => format!("{} \u{00b7} {}", p.label, model.detail),
        (None, _) => model.detail.clone(),
    };
    let mut detail = egui::text::LayoutJob::single_section(
        second,
        egui::TextFormat::simple(egui::FontId::proportional(FS_TINY), c_text_muted()),
    );
    detail.wrap = egui::text::TextWrapping::truncate_at_width((text_w - (x - left)).max(0.0));
    let detail = painter.layout_job(detail);
    let detail_h = detail.size().y;
    painter.galley(
        egui::pos2(x, line_y - detail_h * 0.5),
        detail,
        c_text_muted(),
    );

    if model.selected {
        painter.text(
            egui::pos2(star_rect.left() - 10.0, rect.center().y),
            egui::Align2::CENTER_CENTER,
            ICON_CHECK,
            egui::FontId::new(FS_SMALL, icon_font()),
            c_accent(),
        );
    }
    if let Some(star) = &star
        && (model.favorite || star.hovered() || resp.hovered() || highlighted)
    {
        painter.text(
            star_rect.center(),
            egui::Align2::CENTER_CENTER,
            if model.favorite {
                ICON_STAR
            } else {
                ICON_STAR_OUTLINE
            },
            egui::FontId::new(FS_H3, icon_font()),
            if model.favorite {
                c_accent()
            } else if star.hovered() {
                c_text_strong()
            } else {
                c_text_faint()
            },
        );
    }
    (resp, star_clicked)
}
