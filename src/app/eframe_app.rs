use eframe::egui::{self, Frame, Key, LayerId, Modifiers};

use crate::model::MsgRole;
use crate::theme::*;

use super::OxiApp;
use super::tab_strip::TabStep;

impl eframe::App for OxiApp {
    fn on_exit(&mut self) {
        self.flush_drafts_now();
        // Unsaved buffers and scrollback first: `layout.json` records them.
        self.save_file_drafts();
        self.save_terminal_scrollback();
        self.save_terminal_titles();
        self.flush_layout_json();
        if let Some(mut host) = self.native_webview.take() {
            host.shutdown();
        }
        self.browser_tabs.engine().shutdown();
        crate::browser::ipc::cleanup_endpoint_file();
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        #[cfg(target_os = "macos")]
        self.take_menu_actions();
        self.replay_queued_actions(ctx, raw_input);
        self.take_keys_kept_from_page(raw_input);
        if self.conv.shortcuts_query.is_some() {
            return;
        }
        self.route_transcript_right_click(ctx, raw_input);
        if self.conv.settings_page.open
            || !ctx.memory(|m| m.has_focus(egui::Id::new("composer_input")))
        {
            return;
        }

        // A bitmap-only Windows clipboard may produce Ctrl+V but no `Paste(String)`. Inspect raw
        // input before egui consumes it, and suppress normal paste only if an image was attached.
        let paste_requested = raw_input.events.iter().any(|event| match event {
            egui::Event::Paste(_) => true,
            egui::Event::Key {
                key: Key::V,
                pressed: true,
                modifiers,
                ..
            } => modifiers.command,
            _ => false,
        });
        // Try the bitmap clipboard globally. This also covers a freshly opened app where the
        // composer requests focus during this frame but wasn't focused in the previous frame.
        if paste_requested && self.paste_clipboard_image() {
            self.clipboard_image_paste_key_down = true;
            raw_input.events.retain(|event| {
                !matches!(event, egui::Event::Paste(_))
                    && !matches!(
                        event,
                        egui::Event::Key {
                            key: Key::V,
                            pressed: true,
                            modifiers,
                            ..
                        } if modifiers.command
                    )
            });
        }
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // Restored tabs whose chat, file or directory the probe found missing go.
        self.apply_layout_probes(ctx);
        // The current chat and the shown document follow the active tab.
        self.follow_layout();
        self.follow_file_tabs(ctx.input(|i| i.focused));
        #[cfg(target_os = "macos")]
        super::macos_dnd::install_for_frame(ctx, frame);
        #[cfg(target_os = "macos")]
        super::macos_title_bar::keep_title_bar_drags(frame);
        #[cfg(not(target_os = "macos"))]
        let _ = frame;
        self.bind_git_ctx(ctx);
        self.sync_browser_tabs(ctx);
        self.guard_editor_exit(ctx);
        self.poll_windows_clipboard_image_paste(ctx);
        self.handle_hold_space_dictation(ctx);
        self.sync_editor_prefs(ctx);
        self.handle_app_keys(ctx);
        self.consume_dropped_files(ctx);
        self.drain_remote(ctx);
        self.drain_agent(ctx);
        self.send_due_notices(ctx);
        // Chats that finished, failed or need you while nobody looked turn unseen; the ones
        // looked at are seen.
        self.watch_unseen(ctx);
        self.drain_models(ctx);
        self.drain_worktree_ops(ctx);
        self.drain_worktree_setups(ctx);
        self.poll_delegations(ctx);
        self.drain_turn_changes();
        self.drain_rewind_jobs();
        self.drain_chores(ctx);
        if let Some(command) = crate::ui::messages::take_terminal_command(ctx) {
            self.open_command_in_terminal(ctx, &command);
        }
        if let Some(path) = crate::ui::messages::take_open_tool_output(ctx) {
            self.open_tool_output_file(ctx, &path);
        }
        self.drain_local_models(ctx);
        self.drain_voice(ctx);
        self.drain_voice_models(ctx);
        self.drain_ssh_test(ctx);
        self.drain_image_jobs(ctx);
        self.drain_settings_probes(ctx);
        self.pin_observed_host_keys();
        self.drain_oauth(ctx);
        self.drain_cli_agents(ctx);
        self.ensure_update_checked(ctx, false);
        self.drain_update_check(ctx);
        self.drain_update_install();
        self.start_git_worker();
        if !self.uses_local_daemon() {
            super::delegation::watch(ctx);
        }
        self.ensure_active_models_fetched(ctx);
        self.drain_git(ctx);
        self.drain_commit_gen(ctx);
        self.drain_title_gen(ctx);
        self.drain_compaction(ctx);
        self.check_external_file_changes(ctx);
        self.sync_chats_from_disk(ctx);
        self.poll_git_changes(ctx);
        self.attach_autonomous_turns(ctx);
        crate::agent::acp::set_reap_policy(
            self.conv.settings.acp_idle_minutes,
            self.conv.settings.acp_max_live_agents,
        );
        self.prewarm_typed_acp_chat(ctx);
        self.keep_awake
            .set(self.conv.settings.keep_awake_while_working && self.agent_is_working());
        self.persist_drafts(ctx);
        self.poll_layout_json(ctx);
        self.poll_content_search(ctx);
        self.poll_pull_requests(ctx);

        // A focus event runs these checks again when returning to an idle background window.
        if ctx.input(|i| i.focused) && !self.conv.editor.documents.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }

