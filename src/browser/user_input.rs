//! What the user does in a Chromium page: clicks, scrolling and keys, one after another, in the
//! order they came. A native WebView takes its input from the OS.
//!
//! The browser runs headless, so two things a window would do are done here. On macOS it is told
//! which editing command a key stands for, which AppKit does for a real window. And its clipboard
//! is its own, so text is carried between it and the system's.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{Key, Modifiers};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::chromium::CdpPage;
use super::page::Page;
use super::selection::{self, SELECTED};
use super::{BrowserManager, PageId, cdp, dispatch_mouse_click};

/// How long a page that isn't streaming gets to react before its picture is taken.
const SETTLE: Duration = Duration::from_millis(80);

#[derive(Debug, Clone, PartialEq)]
pub enum UserInput {
    Click {
        at: (f64, f64),
        button: &'static str,
        /// Which click of a quick series it is: 2 for the second of a double click.
        count: u32,
    },
    Wheel {
        at: (f64, f64),
        delta: (f64, f64),
    },
    Key(KeyStroke),
    /// Text no key stands for: from an input method, or a dead key.
    Text(String),
    /// Copy or cut, by its keys. What the page copies goes to the system clipboard.
    Copy(KeyStroke),
    /// Paste, by its keys, and the text to paste.
    Paste(KeyStroke, String),
}

/// A key going down or up.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyStroke {
    pub key: Key,
    /// Where the key is, when the keyboard layout puts something else there.
    pub physical_key: Option<Key>,
    pub modifiers: Modifiers,
    pub pressed: bool,
    pub repeat: bool,
    /// What it types.
    pub text: Option<String>,
}

impl KeyStroke {
    fn event(&self) -> Value {
        let (named, code, vk) = dom_key(self.key);
        let code = self.physical_key.map_or(code, |key| dom_key(key).1);
        let key = match &self.text {
            Some(text) => text.clone(),
            // `Z` with Shift, `z` without, as a page sees it.
            None if named.len() == 1 && !self.modifiers.shift => named.to_lowercase(),
            None => named.to_owned(),
        };
        // Enter types a line break, but not as part of a shortcut.
        let shortcut = self.modifiers.ctrl || self.modifiers.command;
        let text = match self.key {
            Key::Enter if !shortcut => Some("\r"),
            _ => self.text.as_deref(),
        };
        let mut event = json!({
            "type": match (self.pressed, text) {
                (false, _) => "keyUp",
                (true, Some(_)) => "keyDown",
                (true, None) => "rawKeyDown",
            },
            "key": key,
            "code": code,
            "windowsVirtualKeyCode": vk,
            "modifiers": modifier_bits(self.modifiers),
            "autoRepeat": self.repeat,
        });
        if self.pressed {
            if let Some(text) = text {
                event["text"] = json!(text);
            }
            if cfg!(target_os = "macos") {
                event["commands"] = json!(mac_commands(self.key, self.modifiers));
            }
        }
        event
    }
}

fn modifier_bits(modifiers: Modifiers) -> u8 {
    u8::from(modifiers.alt)
        | u8::from(modifiers.ctrl) << 1
        | u8::from(modifiers.mac_cmd) << 2
        | u8::from(modifiers.shift) << 3
}

