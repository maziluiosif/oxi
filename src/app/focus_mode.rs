//! Distraction Free mode, as in Sublime (Ctrl+Cmd+Shift+F on macOS, Shift+F11 elsewhere): both
//! sidebars and the status bar step aside and the tabs have the window. The same shortcut brings
//! back exactly the sidebars that were open. The tabs, terminals included, stay as they are.
//!
//! Only the sidebars' on-screen state changes; the saved layout in settings is left alone, so
//! quitting in this mode still restores the usual layout on the next start.

use super::OxiApp;

/// Whether each sidebar was open when Distraction Free mode started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SidebarsBefore {
    left: bool,
    right: bool,
}

impl OxiApp {
    pub(crate) fn distraction_free(&self) -> bool {
        self.distraction_free.is_some()
    }

    pub(crate) fn toggle_distraction_free(&mut self) {
        match self.distraction_free.take() {
            Some(before) => {
                // A sidebar opened meanwhile stays open.
                self.conv.sidebar.open |= before.left;
                self.conv.right_sidebar.open |= before.right;
            }
            None => {
                self.distraction_free = Some(SidebarsBefore {
                    left: self.conv.sidebar.open,
                    right: self.conv.right_sidebar.open,
                });
                self.conv.sidebar.open = false;
                self.conv.right_sidebar.open = false;
                let shortcut = if cfg!(target_os = "macos") {
                    "⌃⇧⌘F"
                } else {
                    "Shift+F11"
                };
                self.notify_composer(format!("Distraction Free · {shortcut} to leave"));
            }
        }
        self.focus_active_view_next_frame();
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui;

    use super::*;

    #[test]
    fn hiding_both_sidebars_restores_them() {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        app.conv.sidebar.open = true;
        app.conv.right_sidebar.open = true;
        let saved_right = app.conv.settings.right_sidebar_open;

        app.toggle_distraction_free();
        assert!(app.distraction_free());
        assert!(!app.conv.sidebar.open && !app.conv.right_sidebar.open);
        assert_eq!(
            app.conv.settings.right_sidebar_open, saved_right,
            "the saved layout is untouched"
        );

        app.toggle_distraction_free();
        assert!(!app.distraction_free());
        assert!(app.conv.sidebar.open && app.conv.right_sidebar.open);
    }

    #[test]
    fn a_sidebar_opened_meanwhile_stays_open() {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        app.conv.sidebar.open = true;
        app.conv.right_sidebar.open = false;

        app.toggle_distraction_free();
        app.conv.right_sidebar.open = true;
        app.toggle_distraction_free();

        assert!(app.conv.sidebar.open && app.conv.right_sidebar.open);
    }

    #[test]
    fn a_terminal_tab_stays_in_front_with_the_keys_and_its_shell() {
        use crate::app::add_to_chat::tests::{Folder, app, shortcut::whole_window};
        let folder = Folder::new();
        let mut app = app(&folder);
        app.open_terminal_tab();
        let tab = app.terminal_tab_in_front().unwrap();
        let mut window = whole_window(app);
        let (modifiers, key) = if cfg!(target_os = "macos") {
            let modifiers = egui::Modifiers::CTRL
                | egui::Modifiers::MAC_CMD
                | egui::Modifiers::COMMAND
                | egui::Modifiers::SHIFT;
            (modifiers, egui::Key::F)
        } else {
            (egui::Modifiers::SHIFT, egui::Key::F11)
        };

        for on in [true, false] {
            window.key_press_modifiers(modifiers, key);
            window.run_steps(3);

            let app = window.state();
            assert_eq!(app.distraction_free(), on);
            assert_eq!(app.terminal_tab_in_front(), Some(tab));
            assert!(app.terminal_tab_focused(&window.ctx));
            assert!(app.terminal_tab_running(0, tab));
        }
    }
}
