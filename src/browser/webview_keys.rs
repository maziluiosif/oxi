//! Keys while a page has keyboard focus, before anything else in the app sees them.
//!
//! A focused native WebView takes its keys from the OS, and oxi's window never gets them. So they
//! are looked at on their way there: oxi's own are taken out and handed to egui, and the rest go
//! to the page. Which are oxi's is for the app to say ([`Keeps`]).
//!
//! On macOS the menu bar is asked before the focused view, for a WebView and for a page drawn by
//! oxi alike, so there the page's shortcuts are also kept from the menu.

use std::sync::mpsc;

use eframe::egui::{Event, Key, Modifiers};

use super::webview::Keeps;

/// Hands oxi a key it keeps.
fn hand_over(keys: &mpsc::Sender<Event>, modifiers: Modifiers, key: Key, physical: Option<Key>) {
    for pressed in [true, false] {
        let _ = keys.send(Event::Key {
            key,
            physical_key: physical,
            pressed,
            repeat: false,
            modifiers,
        });
    }
    super::BrowserManager::shared().request_repaint();
}

#[cfg(target_os = "macos")]
pub(super) use mac::KeyMonitor;

#[cfg(target_os = "macos")]
mod mac {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::ptr::NonNull;
    use std::rc::Rc;

    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Sel};
    use objc2::{ClassType as _, MainThreadMarker, Message as _, msg_send, sel};
    use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags, NSEventType, NSView};
    use objc2_foundation::NSString;
    use objc2_web_kit::WKWebView;
    use wry::WryWebView;

    use super::super::selection::REMEMBER;
    use super::*;

    /// Sees every key press and click in the app before AppKit hands it out.
    pub(crate) struct KeyMonitor {
        monitor: Option<Retained<AnyObject>>,
        drawn_page_has_keys: Rc<Cell<bool>>,
    }

    impl KeyMonitor {
        pub(crate) fn new(keeps: Keeps, keys: mpsc::Sender<Event>) -> Self {
            let drawn_page_has_keys = Rc::new(Cell::new(false));
            let watch = Watch {
                keeps,
                keys,
                drawn_page_has_keys: Rc::clone(&drawn_page_has_keys),
                given: RefCell::default(),
            };
            let block = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
                // SAFETY: AppKit passes a live event, and keeps it alive while this runs.
                if watch.takes(unsafe { event.as_ref() }) {
                    std::ptr::null_mut()
                } else {
                    event.as_ptr()
                }
            });
            let mask = NSEventMask::KeyDown
                | NSEventMask::LeftMouseDown
                | NSEventMask::RightMouseDown
                | NSEventMask::OtherMouseDown;
            // SAFETY: the block returns null or the event it was given.
            let monitor =
                unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &block) };
            Self {
                monitor,
                drawn_page_has_keys,
            }
        }

        /// A page oxi draws itself has keyboard focus.
        pub(crate) fn set_drawn_page_has_keys(&self, has: bool) {
            self.drawn_page_has_keys.set(has);
        }
    }

    impl Drop for KeyMonitor {
        fn drop(&mut self) {
            if let Some(monitor) = self.monitor.take() {
                // SAFETY: what `addLocalMonitor…` returned, removed once.
                unsafe { NSEvent::removeMonitor(&monitor) };
            }
        }
    }

    struct Watch {
        keeps: Keeps,
        keys: mpsc::Sender<Event>,
        drawn_page_has_keys: Rc<Cell<bool>>,
        /// Presses given to a page lately, by time and key code. WebKit sends one its page did
        /// nothing with through the app again, meaning it for the menu bar.
        given: RefCell<VecDeque<(f64, u16)>>,
    }

    impl Watch {
        /// Whether `event` ends here.
        fn takes(&self, event: &NSEvent) -> bool {
            let responder = MainThreadMarker::new()
                .and_then(|main| event.window(main))
                .and_then(|window| window.firstResponder());
            let page = responder
                .as_ref()
                .and_then(|responder| responder.downcast_ref::<NSView>())
                .and_then(page_view);
            if event.r#type() != NSEventType::KeyDown {
                // A click in a WebView moves the focus without oxi's window hearing of it.
                super::super::BrowserManager::shared().request_repaint();
                if let Some(page) = page {
                    // And one outside takes it from the page at once.
                    let script = NSString::from_str(REMEMBER);
                    // SAFETY: called on the main thread, where views are.
                    unsafe { page.evaluateJavaScript_completionHandler(&script, None) };
                }
                return false;
            }
            let Some(responder) = responder else {
                return false;
            };
            if page.is_none() && !self.drawn_page_has_keys.get() {
                return false;
            }
            let flags = event.modifierFlags();
            let modifiers = modifiers(flags);
            let characters = event
                .charactersIgnoringModifiers()
                .map(|characters| characters.to_string())
                .unwrap_or_default();
            let (key, physical) = egui_key(&characters, event.keyCode());
            // As oxi's own window has it: the physical key where the layout has no Latin one.
            let key = key.or(physical);
            if key.is_some_and(|key| is_system_key(modifiers, key)) {
                return false;
            }
            let kept = key.filter(|key| (self.keeps)(modifiers, *key, physical));
            let shortcut = modifiers.mac_cmd
                || modifiers.ctrl
                || flags.contains(NSEventModifierFlags::Function);
            let Some(page) = page else {
                // oxi's window passes the page its keys, once the menu bar is out of the way.
                if kept.is_none() && shortcut {
                    responder.keyDown(event);
                    return true;
                }
                return false;
            };
            if let Some(key) = kept {
                hand_over(&self.keys, modifiers, key, physical);
                return true;
            }
            if self.given_before(event) {
                if let Some(edit) = key.and_then(|key| edit_command(modifiers, key)) {
                    // SAFETY: these actions take a sender, which may be nil.
                    unsafe { page.tryToPerform_with(edit, None) };
                }
                return true;
            }
            if modifiers.mac_cmd {
                // SAFETY: `WryWebView` is a `WKWebView`. wry's own override refuses every
                // shortcut, for the menu bar's sake.
                let taken: bool = unsafe {
                    msg_send![super(&*page, WKWebView::class()), performKeyEquivalent: event]
                };
                if !taken {
                    page.keyDown(event);
                }
                return true;
            }
            if shortcut {
                page.keyDown(event);
            }
            shortcut
        }

        /// Notes that a page gets `event` now. True when it did already.
        fn given_before(&self, event: &NSEvent) -> bool {
            let press = (event.timestamp(), event.keyCode());
            let mut given = self.given.borrow_mut();
            if given.contains(&press) {
                return true;
            }
            given.push_back(press);
            if given.len() > 32 {
                given.pop_front();
            }
            false
        }
    }

    /// The page `view` is in, if it is in one. A page's inspector is not.
    fn page_view(view: &NSView) -> Option<Retained<WryWebView>> {
        let mut view = Some(view.retain());
        while let Some(current) = view {
            match current.downcast::<WryWebView>() {
                Ok(page) => return Some(page),
                // SAFETY: called on the main thread, where views are.
                Err(other) => view = unsafe { other.superview() },
            }
        }
        None
    }

    fn modifiers(flags: NSEventModifierFlags) -> Modifiers {
        let cmd = flags.contains(NSEventModifierFlags::Command);
        Modifiers {
            alt: flags.contains(NSEventModifierFlags::Option),
            ctrl: flags.contains(NSEventModifierFlags::Control),
            shift: flags.contains(NSEventModifierFlags::Shift),
            mac_cmd: cmd,
            command: cmd,
        }
    }

    /// The key a press means in the keyboard's layout, and the one at that place on a US keyboard.
    pub(super) fn egui_key(characters: &str, code: u16) -> (Option<Key>, Option<Key>) {
        const PLACES: [Option<Key>; 51] = {
            use Key::*;
            [
                Some(A),
                Some(S),
                Some(D),
                Some(F),
                Some(H),
                Some(G),
                Some(Z),
                Some(X),
                Some(C),
                Some(V),
                Some(IntlBackslash),
                Some(B),
                Some(Q),
                Some(W),
                Some(E),
                Some(R),
                Some(Y),
                Some(T),
                Some(Num1),
                Some(Num2),
                Some(Num3),
                Some(Num4),
                Some(Num6),
                Some(Num5),
                Some(Equals),
                Some(Num9),
                Some(Num7),
                Some(Minus),
                Some(Num8),
                Some(Num0),
                Some(CloseBracket),
                Some(O),
                Some(U),
                Some(OpenBracket),
                Some(I),
                Some(P),
                Some(Enter),
                Some(L),
                Some(J),
                Some(Quote),
                Some(K),
                Some(Semicolon),
                Some(Backslash),
                Some(Comma),
                Some(Slash),
                Some(N),
                Some(M),
                Some(Period),
                Some(Tab),
                Some(Space),
                Some(Backtick),
            ]
        };
        let physical = PLACES.get(usize::from(code)).copied().flatten();
        (Key::from_name(&characters.to_uppercase()), physical)
    }

    /// Shortcuts of macOS and of the app as a whole, which no browser hands its pages: Quit, Hide,
    /// Minimize, the next window, full screen, and the emoji picker.
    pub(super) fn is_system_key(modifiers: Modifiers, key: Key) -> bool {
        modifiers.mac_cmd
            && if modifiers.ctrl {
                matches!(key, Key::F | Key::Space)
            } else {
                matches!(key, Key::Q | Key::H | Key::M | Key::Backtick)
            }
    }

    /// What an editing shortcut does to a page that has no use of its own for it.
    fn edit_command(modifiers: Modifiers, key: Key) -> Option<Sel> {
        if !modifiers.mac_cmd || modifiers.ctrl || modifiers.alt {
            return None;
        }
        Some(match (key, modifiers.shift) {
            (Key::A, false) => sel!(selectAll:),
            (Key::C, false) => sel!(copy:),
            (Key::X, false) => sel!(cut:),
            (Key::V, false) => sel!(paste:),
            (Key::V, true) => sel!(pasteAsPlainText:),
            (Key::Z, false) => sel!(undo:),
            (Key::Z, true) => sel!(redo:),
            _ => return None,
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_press_is_the_key_it_types_and_else_the_one_at_its_place() {
            assert_eq!(egui_key("w", 13), (Some(Key::W), Some(Key::W)));
            // AZERTY types `w` where a US keyboard has Z.
            assert_eq!(egui_key("w", 6), (Some(Key::W), Some(Key::Z)));
            // Shift+] types `}`, and Cyrillic `ц` is on W.
            let brace = Some(Key::CloseCurlyBracket);
            assert_eq!(egui_key("}", 30), (brace, Some(Key::CloseBracket)));
            assert_eq!(egui_key("ц", 13), (None, Some(Key::W)));
            assert_eq!(egui_key("\u{19}", 48), (None, Some(Key::Tab)));
            assert_eq!(egui_key("5", 23).1, Some(Key::Num5));
            assert_eq!(egui_key("\\", 42).1, Some(Key::Backslash));
        }

        #[test]
        fn quitting_and_hiding_are_never_the_pages() {
            let cmd = Modifiers::MAC_CMD | Modifiers::COMMAND;
            for key in [Key::Q, Key::H, Key::M, Key::Backtick] {
                assert!(is_system_key(cmd, key));
                assert!(!is_system_key(Modifiers::NONE, key));
            }
            assert!(is_system_key(cmd | Modifiers::CTRL, Key::F));
            assert!(!is_system_key(cmd, Key::F));
        }
    }
}

#[cfg(target_os = "windows")]
pub(super) use windows::watch;

#[cfg(target_os = "windows")]
mod windows {
    use std::sync::{Arc, Mutex};

    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_KEY_EVENT_KIND, COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN,
        COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN,
    };
    use webview2_com::{AcceleratorKeyPressedEventHandler, FocusChangedEventHandler};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, VK_CONTROL, VK_MENU, VK_OEM_3, VK_OEM_5, VK_RMENU, VK_SHIFT, VK_TAB,
    };
    use wry::{WebView, WebViewExtWindows as _};

    use super::super::{BrowserManager, PageId};
    use super::*;

    /// Takes oxi's keys from `webview`, and notes in `focused` when it gets and loses keyboard
    /// focus. WebView2 reports every Ctrl and Alt combination before its page sees it.
    pub(crate) fn watch(
        webview: &WebView,
        page: &PageId,
        focused: &Arc<Mutex<Option<PageId>>>,
        keeps: Keeps,
        keys: mpsc::Sender<Event>,
    ) -> Result<(), String> {
        let pressed = AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
            let mut code = 0;
            // SAFETY: both only write to the value they are given.
            unsafe {
                args.KeyEventKind(&mut kind)?;
                args.VirtualKey(&mut code)?;
            }
            let down = kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN;
            if let Some(key) = egui_key(code).filter(|_| down) {
                let modifiers = modifiers();
                if keeps(modifiers, key, None) {
                    // SAFETY: called while the event is being handled.
                    unsafe { args.SetHandled(true)? };
                    hand_over(&keys, modifiers, key, None);
                }
            }
            Ok(())
        }));
        let got = FocusChangedEventHandler::create(Box::new({
            let (page, focused) = (page.clone(), Arc::clone(focused));
            move |_, _| {
                *focused.lock().unwrap_or_else(|e| e.into_inner()) = Some(page.clone());
                BrowserManager::shared().request_repaint();
                Ok(())
            }
        }));
        let lost = FocusChangedEventHandler::create(Box::new({
            let (page, focused) = (page.clone(), Arc::clone(focused));
            move |_, _| {
                focused
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take_if(|focused| *focused == page);
                BrowserManager::shared().request_repaint();
                Ok(())
            }
        }));
        let controller = webview.controller();
        // The handlers live as long as the controller, so the tokens to remove them go unused.
        let mut token = 0;
        // SAFETY: called on the GUI thread, which made the controller.
        unsafe {
            controller
                .add_AcceleratorKeyPressed(&pressed, &mut token)
                .and_then(|()| controller.add_GotFocus(&got, &mut token))
                .and_then(|()| controller.add_LostFocus(&lost, &mut token))
        }
        .map_err(|e| format!("cannot watch the WebView's keys: {e}"))
    }

    fn modifiers() -> Modifiers {
        // SAFETY: takes no pointers. The state is that of the key being handled.
        let down = |key: u16| unsafe { GetKeyState(i32::from(key)) } < 0;
        // AltGr is Ctrl and the right Alt to Windows, but it types: AltGr+L is a Polish `ł`.
        let types = down(VK_CONTROL) && down(VK_RMENU);
        let ctrl = down(VK_CONTROL) && !types;
        Modifiers {
            alt: down(VK_MENU) && !types,
            ctrl,
            shift: down(VK_SHIFT),
            mac_cmd: false,
            command: ctrl,
        }
    }

    /// The keys oxi may keep: letters, digits, Tab, the backtick and the backslash.
    fn egui_key(code: u32) -> Option<Key> {
        match u16::try_from(code).ok()? {
            VK_TAB => Some(Key::Tab),
            VK_OEM_3 => Some(Key::Backtick),
            VK_OEM_5 => Some(Key::Backslash),
            _ => {
                let character = char::from_u32(code).filter(char::is_ascii_alphanumeric)?;
                // Lower case letters are the numpad's and function keys' codes.
                (!character.is_ascii_lowercase())
                    .then(|| Key::from_name(character.encode_utf8(&mut [0; 4])))?
            }
        }
    }
}