/// A key's DOM `key` without text, its `code` on a US keyboard, and its Windows key code.
fn dom_key(key: Key) -> (&'static str, &'static str, u32) {
    match key {
        Key::ArrowDown => ("ArrowDown", "ArrowDown", 40),
        Key::ArrowLeft => ("ArrowLeft", "ArrowLeft", 37),
        Key::ArrowRight => ("ArrowRight", "ArrowRight", 39),
        Key::ArrowUp => ("ArrowUp", "ArrowUp", 38),
        Key::Escape => ("Escape", "Escape", 27),
        Key::Tab => ("Tab", "Tab", 9),
        Key::Backspace => ("Backspace", "Backspace", 8),
        Key::Enter => ("Enter", "Enter", 13),
        Key::Space => (" ", "Space", 32),
        Key::Insert => ("Insert", "Insert", 45),
        Key::Delete => ("Delete", "Delete", 46),
        Key::Home => ("Home", "Home", 36),
        Key::End => ("End", "End", 35),
        Key::PageUp => ("PageUp", "PageUp", 33),
        Key::PageDown => ("PageDown", "PageDown", 34),
        Key::Semicolon => (";", "Semicolon", 186),
        Key::Colon => (":", "Semicolon", 186),
        Key::Equals => ("=", "Equal", 187),
        Key::Plus => ("+", "Equal", 187),
        Key::Comma => (",", "Comma", 188),
        Key::Minus => ("-", "Minus", 189),
        Key::Period => (".", "Period", 190),
        Key::Slash => ("/", "Slash", 191),
        Key::Questionmark => ("?", "Slash", 191),
        Key::Backtick => ("`", "Backquote", 192),
        Key::OpenBracket => ("[", "BracketLeft", 219),
        Key::OpenCurlyBracket => ("{", "BracketLeft", 219),
        Key::Backslash => ("\\", "Backslash", 220),
        Key::Pipe => ("|", "Backslash", 220),
        Key::CloseBracket => ("]", "BracketRight", 221),
        Key::CloseCurlyBracket => ("}", "BracketRight", 221),
        Key::Quote => ("'", "Quote", 222),
        Key::Exclamationmark => ("!", "Digit1", 49),
        Key::IntlBackslash => ("\\", "IntlBackslash", 226),
        Key::ShiftLeft => ("Shift", "ShiftLeft", 16),
        Key::ShiftRight => ("Shift", "ShiftRight", 16),
        Key::ControlLeft => ("Control", "ControlLeft", 17),
        Key::ControlRight => ("Control", "ControlRight", 17),
        Key::AltLeft => ("Alt", "AltLeft", 18),
        Key::AltRight => ("Alt", "AltRight", 18),
        Key::SuperLeft => ("Meta", "MetaLeft", 91),
        Key::SuperRight => ("Meta", "MetaRight", 92),
        Key::Copy => ("Copy", "Copy", 0),
        Key::Cut => ("Cut", "Cut", 0),
        Key::Paste => ("Paste", "Paste", 0),
        Key::BrowserBack => ("BrowserBack", "BrowserBack", 166),
        _ => letter_digit_or_function_key(key),
    }
}

fn letter_digit_or_function_key(key: Key) -> (&'static str, &'static str, u32) {
    const LETTERS: [&str; 26] = [
        "KeyA", "KeyB", "KeyC", "KeyD", "KeyE", "KeyF", "KeyG", "KeyH", "KeyI", "KeyJ", "KeyK",
        "KeyL", "KeyM", "KeyN", "KeyO", "KeyP", "KeyQ", "KeyR", "KeyS", "KeyT", "KeyU", "KeyV",
        "KeyW", "KeyX", "KeyY", "KeyZ",
    ];
    const DIGITS: [&str; 10] = [
        "Digit0", "Digit1", "Digit2", "Digit3", "Digit4", "Digit5", "Digit6", "Digit7", "Digit8",
        "Digit9",
    ];
    let name = key.name();
    match name.as_bytes() {
        [letter @ b'A'..=b'Z'] => (
            name,
            LETTERS[usize::from(letter - b'A')],
            u32::from(*letter),
        ),
        [digit @ b'0'..=b'9'] => (name, DIGITS[usize::from(digit - b'0')], u32::from(*digit)),
        [b'F', number @ ..] => {
            let number = std::str::from_utf8(number)
                .ok()
                .and_then(|n| n.parse().ok());
            (name, name, number.map_or(0, |n: u32| 111 + n))
        }
        _ => (name, "", 0),
    }
}