        let any_assistant_streaming = self.conv.workspaces.iter().any(|w| {
            w.sessions.iter().any(|s| {
                s.messages
                    .last()
                    .is_some_and(|m| m.role == MsgRole::Assistant && m.streaming)
            })
        });
        let any_daemon_bg_tools = self
            .flow
            .sessions
            .values()
            .any(|r| r.remote_background_tools);
        if self.any_waiting_response()
            || any_assistant_streaming
            || crate::agent::acp::any_background_tools()
            || any_daemon_bg_tools
            || self.conv.voice_ui.transcribing
            || self.conv.voice_ui.recording
        {
            // Agent events repaint on arrival; this only drives the "working" animations.
            let interval = if ctx.input(|i| i.focused) {
                std::time::Duration::from_millis(50)
            } else {
                crate::theme::UNFOCUSED_ANIMATION_FRAME
            };
            ctx.request_repaint_after(interval);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.browser_tabs.begin_frame();
        self.conv.composer.last_card_rect = None;
        // Panel/child sizing caches may still describe the previous viewport on the
        // first resize pass. Resolve them before presenting the newly sized window.
        let viewport_size = ui.ctx().content_rect().size();
        let resized = ui.ctx().data_mut(|data| {
            let id = egui::Id::new("oxi_layout_viewport_size");
            let previous = data.get_temp::<egui::Vec2>(id);
            data.insert_temp(id, viewport_size);
            previous.is_some_and(|size| size != viewport_size)
        });
        if resized {
            ui.ctx().request_discard("viewport resized");
        }
        super::frame_stats::record(ui.ctx(), frame.info().cpu_usage);
        crate::theme::set_chat_column_max_width(ui.ctx(), self.conv.settings.chat_column_max_width);
        ui.ctx().layer_painter(LayerId::background()).rect_filled(
            ui.ctx().content_rect(),
            0,
            c_bg_main(),
        );
        crate::ui::window_chrome::title_bar_drag_strip(ui);

        // Persistent status bar (settings/terminal toggles + branch) — claims the very
        // bottom strip of the window, below the terminal panel. It stays visible on Settings too;
        // clicking any non-settings toggle leaves Settings and returns to the normal chat layout.
        if !self.distraction_free() {
            self.render_status_bar(ui);
        }

        // Bottom terminal panel (added before the CentralPanel so it claims the bottom strip and
        // the chat area fills what's left). Hidden while the settings page is open.
        if self.conv.terminal_panel.open && !self.conv.settings_page.open {
            self.render_terminal_panel(ui);
        }

        // Composer lives in the chat column (see `render_main_area`) so the sidebar can span the
        // full window height and stays aligned with the centered transcript column.
        egui::CentralPanel::default()
            .frame(Frame::new().fill(c_bg_main()))
            .show(ui, |ui| {
                if self.conv.settings_page.open {
                    self.render_settings_page(ui);
                } else {
                    self.render_main_area(ui);
                }
            });

        if crate::ui::window_chrome::sidebar_toggle(ui, self.conv.sidebar.open) {
            self.request_settings_exit(super::state::SettingsExitAction::ToggleSidebar);
        }
        self.render_history_buttons(ui);
        let right_shown = self.conv.right_sidebar.open && !self.conv.settings_page.open;
        if crate::ui::window_chrome::right_sidebar_toggle(ui, right_shown) {
            // Settings covers an open right sidebar: leaving Settings is what reveals it.
            let action = if self.conv.right_sidebar.open && self.conv.settings_page.open {
                super::state::SettingsExitAction::BackToChat
            } else {
                super::state::SettingsExitAction::ToggleRightSidebar
            };
            self.request_settings_exit(action);
        }

        self.render_file_picker(ui.ctx());

        // Shared destructive-action confirmation modal, on top of everything.
        self.render_confirm_prompt(ui.ctx());
        self.render_setup_script_editor(ui.ctx());
        self.render_comment_draft(ui.ctx());
        self.render_pr_dialog(ui.ctx());
        self.render_remote_dialog(ui.ctx());
        self.render_remote_terminal_job(ui.ctx());
        self.render_server_rename_dialog(ui.ctx());
        self.render_editor_prompt(ui.ctx());
        self.render_shortcuts_sheet(ui.ctx());
        crate::ui::image_viewer::show(ui.ctx());
        crate::ui::text_attachment::show(
            ui.ctx(),
            self.text_attachment_scope(),
            &mut self.conv.composer.pending_texts,
        );
        self.render_activity_window(ui.ctx());
        self.render_session_import(ui.ctx());
        // Above every other dialog: a command is blocked until the person answers.
        crate::askpass::show(ui.ctx());
        self.route_opened_links(ui.ctx());
        self.render_drag_drop_overlay(ui.ctx());
        crate::ui::chrome::render_toast(ui.ctx());
        self.sync_native_webview(ui.ctx(), frame);
        // Last, so the check marks see every toggle made this frame (keys, menu, buttons).
        #[cfg(target_os = "macos")]
        self.sync_menu_bar(ui.ctx());
    }
}

