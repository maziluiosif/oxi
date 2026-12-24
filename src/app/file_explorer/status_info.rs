//! Sublime's status bar items for the open file: caret position (or what is selected), the
//! indentation (Spaces: 4 / Tab Size: 4, with Sublime's indentation menu) and the syntax, which
//! can be changed for the tab.

use crate::ui::scrollbar::ScrollAreaExt as _;
use eframe::egui::{self, RichText};

use crate::theme::*;

use super::super::OxiApp;

/// Syntaxes offered in the status bar menu: (label, language id used by the highlighter).
const SYNTAXES: &[(&str, &str)] = &[
    ("Plain Text", "txt"),
    ("Bash", "sh"),
    ("C", "c"),
    ("C++", "cpp"),
    ("CSS", "css"),
    ("Go", "go"),
    ("HTML", "html"),
    ("Java", "java"),
    ("JavaScript", "js"),
    ("JavaScript (JSX)", "jsx"),
    ("JSON", "json"),
    ("Markdown", "md"),
    ("Python", "py"),
    ("Rust", "rs"),
    ("TOML", "toml"),
    ("TypeScript", "ts"),
    ("TypeScriptReact", "tsx"),
    ("YAML", "yaml"),
];

pub(crate) fn syntax_name(language: &str) -> &'static str {
    SYNTAXES
        .iter()
        .find(|(_, id)| *id == language)
        .map_or("Plain Text", |(name, _)| name)
}

/// The language the editor treats document `path` as: the tab's choice, else its extension.
pub(crate) fn document_language(document: &crate::app::state::EditorDocument) -> &'static str {
    document
        .view
        .syntax_override
        .unwrap_or_else(|| super::support::language_for_path(&document.path))
}

/// `"Line 3, Column 7"`, `"12 characters selected"` or `"3 selection regions"`.
pub(crate) fn caret_status(
    text: &str,
    caret_char: usize,
    selected: Option<(usize, usize)>,
    regions: usize,
) -> String {
    if regions > 1 {
        return format!("{regions} selection regions");
    }
    if let Some((start, end)) = selected.filter(|(start, end)| end > start) {
        let count = end - start;
        return format!(
            "{count} character{} selected",
            if count == 1 { "" } else { "s" }
        );
    }
    let byte = super::editor_text::byte_index(text, caret_char).min(text.len());
    let line_start = text[..byte].rfind('\n').map_or(0, |index| index + 1);
    let line = text[..line_start].bytes().filter(|b| *b == b'\n').count() + 1;
    let column = text[line_start..byte].chars().count() + 1;
    format!("Line {line}, Column {column}")
}

/// Leading white space of every line re-expressed with tabs (`to_tabs`) or spaces.
pub(crate) fn convert_indentation(text: &str, width: usize, to_tabs: bool) -> String {
    let width = width.max(1);
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let rest = line.trim_start_matches([' ', '\t']);
        let lead = &line[..line.len() - rest.len()];
        let mut columns = 0;
        for byte in lead.bytes() {
            columns += if byte == b'\t' {
                width - columns % width
            } else {
                1
            };
        }
        if to_tabs {
            out.push_str(&"\t".repeat(columns / width));
            out.push_str(&" ".repeat(columns % width));
        } else {
            out.push_str(&" ".repeat(columns));
        }
        out.push_str(rest);
    }
    out
}