/// The editing commands macOS binds to a key. Headless Chromium has no AppKit to ask.
fn mac_commands(key: Key, modifiers: Modifiers) -> Vec<String> {
    let Modifiers {
        alt, ctrl, shift, ..
    } = modifiers;
    let cmd = modifiers.mac_cmd;
    let one = |command: &str| vec![command.to_owned()];
    let moving = |command: &str| {
        let select = if shift { "AndModifySelection" } else { "" };
        vec![format!("{command}{select}")]
    };
    match (key, cmd, alt, ctrl) {
        (Key::A, true, false, false) => one("selectAll"),
        (Key::C, true, false, false) => one("copy"),
        (Key::X, true, false, false) => one("cut"),
        (Key::V, true, false, false) => one("paste"),
        (Key::Z, true, false, false) => one(if shift { "redo" } else { "undo" }),

        (Key::ArrowLeft, false, false, false) => moving("moveLeft"),
        (Key::ArrowRight, false, false, false) => moving("moveRight"),
        (Key::ArrowUp, false, false, false) => moving("moveUp"),
        (Key::ArrowDown, false, false, false) => moving("moveDown"),
        (Key::ArrowLeft, false, true, false) => moving("moveWordLeft"),
        (Key::ArrowRight, false, true, false) => moving("moveWordRight"),
        (Key::ArrowUp, false, true, false) if shift => {
            one("moveParagraphBackwardAndModifySelection")
        }
        (Key::ArrowDown, false, true, false) if shift => {
            one("moveParagraphForwardAndModifySelection")
        }
        (Key::ArrowUp, false, true, false) => {
            vec!["moveBackward".into(), "moveToBeginningOfParagraph".into()]
        }
        (Key::ArrowDown, false, true, false) => {
            vec!["moveForward".into(), "moveToEndOfParagraph".into()]
        }
        (Key::ArrowLeft, true, false, false) => moving("moveToLeftEndOfLine"),
        (Key::ArrowRight, true, false, false) => moving("moveToRightEndOfLine"),
        (Key::ArrowUp, true, false, false) => moving("moveToBeginningOfDocument"),
        (Key::ArrowDown, true, false, false) => moving("moveToEndOfDocument"),
        (Key::Home, false, false, false) if shift => moving("moveToBeginningOfDocument"),
        (Key::End, false, false, false) if shift => moving("moveToEndOfDocument"),
        (Key::Home, false, false, false) => one("scrollToBeginningOfDocument"),
        (Key::End, false, false, false) => one("scrollToEndOfDocument"),
        (Key::PageUp, false, false, false) if shift => one("pageUpAndModifySelection"),
        (Key::PageDown, false, false, false) if shift => one("pageDownAndModifySelection"),
        (Key::PageUp, false, false, false) => one("scrollPageUp"),
        (Key::PageDown, false, false, false) => one("scrollPageDown"),

        (Key::Backspace, false, false, false) => one("deleteBackward"),
        (Key::Backspace, false, true, false) => one("deleteWordBackward"),
        (Key::Backspace, true, false, false) => one("deleteToBeginningOfLine"),
        (Key::Delete, false, false, false) => one("deleteForward"),
        (Key::Delete, false, true, false) => one("deleteWordForward"),
        (Key::Delete, true, false, false) => one("deleteToEndOfLine"),

        (Key::A, false, false, true) => moving("moveToBeginningOfParagraph"),
        (Key::E, false, false, true) => moving("moveToEndOfParagraph"),
        (Key::B, false, false, true) => moving("moveBackward"),
        (Key::F, false, false, true) => moving("moveForward"),
        (Key::P, false, false, true) => moving("moveUp"),
        (Key::N, false, false, true) => moving("moveDown"),
        (Key::D, false, false, true) => one("deleteForward"),
        (Key::H, false, false, true) => one("deleteBackward"),
        (Key::K, false, false, true) => one("deleteToEndOfParagraph"),
        _ => Vec::new(),
    }
}

/// Something waiting for its turn with a page.
#[derive(Debug)]
enum Turn {
    Input(UserInput),
    /// Tells what is selected after the input before it.
    AskSelection(oneshot::Sender<Result<Value, String>>),
}

/// Input still to be given to a page.
#[derive(Default)]
pub(super) struct InputQueue {
    waiting: VecDeque<Turn>,
    /// Something is working through it.
    running: bool,
}

impl InputQueue {
    /// Adds `turn`. True when nothing is working through the queue yet.
    fn push(&mut self, turn: Turn) -> bool {
        // A page that can't keep up gets one long scroll, not a backlog of short ones.
        if let (
            Turn::Input(UserInput::Wheel { at, delta }),
            Some(Turn::Input(UserInput::Wheel {
                at: last_at,
                delta: last,
            })),
        ) = (&turn, self.waiting.back_mut())
        {
            *last_at = *at;
            *last = (last.0 + delta.0, last.1 + delta.1);
        } else {
            self.waiting.push_back(turn);
        }
        !std::mem::replace(&mut self.running, true)
    }