impl OxiApp {
    /// Push-to-dictate: while the composer is focused, holding unmodified Space for a short
    /// threshold starts recording; releasing it stops and transcribes. A normal tap remains a
    /// normal space because TextEdit still receives the original key events.
    fn handle_hold_space_dictation(&mut self, ctx: &egui::Context) {
        const HOLD_SECS: f32 = 0.28;

        let composer_has_focus = ctx.memory(|m| m.has_focus(egui::Id::new("composer_input")));
        let eligible = self.conv.settings.dictation.enabled
            && !self.conv.settings_page.open
            && self.conv.shortcuts_query.is_none()
            && !self.any_modal_open(ctx)
            && !self.conv.voice_ui.transcribing
            && (!self.conv.voice_ui.recording || self.conv.voice_ui.hold_space_active)
            && composer_has_focus;
        let (pressed, down, modifiers) = ctx.input(|i| {
            (
                i.events.iter().any(|e| {
                    matches!(
                        e,
                        egui::Event::Key {
                            key: Key::Space,
                            pressed: true,
                            repeat: false,
                            ..
                        }
                    )
                }),
                i.key_down(Key::Space),
                i.modifiers,
            )
        });

        if !eligible || !modifiers.is_none() {
            if self.conv.voice_ui.hold_space_active && self.conv.voice_ui.recording {
                self.toggle_dictation();
            }
            self.conv.voice_ui.hold_space_pressed_at = None;
            self.conv.voice_ui.hold_space_draft = None;
            self.conv.voice_ui.hold_space_active = false;
            return;
        }

        if pressed && self.conv.voice_ui.hold_space_pressed_at.is_none() {
            self.conv.voice_ui.hold_space_pressed_at = Some(std::time::Instant::now());
            self.conv.voice_ui.hold_space_draft = Some(self.conv.composer.input.clone());
        }
        if down
            && !self.conv.voice_ui.hold_space_active
            && self
                .conv
                .voice_ui
                .hold_space_pressed_at
                .is_some_and(|at| at.elapsed().as_secs_f32() >= HOLD_SECS)
        {
            // Remove the initial/key-repeat spaces inserted by TextEdit during the threshold
            // frames, preserving whatever draft existed before Space was pressed.
            if let Some(draft) = self.conv.voice_ui.hold_space_draft.as_ref() {
                self.conv.composer.input.clone_from(draft);
            }
            self.toggle_dictation();
            self.conv.voice_ui.hold_space_active = self.conv.voice_ui.recording;
        }
        if self.conv.voice_ui.hold_space_active {
            // Suppress auto-repeat at the source. Restoring a saved draft each frame
            // would undo edits and could resurrect a message after Send.
            ctx.input_mut(|i| {
                i.events
                    .retain(|event| !matches!(event, egui::Event::Text(text) if text == " "))
            });
        }
        if !down {
            if self.conv.voice_ui.hold_space_active && self.conv.voice_ui.recording {
                self.toggle_dictation();
            }
            self.conv.voice_ui.hold_space_pressed_at = None;
            self.conv.voice_ui.hold_space_draft = None;
            self.conv.voice_ui.hold_space_active = false;
        } else if self.conv.voice_ui.hold_space_pressed_at.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
    }

    /// egui-winit consumes Ctrl+V while asking arboard for text. A Windows clipboard containing
    /// only a screenshot therefore produces neither `Event::Paste` nor a usable key event.
    /// Poll the physical chord before rendering and attach the bitmap once per key press.
    #[cfg(windows)]
    fn poll_windows_clipboard_image_paste(&mut self, ctx: &egui::Context) {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL};

        if self.conv.shortcuts_query.is_some()
            || !ctx.memory(|m| m.has_focus(egui::Id::new("composer_input")))
        {
            self.clipboard_image_paste_key_down = false;
            return;
        }

