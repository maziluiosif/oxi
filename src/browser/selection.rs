//! What the user has selected in a page. The page itself is asked, so the answer can be anything:
//! only text of a limited size is taken from it. The clipboard has no part in it.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::{BrowserManager, PageId, cdp};

/// Text longer than this many bytes is too much to take from a page.
const MAX_BYTES: usize = 512 * 1024;
/// A page that is busy for longer has nothing selected.
const ANSWERS_WITHIN: Duration = Duration::from_secs(3);

/// What is selected in a page.
#[derive(Debug, PartialEq)]
pub(crate) enum Selection {
    /// Also when it can't be read: it is in a frame or a password field.
    None,
    Text(String),
    TooLong,
}

/// Returns the text selected in the field with the keyboard, else in the page.
pub(super) const SELECTED: &str = r#"() => {
  let el = document.activeElement;
  while (el && el.shadowRoot && el.shadowRoot.activeElement) el = el.shadowRoot.activeElement;
  // The page can still have a selection from before the user went into the frame.
  if (el && el.tagName === 'IFRAME') return null;
  const field = el && (el.tagName === 'TEXTAREA' || el.tagName === 'INPUT');
  if (field && el.type === 'password') return null;
  return field && el.selectionStart !== null
    ? el.value.slice(el.selectionStart, el.selectionEnd)
    : String(getSelection());
}"#;

/// A WKWebView forgets what is selected in it, other than in a field, as soon as something else
/// has the keyboard: the palette, or a button it opens from. So this runs before that, and
/// [`RESTORE`] when oxi gives the page the keyboard back. Other engines keep the selection.
#[cfg(target_os = "macos")]
pub(super) const REMEMBER: &str = r#"(() => {
  const selection = getSelection();
  window.__oxiSelected = selection.isCollapsed ? null : selection.getRangeAt(0).cloneRange();
})()"#;

#[cfg(target_os = "macos")]
pub(super) const RESTORE: &str = r#"(() => {
  const range = window.__oxiSelected;
  delete window.__oxiSelected;
  const selection = getSelection();
  if (range && !range.collapsed && selection.type === 'None') selection.addRange(range);
})()"#;

/// Asks for the selected text, or for its length when it is too long.
pub(super) fn script() -> String {
    format!("((text) => text && text.length > {MAX_BYTES} ? text.length : text)(({SELECTED})())")
}

pub(super) async fn ask(session: &cdp::CdpSession) -> Result<Value, String> {
    let question = json!({"expression": script(), "returnByValue": true});
    let answer = session
        .send_with_timeout("Runtime.evaluate", question, ANSWERS_WITHIN)
        .await?;
    Ok(answer["result"]["value"].clone())
}

impl Selection {
    fn from_answer(answer: Value) -> Self {
        // Engines put a bullet for each letter of a password.
        let blank = |c: char| c.is_whitespace() || c == '•';
        match answer {
            Value::String(text) if text.len() > MAX_BYTES => Self::TooLong,
            Value::String(text) if !text.chars().all(blank) => Self::Text(text),
            Value::Number(_) => Self::TooLong,
            _ => Self::None,
        }
    }
}

impl BrowserManager {
    /// What is selected in a page, once it has had all the input the user gave it before.
    pub(crate) async fn selection(self: &Arc<Self>, id: &PageId) -> Result<Selection, String> {
        let page = self.page(id)?;
        let answer = if page.chromium().is_some() {
            let (answer, answered) = oneshot::channel();
            self.ask_selection(page, answer)?;
            tokio::time::timeout(ANSWERS_WITHIN, answered)
                .await
                .map_err(|_| "the page is busy".to_owned())?
                .map_err(|e| e.to_string())??
        } else {
            self.webview
                .eval_raw(&page, &script(), ANSWERS_WITHIN)
                .await?
        };
        Ok(Selection::from_answer(answer))
    }
}