    fn next(&mut self) -> Option<Turn> {
        let next = self.waiting.pop_front();
        self.running = next.is_some();
        next
    }
}

impl BrowserManager {
    /// Gives a Chromium page what the user did in it. Returns at once: a page gets its input in
    /// order, in the background. A failure shows on the page.
    pub fn user_input(self: &Arc<Self>, id: &PageId, input: UserInput) -> Result<(), String> {
        self.take_turn(self.page(id)?, Turn::Input(input))
    }

    /// Asks a Chromium page what is selected, after the input it still has to get.
    pub(super) fn ask_selection(
        self: &Arc<Self>,
        page: Arc<Page>,
        answer: oneshot::Sender<Result<Value, String>>,
    ) -> Result<(), String> {
        self.take_turn(page, Turn::AskSelection(answer))
    }

    fn take_turn(self: &Arc<Self>, page: Arc<Page>, turn: Turn) -> Result<(), String> {
        let Some(cdp) = page.chromium() else {
            return Ok(());
        };
        if !cdp.queued_input().push(turn) {
            return Ok(());
        }
        let rt = crate::runtime::runtime()?;
        let mgr = Arc::clone(self);
        rt.spawn(async move {
            let Some(cdp) = page.chromium() else { return };
            loop {
                let Some(turn) = cdp.queued_input().next() else {
                    break;
                };
                let input = match turn {
                    Turn::Input(input) => input,
                    Turn::AskSelection(answer) => {
                        // Nobody waits for a page that took too long to get here.
                        if !answer.is_closed() {
                            let _ = answer.send(selection::ask(&cdp.session).await);
                        }
                        continue;
                    }
                };
                let given = {
                    let _input = cdp.input.lock().await;
                    mgr.give_input(cdp, input).await
                };
                if let Err(e) = page.outcome(given) {
                    page.state().last_error = Some(e);
                }
            }
            mgr.after_user_input(&page).await;
        });
        Ok(())
    }

    async fn give_input(&self, cdp: &CdpPage, input: UserInput) -> Result<(), String> {
        let session = &cdp.session;
        match input {
            UserInput::Click {
                at: (x, y),
                button,
                count,
            } => dispatch_mouse_click(session, x, y, button, count).await,
            UserInput::Wheel {
                at: (x, y),
                delta: (dx, dy),
            } => {
                let wheel =
                    json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": dx, "deltaY": dy});
                session.send("Input.dispatchMouseEvent", wheel).await?;
                Ok(())
            }
            UserInput::Key(stroke) => press(session, &stroke).await,
            UserInput::Text(text) => {
                session
                    .send("Input.insertText", json!({"text": text}))
                    .await?;
                Ok(())
            }
            UserInput::Copy(stroke) => {
                run(session, &format!("({WATCH_COPY})({SELECTED})")).await?;
                press(session, &stroke).await?;
                if let Some(text) = run(session, TAKE_COPIED).await?.as_str()
                    && !text.is_empty()
                {
                    self.copy_text(text);
                }
                Ok(())
            }
            UserInput::Paste(stroke, text) => {
                let text = serde_json::to_string(&text).map_err(|e| e.to_string())?;
                run(session, &format!("({FILL_CLIPBOARD})({text})")).await?;
                press(session, &stroke).await
            }
        }
    }

    /// With a live stream the picture updates by itself, so only the address and title are looked
    /// at. Without one, a picture is taken once the page had a moment.
    async fn after_user_input(self: &Arc<Self>, page: &Arc<Page>) {
        if page.chromium().is_some_and(|c| !c.session.streaming()) {
            tokio::time::sleep(SETTLE).await;
        }
        self.spawn_refresh(Arc::clone(page));
    }
}

async fn press(session: &cdp::CdpSession, stroke: &KeyStroke) -> Result<(), String> {
    session
        .send("Input.dispatchKeyEvent", stroke.event())
        .await?;
    Ok(())
}