        // SAFETY: GetAsyncKeyState has no pointer arguments and is safe for GUI-thread polling.
        let down =
            unsafe { GetAsyncKeyState(VK_CONTROL as i32) < 0 && GetAsyncKeyState('V' as i32) < 0 };
        if down && !self.clipboard_image_paste_key_down {
            // Clipboard access can transiently fail when another Windows process still owns the
            // global clipboard lock. Keep retrying on subsequent frames while Ctrl+V is held,
            // and latch only after an image was actually consumed.
            self.clipboard_image_paste_key_down = self.paste_clipboard_image();
            if !self.clipboard_image_paste_key_down {
                ctx.request_repaint_after(std::time::Duration::from_millis(16));
            }
        } else if !down {
            self.clipboard_image_paste_key_down = false;
        }
    }

    #[cfg(not(windows))]
    fn poll_windows_clipboard_image_paste(&mut self, _ctx: &egui::Context) {}

    pub(super) fn handle_app_keys(&mut self, ctx: &egui::Context) {
        self.send_keys_to_page(ctx);
        let sheet_was_open = self.conv.shortcuts_query.is_some();
        if sheet_was_open {
            // Some macOS menu shortcuts arrive as actions, without a key event.
            use super::commands::AppAction;
            self.pending_app_actions
                .retain(|action| matches!(action, AppAction::KeyboardShortcuts | AppAction::Quit));
        }
        self.run_pending_app_actions(ctx);
        if sheet_was_open || !self.any_modal_open(ctx) {
            self.handle_shortcuts_sheet_key(ctx);
        }
        // The sheet owns the whole key press, including the frame that dismisses it.
        if sheet_was_open || self.conv.shortcuts_query.is_some() {
            return;
        }
        self.handle_font_size_keys(ctx);
        self.handle_editor_tab_keys(ctx);
        self.handle_global_shortcuts(ctx);
    }

    /// Global shortcuts that work outside the composer TextEdit.
    /// Cmd/Ctrl+N new chat, Cmd/Ctrl+` (and Ctrl+` on macOS) terminal, Cmd/Ctrl+B chats sidebar,
    /// Cmd/Ctrl+Alt+B the right sidebar, Cmd/Ctrl+Shift+B shows Source Control in it,
    /// Cmd/Ctrl+Alt+Shift+B a new browser tab, Cmd/Ctrl+E workspace explorer, Cmd/Ctrl+Shift+N opens
    /// the scratchpad, Cmd/Ctrl+P opens any workspace file, Cmd/Ctrl+Shift+P the
    /// command palette, Cmd/Ctrl+, settings,
    /// Cmd/Ctrl+S saves, Cmd/Ctrl+T opens a terminal tab, Cmd/Ctrl+W closes the editor or terminal
    /// tab, Cmd/Ctrl+F finds (Cmd+G / F3 next, with Shift previous), F12 goes to the
    /// definition under the caret, Cmd/Ctrl+R lists the file's symbols, Cmd/Ctrl+Shift+R the
    /// project's, Ctrl+G (macOS) goes to a line, Cmd/Ctrl+. stops a run.
    pub(super) fn handle_global_shortcuts(&mut self, ctx: &egui::Context) {
        if self.any_modal_open(ctx) {
            return;
        }
        let cmd = Modifiers::COMMAND;
        let cmd_shift = Modifiers::COMMAND.plus(Modifiers::SHIFT);
        // A focused terminal (a tab, or a pane of the panel or its find bar) owns Escape, Find
        // Next/Previous, Cmd/Ctrl+\ and the prompt-stepping arrows: they go to the PTY or the
        // panel's own find bar. Terminals are not drawn while Settings is open, so their focus
        // flags are stale there.
        let terminal_focused = matches!(
            self.key_focus(ctx),
            super::terminal_tabs::KeyFocus::TerminalTab
                | super::terminal_tabs::KeyFocus::TerminalPanel
        );
        // ⌘T, ⌘W, and off macOS Ctrl+Shift+W in a terminal.
        self.handle_tab_command_keys(ctx);
        let (
            new_chat,
            toggle_term,
            toggle_sidebar,
            show_explorer,
            show_source_control,
            show_history,
            toggle_right_sidebar,
            new_browser_tab,
            open_file,
            command_palette,
            open_settings,
            open_scratchpad,
            save_file,
            reopen_tab,
            find_file,
            find_replace,
            find_next,
            find_previous,
            goto_definition,
            find_references,
            find_in_files,
            goto_symbol,
            goto_project_symbol,
            goto_line,
            stop,
            escape,
            selection_to_chat,
        ) = ctx.input(|i| {
            (
                i.modifiers.matches_exact(cmd) && i.key_pressed(Key::N),
                // macOS keeps Cmd+` for cycling windows; Ctrl+` (VS Code's binding) works there.
                (i.modifiers.matches_exact(cmd)
                    || (cfg!(target_os = "macos") && i.modifiers.matches_exact(Modifiers::CTRL)))
                    && i.key_pressed(Key::Backtick),
                i.modifiers.matches_exact(cmd) && i.key_pressed(Key::B),
                i.modifiers.matches_exact(cmd) && i.key_pressed(Key::E),
                i.modifiers.matches_exact(cmd_shift) && i.key_pressed(Key::B),
                i.modifiers.matches_exact(cmd_shift) && i.key_pressed(Key::H),
                i.modifiers.matches_exact(cmd.plus(Modifiers::ALT)) && i.key_pressed(Key::B),
                i.modifiers.matches_exact(cmd_shift.plus(Modifiers::ALT)) && i.key_pressed(Key::B),
                i.modifiers.matches_exact(cmd) && i.key_pressed(Key::P),
                i.modifiers.matches_exact(cmd_shift) && i.key_pressed(Key::P),
                i.modifiers.matches_exact(cmd) && i.key_pressed(Key::Comma),
                i.modifiers.matches_exact(cmd_shift) && i.key_pressed(Key::N),
                i.modifiers.matches_exact(cmd) && i.key_pressed(Key::S),
                i.modifiers.matches_exact(cmd_shift) && i.key_pressed(Key::T),
                i.modifiers.matches_exact(cmd) && i.key_pressed(Key::F),
                // Sublime's Replace: Cmd+Alt+F on macOS (Cmd+H hides the app), Ctrl+H elsewhere.
                if cfg!(target_os = "macos") {
                    i.modifiers.matches_exact(cmd.plus(Modifiers::ALT)) && i.key_pressed(Key::F)
                } else {
                    i.modifiers.matches_exact(cmd) && i.key_pressed(Key::H)
                },
                (i.modifiers.matches_exact(cmd) && i.key_pressed(Key::G))
                    || (i.modifiers.is_none() && i.key_pressed(Key::F3)),
                (i.modifiers.matches_exact(cmd_shift) && i.key_pressed(Key::G))
                    || (i.modifiers.matches_exact(Modifiers::SHIFT) && i.key_pressed(Key::F3)),
                i.modifiers.is_none() && i.key_pressed(Key::F12),
                i.modifiers.matches_exact(Modifiers::SHIFT) && i.key_pressed(Key::F12),
                i.modifiers.matches_exact(cmd_shift) && i.key_pressed(Key::F),
                i.modifiers.matches_exact(cmd) && i.key_pressed(Key::R),
                i.modifiers.matches_exact(cmd_shift) && i.key_pressed(Key::R),
                // Sublime's Goto Line. Only macOS: elsewhere Ctrl+G is Find Next here.
                cfg!(target_os = "macos")
                    && i.modifiers.matches_exact(Modifiers::CTRL)
                    && i.key_pressed(Key::G),
                i.modifiers.matches_exact(cmd) && i.key_pressed(Key::Period),
                i.key_pressed(Key::Escape),
                i.modifiers.matches_exact(cmd.plus(Modifiers::ALT)) && i.key_pressed(Key::L),
            )
        });
        let find_next = find_next && !terminal_focused;
        let find_previous = find_previous && !terminal_focused;
        let escape = escape && !terminal_focused;

        // Ctrl+Tab (and ⌘⇧] / [ on macOS) steps through the tabs, in strip order. The presses are
        // taken out of the input so a focused composer or editor never sees them.
        let chat_step = ctx.input_mut(|i| {
            let ctrl_tab = i.modifiers.ctrl
                && !i.modifiers.alt
                && !i.modifiers.mac_cmd
                && i.key_pressed(Key::Tab);
            if !ctrl_tab {
                return None;
            }
            i.events
                .retain(|event| !matches!(event, egui::Event::Key { key: Key::Tab, .. }));
            Some(if i.modifiers.shift {
                TabStep::Previous
            } else {
                TabStep::Next
            })
        });
        let chat_step = chat_step.or_else(|| ctx.input_mut(super::tab_strip::take_tab_bracket));
        // ⌘1–9 (Alt+1–9 elsewhere) picks a tab of the strip (without one, an open document:
        // `handle_editor_tab_keys` has taken the key already).
        // A pending Cmd/Ctrl+K chord owns the digit (⌘K ⌘1 folds).
        let tab_digit = if self.conv.settings_page.open
            || self.conv.editor.file_picker_open
            || super::file_explorer::chord_pending(ctx)
        {
            None
        } else {
            ctx.input_mut(super::tab_strip::take_tab_digit)
        };
        // Tab-style switching (⌥⌘← / → through the sidebar's chats and chatless rows, ⌥⌘↓ / ↑
        // to show more or less of the open chat's project). While a document shows,
        // `handle_editor_tab_keys` has already taken ← / → for its tabs.
        let sidebar_step = ctx.input_mut(super::sidebar::stepping::take_sidebar_step);
        // ⌥⇧⌘↑ / ⌥⇧⌘↓ (Ctrl+Shift+Alt+Up / Down elsewhere) step through the chat's prompts while
        // the transcript shows (kept off ⌥⌘↑ / ↓, which fold/unfold the sidebar project, and
        // Ctrl+Alt+Up / Down, which add editor carets off macOS).
        let prompt_step = if terminal_focused
            || self.conv.settings_page.open
            || self.conv.editor.file_picker_open
            || self.editor_in_front()
        {
            None
        } else {
            ctx.input_mut(|i| {
                let modifiers = super::conversation::prompt_step_modifiers();
                if i.consume_key(modifiers, Key::ArrowUp) {
                    Some(true)
                } else if i.consume_key(modifiers, Key::ArrowDown) {
                    Some(false)
                } else {
                    None
                }
            })
        };
        if let Some(back) = prompt_step {
            self.request_user_prompt_step(ctx, back);
        }
        // Cmd/Ctrl+\ moves focus to the other group (narrow, it swaps the group shown). The
        // press is taken out of the input so it never reaches a text field (or a PTY, as 0x1c)
        // later this frame.
        if !terminal_focused
            && !self.conv.settings_page.open
            && !self.conv.editor.file_picker_open
            && self
                .active_layout()
                .is_some_and(super::layout::Layout::is_split)
            && ctx
                .input_mut(|i| i.modifiers.matches_exact(cmd) && i.consume_key(cmd, Key::Backslash))
        {
            self.focus_other_group();
        }
        let goto_chat =
            ctx.input(|i| i.modifiers.matches_exact(cmd_shift) && i.key_pressed(Key::O));
        let search_chats =
            ctx.input(|i| i.modifiers.matches_exact(cmd_shift) && i.key_pressed(Key::E));
        // ⌃⌘1…9 on macOS (Ctrl+Shift+1…9 elsewhere) switches servers in picker order (1 = Local,
        // 2…9 = saved SSH hosts). Consumed before `take_project_digit`.
        let server_digit =
            if super::file_explorer::chord_pending(ctx) || self.conv.editor.file_picker_open {
                None
            } else {
                ctx.input_mut(take_server_digit)
            };
        // Ctrl+1…9 (⌃ on macOS, where ⌘1…9 picks editor tabs) opens the nth sidebar project.
        // A pending Cmd/Ctrl+K chord owns the digit (Ctrl+K Ctrl+1 folds, off macOS).
        let project_digit = if super::file_explorer::chord_pending(ctx) {
            None
        } else {
            ctx.input_mut(take_project_digit)
        };
        let distraction_free = ctx.input(|i| {
            if cfg!(target_os = "macos") {
                i.modifiers.matches_exact(cmd_shift.plus(Modifiers::CTRL)) && i.key_pressed(Key::F)
            } else {
                i.modifiers.matches_exact(Modifiers::SHIFT) && i.key_pressed(Key::F11)
            }
        });
        if distraction_free && !self.conv.settings_page.open {
            self.toggle_distraction_free();
        }
        // egui's exact match lets an extra Ctrl through, so ⌃⇧⌘F also reads as ⇧⌘F.
        let find_in_files = find_in_files && !distraction_free;
        let pickers_free = !self.conv.settings_page.open && !self.conv.editor.file_picker_open;
        if let Some(step) = chat_step
            && pickers_free
        {
            // The strip's tabs, chats and files alike. A worktree without tabs yet walks the
            // open files in the editor, as in Sublime, and the chats over the chat.
            if !self.step_tab(step) {
                if self.conv.editor.active_document().is_some() {
                    self.cycle_editor_tab(step.back());
                } else {
                    self.cycle_chat(step.back());
                }
            }
        }
        if let Some(n) = tab_digit
            && pickers_free
        {
            self.select_tab(n);
        }
        if let Some(step) = sidebar_step
            && pickers_free
        {
            use super::sidebar::stepping::SidebarStep;
            match step {
                SidebarStep::Next => self.step_sidebar(ctx, false),
                SidebarStep::Previous => self.step_sidebar(ctx, true),
                SidebarStep::More => self.sidebar_show_more(),
                SidebarStep::Less => self.sidebar_show_less(),
            }
        }
        if goto_chat && pickers_free {
            self.open_file_picker_with("#");
        }
        if let Some(slot) = server_digit {
            self.switch_server_slot(slot);
        }
        if let Some(n) = project_digit
            && pickers_free
            && let Some(&wi) = self.sidebar_projects().get(n - 1)
        {
            self.switch_to_project(wi);
        }

        if new_chat {
            self.request_settings_exit(super::state::SettingsExitAction::NewChat);
        }
        if toggle_term {
            self.request_settings_exit(super::state::SettingsExitAction::ToggleTerminal);
        }
        if toggle_sidebar {
            self.request_settings_exit(super::state::SettingsExitAction::ToggleSidebar);
        }
        if show_explorer {
            self.request_settings_exit(super::state::SettingsExitAction::ShowExplorer);
        }
        if show_source_control {
            self.request_settings_exit(super::state::SettingsExitAction::ShowSourceControl);
        }
        if show_history || search_chats {
            self.request_settings_exit(super::state::SettingsExitAction::ShowHistory {
                search: search_chats,
            });
        }
        if toggle_right_sidebar {
            self.request_settings_exit(super::state::SettingsExitAction::ToggleRightSidebar);
        }
        if new_browser_tab && pickers_free {
            self.request_settings_exit(super::state::SettingsExitAction::NewBrowserTab);
        }
        if open_file && !self.conv.settings_page.open && !self.conv.editor.file_picker_open {
            self.open_file_picker();
        }
        if command_palette && !self.conv.settings_page.open && !self.conv.editor.file_picker_open {
            self.open_file_picker_with(">");
        }
        if open_settings {
            self.toggle_settings_page();
        }
        if self.conv.settings_page.open {
            if save_file {
                let saved = self
                    .with_settings_scope(|app| app.settings_dirty() && app.save_settings_page());
                if saved {
                    self.conv.settings_page.saved_at = Some(ctx.input(|i| i.time));
                }
            }
            if find_file {
                self.conv.settings_page.focus_search = true;
            }
        }
        if open_scratchpad && !self.conv.settings_page.open && !self.conv.editor.file_picker_open {
            self.open_scratchpad();
        }
        if save_file
            && !self.conv.settings_page.open
            && self.conv.editor.active_document().is_some()
        {
            self.save_editor_file(ctx);
        }
        if reopen_tab
            && !terminal_focused
            && !self.conv.settings_page.open
            && !self.conv.editor.file_picker_open
        {
            self.reopen_closed_tab();
        }
        if find_file
            && !self.conv.settings_page.open
            && !self.conv.editor.file_picker_open
            && !self.editor_in_front()
            && self.terminal_tab_in_front().is_none()
            && self.browser_tab_in_front().is_none()
        {
            self.open_chat_find();
        }
        if (find_file || find_replace)
            && !self.conv.settings_page.open
            && self.editor_in_front()
            && self.conv.editor.active_document().is_some()
        {
            self.conv.editor.open_find(find_replace);
            ctx.memory_mut(|memory| {
                memory.request_focus(egui::Id::new(super::file_explorer::FIND_FIELD_ID));
            });
        }
        if (find_next || find_previous)
            && !self.conv.settings_page.open
            && self.editor_in_front()
            && self.conv.editor.active_document().is_some()
        {
            self.conv.editor.find_step(find_next);
        }
        if goto_definition
            && !self.conv.settings_page.open
            && self.conv.editor.active_document().is_some_and(|document| {
                crate::code_nav::language_for_path(&document.path).is_some()
            })
        {
            self.conv.editor.goto_definition_requested = true;
        }
        // The editor's context menu asks for references through egui memory.
        let find_references = find_references
            || ctx.data_mut(|data| {
                data.remove_temp::<()>(egui::Id::new(super::file_explorer::FIND_REFERENCES_REQUEST))
                    .is_some()
            });
        if find_references
            && !self.conv.settings_page.open
            && self.conv.editor.active_document().is_some_and(|document| {
                crate::code_nav::language_for_path(&document.path).is_some()
            })
        {
            self.find_references_at_caret(ctx);
        }
        if find_in_files && !self.conv.editor.file_picker_open {
            self.request_settings_exit(super::state::SettingsExitAction::ShowSearch);
        }
        let editing = !self.conv.settings_page.open
            && !self.conv.editor.file_picker_open
            && self
                .conv
                .editor
                .active_document()
                .is_some_and(|document| document.media.is_none());
        if selection_to_chat && editing {
            self.add_editor_selection_to_chat();
        }
        if goto_symbol && editing {
            self.open_file_picker_with("@");
        } else if goto_line && editing {
            self.open_file_picker_with(":");
        }
        if goto_project_symbol
            && !self.conv.settings_page.open
            && !self.conv.editor.file_picker_open
        {
            self.open_project_symbol_picker(ctx);
        }
        if stop && self.any_waiting_response() {
            self.send_abort();
        }
        // Escape: leave settings, close the editor find panel, or hand focus back to the
        // editor/composer. Skip when the terminal panel is showing so Escape stays available to
        // the PTY (the terminal is hidden while Settings is open, so Escape works there
        // regardless). Escape for the shared confirm modal is handled by the modal itself.
        // The closes below take the key, so nothing drawn later this frame (the approval card's
        // Escape = Deny) acts on it a second time.
        let take_escape = || ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        if escape && self.conv.editor.file_picker_open {
            self.cancel_file_picker();
            take_escape();
        } else if escape && self.conv.editor.find_open {
            self.conv.editor.close_find();
            take_escape();
        } else if escape && self.chat_find_open() && !self.conv.settings_page.open {
            self.close_chat_find(self.active_session_key());
            take_escape();
        } else if escape && self.conv.settings_page.open && !egui::Popup::is_any_open(ctx) {
            if !self.conv.settings_page.search.is_empty() {
                // First Escape clears a settings search; the next one leaves.
                self.conv.settings_page.search.clear();
            } else if self.conv.settings_page.tab == super::state::SettingsTab::Providers
                && self.conv.settings_page.provider_detail_open
            {
                // First Escape returns from a provider detail page to the Providers list.
                self.conv.settings_page.provider_detail_open = false;
            } else if self.with_settings_scope(|app| app.settings_dirty()) {
                self.request_settings_exit(super::state::SettingsExitAction::BackToChat);
            } else {
                self.close_settings_page();
            }
            take_escape();
        } else if escape
            && !self.conv.terminal_panel.open
            && !self.confirm_prompt_open()
            && self.editor_in_front()
            && self.conv.editor.active_document().is_some()
        {
            // Escape in the editor closes the completion list, then drops the extra selections
            // and keeps the primary one, like Sublime. Focus stays in (or returns to) the
            // editing surface.
            if let Some(document) = self.conv.editor.active_document_mut()
                && document.view.completion.take().is_none()
            {
                document.view.extra.clear();
            }
            self.conv.editor.focus_editor_next_frame = true;
        } else if escape
            && !self.conv.terminal_panel.open
            && !self.confirm_prompt_open()
            && self.active_pending_approval().is_none()
        {
            self.focus_active_view_next_frame();
        }
    }
}