impl OxiApp {
    /// Left side of the status bar while a file is open: where the caret is.
    pub(crate) fn render_caret_status(&mut self, ui: &mut egui::Ui) {
        let Some(document) = self.conv.editor.active_document() else {
            return;
        };
        if document.media.is_some() {
            return;
        }
        let label = caret_status(
            &document.content,
            self.conv.editor.followed.navigation_cursor_char,
            self.conv.editor.followed.editor_selection_chars,
            1 + document.tab.extra.len(),
        );
        let dirty = if !document.is_scratchpad && document.is_dirty() {
            " \u{2022}"
        } else {
            ""
        };
        let goto_tip = if cfg!(target_os = "macos") {
            "Go to line (⌃G)"
        } else {
            "Go to line"
        };
        let bg_slot = ui.painter().add(egui::Shape::Noop);
        let response = ui
            .add(
                egui::Label::new(
                    RichText::new(format!("{label}{dirty}"))
                        .size(FS_TINY)
                        .color(c_text_muted()),
                )
                .sense(egui::Sense::click()),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(goto_tip);
        crate::ui::chrome::paint_status_bar_hover(ui, bg_slot, response.rect, &response, false);
        if response.clicked() {
            self.open_file_picker_with(":");
        }
    }

    /// Right side of the status bar while a file is open: indentation and syntax menus.
    pub(crate) fn render_file_status(&mut self, ui: &mut egui::Ui) {
        let Some(index) = self.conv.editor.active else {
            return;
        };
        let Some(document) = self.conv.editor.documents.get(index) else {
            return;
        };
        if document.media.is_some() {
            return;
        }
        let language = document_language(document);
        let unit = document
            .view
            .indent_override
            .clone()
            .unwrap_or_else(|| super::editor_commands::indent_unit(&document.content));
        let tabs = unit == "\t";
        let width = if tabs { 4 } else { unit.len() };

        let syntax_menu_id = ui.id().with("status_syntax_menu");
        let indent_menu_id = ui.id().with("status_indent_menu");
        let syntax_open = egui::Popup::is_id_open(ui.ctx(), syntax_menu_id);
        let indent_open = egui::Popup::is_id_open(ui.ctx(), indent_menu_id);

        let item = |ui: &mut egui::Ui, text: String, active: bool, tip: &str| {
            let bg_slot = ui.painter().add(egui::Shape::Noop);
            let resp = ui
                .add(
                    egui::Label::new(RichText::new(text).size(FS_TINY).color(if active {
                        c_text_strong()
                    } else {
                        c_text_muted()
                    }))
                    .sense(egui::Sense::click()),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(tip);
            crate::ui::chrome::paint_status_bar_hover(ui, bg_slot, resp.rect, &resp, active);
            resp
        };
        // Right-to-left: the syntax is the rightmost item, as in Sublime.
        let syntax = item(
            ui,
            syntax_name(language).to_owned(),
            syntax_open,
            "Change syntax highlighting",
        );
        ui.add_space(10.0);
        let indentation = item(
            ui,
            if tabs {
                format!("Tab Size: {width}")
            } else {
                format!("Spaces: {width}")
            },
            indent_open,
            "Change indentation settings",
        );

        let mut pick_syntax = None;
        egui::Popup::menu(&syntax)
            .id(syntax_menu_id)
            .align(egui::RectAlign::TOP_END)
            .gap(4.0)
            .frame(crate::ui::chrome::popup_frame().inner_margin(egui::Margin::same(4)))
            .show(|ui| {
                ui.set_width(180.0);
                ui.spacing_mut().item_spacing.y = 1.0;
                egui::ScrollArea::vertical()
                    .max_height(360.0)
                    .show_in_padding(ui, 4.0, |ui| {
                        for (name, id) in SYNTAXES {
                            if crate::ui::chrome::menu_item_row(
                                ui,
                                None,
                                name,
                                None,
                                *id == language,
                                false,
                            )
                            .clicked()
                            {
                                pick_syntax = Some(*id);
                                ui.close();
                            }
                        }
                    });
            });

        enum Indent {
            UseSpaces(bool),
            Width(usize),
            Convert(bool),
            Guess,
        }
        let mut pick_indent = None;
        egui::Popup::menu(&indentation)
            .id(indent_menu_id)
            .align(egui::RectAlign::TOP_END)
            .gap(4.0)
            .frame(crate::ui::chrome::popup_frame().inner_margin(egui::Margin::same(4)))
            .show(|ui| {
                ui.set_width(220.0);
                ui.spacing_mut().item_spacing.y = 1.0;
                if crate::ui::chrome::menu_item_row(
                    ui,
                    None,
                    "Indent using spaces",
                    None,
                    !tabs,
                    false,
                )
                .clicked()
                {
                    pick_indent = Some(Indent::UseSpaces(tabs));
                    ui.close();
                }
                ui.add_space(2.0);
                crate::ui::chrome::hairline(ui);
                ui.add_space(2.0);
                for candidate in 1..=8 {
                    if crate::ui::chrome::menu_item_row(
                        ui,
                        None,
                        &format!("Tab Width: {candidate}"),
                        None,
                        candidate == width,
                        false,
                    )
                    .clicked()
                    {
                        pick_indent = Some(Indent::Width(candidate));
                        ui.close();
                    }
                }
                ui.add_space(2.0);
                crate::ui::chrome::hairline(ui);
                ui.add_space(2.0);
                if crate::ui::chrome::menu_item_row(
                    ui,
                    None,
                    "Guess settings from file",
                    None,
                    false,
                    false,
                )
                .clicked()
                {
                    pick_indent = Some(Indent::Guess);
                    ui.close();
                }
                ui.add_space(2.0);
                crate::ui::chrome::hairline(ui);
                ui.add_space(2.0);
                if crate::ui::chrome::menu_item_row(
                    ui,
                    None,
                    "Convert indentation to spaces",
                    None,
                    false,
                    false,
                )
                .clicked()
                {
                    pick_indent = Some(Indent::Convert(false));
                    ui.close();
                }
                if crate::ui::chrome::menu_item_row(
                    ui,
                    None,
                    "Convert indentation to tabs",
                    None,
                    false,
                    false,
                )
                .clicked()
                {
                    pick_indent = Some(Indent::Convert(true));
                    ui.close();
                }
            });

        if let Some(id) = pick_syntax {
            let document = &mut self.conv.editor.documents[index];
            let natural = super::support::language_for_path(&document.path);
            document.view.syntax_override = (id != natural).then_some(id);
            document.syntax_state = None;
            document.tab.layout_cache = Default::default();
            document.tab.minimap_cache = None;
        }
        let Some(choice) = pick_indent else {
            return;
        };
        let document = &mut self.conv.editor.documents[index];
        match choice {
            Indent::UseSpaces(spaces) => {
                document.view.indent_override = Some(if spaces {
                    " ".repeat(width)
                } else {
                    "\t".to_owned()
                });
            }
            Indent::Width(width) => {
                document.view.indent_override = Some(if tabs {
                    "\t".to_owned()
                } else {
                    " ".repeat(width)
                });
            }
            Indent::Guess => document.view.indent_override = None,
            Indent::Convert(to_tabs) => {
                let converted = convert_indentation(&document.content, width, to_tabs);
                document.view.indent_override = Some(if to_tabs {
                    "\t".to_owned()
                } else {
                    " ".repeat(width)
                });
                if converted != document.content {
                    let old = std::mem::replace(&mut document.content, converted);
                    let is_scratchpad = document.is_scratchpad;
                    super::editor_body::mark_document_edited(document);
                    super::documents::record_replacement_undo(ui.ctx(), document, old);
                    if is_scratchpad {
                        self.autosave_scratchpad(index);
                    }
                }
            }
        }
        self.conv.editor.focus_editor_next_frame = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caret_and_selection_status() {
        let text = "ab\ncdé\n";
        assert_eq!(caret_status(text, 0, None, 1), "Line 1, Column 1");
        assert_eq!(caret_status(text, 6, None, 1), "Line 2, Column 4");
        assert_eq!(
            caret_status(text, 6, Some((1, 2)), 1),
            "1 character selected"
        );
        assert_eq!(
            caret_status(text, 6, Some((0, 5)), 1),
            "5 characters selected"
        );
        assert_eq!(caret_status(text, 6, None, 3), "3 selection regions");
    }

    #[test]
    fn converts_indentation_both_ways() {
        assert_eq!(
            convert_indentation("\tx\n\t\ty\n  z", 4, false),
            "    x\n        y\n  z"
        );
        assert_eq!(convert_indentation("    x\n      y", 4, true), "\tx\n\t  y");
    }
}