/// Runs a script as something the user did, which the clipboard asks for.
async fn run(session: &cdp::CdpSession, script: &str) -> Result<Value, String> {
    let result = session
        .send(
            "Runtime.evaluate",
            json!({"expression": script, "returnByValue": true, "userGesture": true}),
        )
        .await?;
    Ok(result["result"]["value"].clone())
}

/// Notes what the next copy or cut puts on the browser's clipboard: what the page's own handler
/// put there, else the selection.
const WATCH_COPY: &str = r#"(selected) => {
  const note = (event) => {
    window.__oxiCopied = event.defaultPrevented
      ? event.clipboardData.getData('text/plain')
      : selected();
  };
  delete window.__oxiCopied;
  window.__oxiStopCopy = () => {
    removeEventListener('copy', note);
    removeEventListener('cut', note);
  };
  addEventListener('copy', note);
  addEventListener('cut', note);
}"#;

const TAKE_COPIED: &str = r#"(() => {
  const text = window.__oxiCopied;
  if (window.__oxiStopCopy) window.__oxiStopCopy();
  delete window.__oxiCopied;
  delete window.__oxiStopCopy;
  return text === undefined ? null : text;
})()"#;

/// Puts text on the browser's own clipboard, so the paste that follows is a real one to the page.
const FILL_CLIPBOARD: &str = r#"(text) => {
  const fill = (event) => {
    event.stopImmediatePropagation();
    event.preventDefault();
    event.clipboardData.setData('text/plain', text);
  };
  addEventListener('copy', fill, true);
  try { document.execCommand('copy'); } finally { removeEventListener('copy', fill, true); }
}"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke(key: Key, modifiers: Modifiers, text: Option<&str>) -> Value {
        KeyStroke {
            key,
            physical_key: Some(key),
            modifiers,
            pressed: true,
            repeat: false,
            text: text.map(str::to_owned),
        }
        .event()
    }

    #[test]
    fn a_key_reaches_the_page_as_it_would_from_a_keyboard() {
        let typed = stroke(Key::A, Modifiers::SHIFT, Some("A"));
        assert_eq!(typed["type"], "keyDown");
        assert_eq!((&typed["key"], &typed["text"]), (&json!("A"), &json!("A")));
        assert_eq!(typed["code"], "KeyA");
        assert_eq!(typed["windowsVirtualKeyCode"], 65);
        assert_eq!(typed["modifiers"], 8);

        let find = stroke(Key::F, Modifiers::CTRL | Modifiers::COMMAND, None);
        assert_eq!(find["type"], "rawKeyDown");
        assert_eq!((&find["key"], &find["modifiers"]), (&json!("f"), &json!(2)));
        assert_eq!(find["text"], Value::Null);
        let cmd = stroke(Key::F, Modifiers::MAC_CMD | Modifiers::COMMAND, None);
        assert_eq!(cmd["modifiers"], 4);

        assert_eq!(stroke(Key::Enter, Modifiers::NONE, None)["text"], "\r");
        let f5 = stroke(Key::F5, Modifiers::NONE, None);
        assert_eq!(
            (&f5["code"], &f5["windowsVirtualKeyCode"]),
            (&json!("F5"), &json!(116))
        );
    }

    #[test]
    fn scrolls_a_page_has_not_got_to_become_one() {
        let wheel = |y| UserInput::Wheel {
            at: (1.0, 1.0),
            delta: (0.0, y),
        };
        let next = |queue: &mut InputQueue| {
            queue.next().map(|turn| match turn {
                Turn::Input(input) => input,
                Turn::AskSelection(_) => panic!("nobody asked"),
            })
        };
        let mut queue = InputQueue::default();
        assert!(queue.push(Turn::Input(wheel(1.0))));
        assert!(!queue.push(Turn::Input(wheel(2.0))));
        queue.push(Turn::Input(UserInput::Text("x".into())));
        queue.push(Turn::Input(wheel(4.0)));
        assert_eq!(next(&mut queue), Some(wheel(3.0)));
        assert_eq!(next(&mut queue), Some(UserInput::Text("x".into())));
        assert_eq!(next(&mut queue), Some(wheel(4.0)));
        assert_eq!(next(&mut queue), None);
        assert!(queue.push(Turn::Input(wheel(1.0))), "it starts again");
    }
}