/// Takes ⌃⌘1…9 (macOS) or Ctrl+Shift+1…9 (Windows/Linux) for switching servers in picker order.
fn take_server_digit(input: &mut egui::InputState) -> Option<usize> {
    let pressed = |event: &egui::Event| match event {
        egui::Event::Key {
            key,
            physical_key,
            pressed: true,
            modifiers,
            ..
        } if if cfg!(target_os = "macos") {
            modifiers.ctrl && modifiers.mac_cmd && !modifiers.alt && !modifiers.shift
        } else {
            modifiers.ctrl && modifiers.shift && !modifiers.alt && !modifiers.mac_cmd
        } =>
        {
            super::file_explorer::digit(physical_key.unwrap_or(*key))
        }
        _ => None,
    };
    let position = input
        .events
        .iter()
        .position(|event| pressed(event).is_some())?;
    pressed(&input.events.remove(position))
}

/// Takes a Ctrl+digit press (Ctrl alone: no Alt, which is AltGr on Windows, nor Shift or Cmd)
/// out of the input and returns its digit, 1…9. The physical key decides, so layouts that type
/// digits with Shift (AZERTY) still work.
fn take_project_digit(input: &mut egui::InputState) -> Option<usize> {
    let pressed = |event: &egui::Event| match event {
        egui::Event::Key {
            key,
            physical_key,
            pressed: true,
            modifiers,
            ..
        } if modifiers.ctrl && !modifiers.alt && !modifiers.shift && !modifiers.mac_cmd => {
            super::file_explorer::digit(physical_key.unwrap_or(*key))
        }
        _ => None,
    };
    let position = input
        .events
        .iter()
        .position(|event| pressed(event).is_some())?;
    pressed(&input.events.remove(position))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_sheet_owns_keys_and_reopens_with_an_empty_search() {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        app.conv.settings_page.open = true;
        app.conv.settings_page.search = "models".into();
        app.conv.settings_page.focus_search = false;
        let ctx = egui::Context::default();
        let press = |app: &mut OxiApp, modifiers, key| {
            ctx.input_mut(|input| {
                input.modifiers = modifiers;
                input.events = vec![egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: false,
                    modifiers,
                }];
            });
            app.handle_app_keys(&ctx);
        };
        let toggle = Modifiers::COMMAND.plus(Modifiers::SHIFT);
        press(&mut app, toggle, Key::Slash);
        app.conv.shortcuts_query.as_mut().unwrap().push_str("send");
        press(&mut app, Modifiers::COMMAND, Key::F);
        assert!(!app.conv.settings_page.focus_search);
        press(&mut app, toggle, Key::Questionmark);
        assert!(app.conv.shortcuts_query.is_none());
        app.toggle_shortcuts_sheet();
        assert_eq!(app.conv.shortcuts_query.as_deref(), Some(""));
        press(&mut app, Modifiers::NONE, Key::Escape);
        assert!(app.conv.shortcuts_query.is_none());
        assert!(!ctx.input(|i| i.key_pressed(Key::Escape)));
        assert_eq!(app.conv.settings_page.search, "models");
        press(&mut app, Modifiers::COMMAND, Key::F);
        assert!(app.conv.settings_page.focus_search);
    }

    /// Feeds one key press to the app's key handling.
    fn press(ctx: &egui::Context, app: &mut OxiApp, modifiers: Modifiers, key: Key) {
        ctx.input_mut(|input| {
            input.modifiers = modifiers;
            input.events = vec![egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers,
            }];
        });
        app.handle_app_keys(ctx);
    }

    #[test]
    fn cmd_e_focuses_explorer_files_and_cmd_shift_f_focuses_search() {
        use crate::app::right_sidebar::ExplorerView;
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        if app.conv.right_sidebar.open {
            app.toggle_right_sidebar();
        }
        let ctx = egui::Context::default();
        let cmd_shift = Modifiers::COMMAND.plus(Modifiers::SHIFT);

        press(&ctx, &mut app, Modifiers::COMMAND, Key::E);
        assert!(app.explorer_shown(ExplorerView::Files));
        press(&ctx, &mut app, Modifiers::COMMAND, Key::E);
        assert!(
            app.explorer_shown(ExplorerView::Files),
            "a second press keeps Files shown"
        );

        app.conv.project_search.focus_query = false;
        press(&ctx, &mut app, cmd_shift, Key::F);
        assert!(app.explorer_shown(ExplorerView::Search));
        assert!(app.conv.project_search.focus_query, "the query takes focus");
        press(&ctx, &mut app, cmd_shift, Key::F);
        assert!(app.explorer_shown(ExplorerView::Search));

        press(&ctx, &mut app, Modifiers::COMMAND, Key::E);
        assert!(app.explorer_shown(ExplorerView::Files));
        assert_eq!(
            app.conv.settings.right_sidebar_tab,
            crate::settings::RightSidebarTab::Explorer,
            "the tab is remembered"
        );
        app.toggle_right_sidebar();
    }

    #[test]
    fn cmd_b_only_shows_and_hides_the_left_sidebar() {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        let ctx = egui::Context::default();
        let right = app.conv.right_sidebar;
        let left_open = app.conv.sidebar.open;

        press(&ctx, &mut app, Modifiers::COMMAND, Key::B);
        assert_eq!(app.conv.sidebar.open, !left_open);
        press(&ctx, &mut app, Modifiers::COMMAND, Key::B);
        assert_eq!(app.conv.sidebar.open, left_open);
        assert_eq!(
            app.conv.right_sidebar, right,
            "the right sidebar is left alone"
        );
    }

    #[test]
    fn modal_blocks_global_escape_from_closing_settings_underneath() {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        app.open_settings_page();
        app.conv.sidebar.renaming_server = Some(("devbox".into(), "Dev Box".into()));
        let ctx = egui::Context::default();
        ctx.input_mut(|input| {
            input.events = vec![egui::Event::Key {
                key: Key::Escape,
                physical_key: Some(Key::Escape),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }];
        });
        app.handle_app_keys(&ctx);
        assert!(
            app.conv.settings_page.open,
            "Escape should be left to the modal instead of closing Settings underneath"
        );
    }
}
