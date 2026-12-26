//! A stand-in for Chromium that speaks just enough of the DevTools protocol for the engine's
//! tests: a browser connection, any number of pages, and a record of what each was told.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use base64::Engine as _;
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

use super::{BrowserManager, selection};

type Events = mpsc::UnboundedSender<Value>;

#[derive(Default)]
struct Target {
    history: Vec<String>,
    typed: String,
    /// Shows the browser's own error page in place of its address.
    failed: bool,
    navigations: usize,
    /// Every `Input.` command's parameters.
    input: Vec<Value>,
    kept_visible: bool,
    streaming: bool,
    events: Option<Events>,
}

#[derive(Default)]
struct State {
    targets: BTreeMap<String, Target>,
    next: usize,
    browser: Option<Events>,
    closed: bool,
    /// Has crashed: nothing answers any more.
    dead: bool,
    launches: usize,
    /// Addresses with `refused` in them load after all.
    accepting: bool,
    screenshots: Screenshots,
    screenshots_asked: usize,
    /// What a page answers when it is asked what is selected in it.
    selection: Value,
}

/// What comes of asking a page for a screenshot.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) enum Screenshots {
    #[default]
    Taken,
    /// The answer waits until this changes.
    Pending,
    /// The answer has no picture in it.
    Empty,
}

#[derive(Clone)]
pub(crate) struct FakeChromium {
    state: Arc<Mutex<State>>,
    /// Every page's screenshot, a PNG of 3 × 2 pixels unlike any other fake's.
    pub(crate) screenshot: Arc<Vec<u8>>,
}

impl FakeChromium {
    /// Start the fake and a manager that launches it instead of a real browser.
    pub(crate) async fn start() -> (Self, Arc<BrowserManager>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let fake = Self {
            state: Arc::default(),
            screenshot: Arc::new(png(image::RgbaImage::from_fn(3, 2, |_, _| {
                image::Rgba(rand::random())
            }))),
        };
        // Chromium always starts with a blank page of its own.
        fake.add_target("startup");
        let served = fake.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(served.clone().serve(stream));
            }
        });
        let mut mgr = BrowserManager::new();
        mgr.fake_chromium = Some((port, "/devtools/browser/fake".to_string()));
        mgr.status().detected_binary = Some("Fake Chromium".to_string());
        (fake, Arc::new(mgr))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    fn add_target(&self, id: &str) {
        let target = Target {
            history: vec!["about:blank".to_string()],
            ..Default::default()
        };
        self.state().targets.insert(id.to_string(), target);
    }

    fn tell_browser(&self, method: &str, params: Value) {
        if let Some(browser) = &self.state().browser {
            let _ = browser.send(json!({"method": method, "params": params}));
        }
    }

    pub(crate) fn target_ids(&self) -> Vec<String> {
        self.state().targets.keys().cloned().collect()
    }

    /// The target currently showing `url`.
    pub(crate) fn showing(&self, url: &str) -> String {
        self.state()
            .targets
            .iter()
            .find(|(_, t)| t.history.last().is_some_and(|u| u == url))
            .map(|(id, _)| id.clone())
            .unwrap_or_else(|| panic!("no page shows {url}"))
    }

    pub(crate) fn typed(&self, target: &str) -> String {
        self.state().targets[target].typed.clone()
    }

    pub(crate) fn streaming(&self, target: &str) -> bool {
        self.state().targets[target].streaming
    }

    /// It renders even when another page covers it in its window.
    pub(crate) fn kept_visible(&self, target: &str) -> bool {
        self.state().targets[target].kept_visible
    }

    /// The clicks, scrolls and keys a page was given.
    pub(crate) fn input(&self, target: &str) -> Vec<Value> {
        self.state().targets[target].input.clone()
    }

    /// How often a page was told to load an address.
    pub(crate) fn navigations(&self, target: &str) -> usize {
        self.state().targets[target].navigations
    }

    pub(crate) fn has_quit(&self) -> bool {
        self.state().closed
    }

    /// Send an event from one page.
    pub(crate) fn emit(&self, target: &str, method: &str, params: Value) {
        let state = self.state();
        let events = state.targets[target].events.as_ref().unwrap();
        events
            .send(json!({"method": method, "params": params}))
            .unwrap();
    }

    pub(crate) fn log_error(&self, target: &str, text: &str) {
        self.emit(
            target,
            "Runtime.consoleAPICalled",
            json!({"type": "error", "args": [{"value": text}]}),
        );
    }

    /// Send one 1x1 frame, as a page does when it repaints while streaming.
    pub(crate) fn paint(&self, target: &str) {
        let data =
            base64::engine::general_purpose::STANDARD.encode(png(image::RgbaImage::new(1, 1)));
        self.emit(
            target,
            "Page.screencastFrame",
            json!({"sessionId": 1, "data": data}),
        );
    }

    /// `opener` opens a page by itself, as `window.open` does.
    /// Returns its target, which is a new one each time: a late request to close the last popup
    /// must not close this one.
    pub(crate) fn open_popup(&self, opener: &str) -> String {
        let popup = {
            let mut state = self.state();
            state.next += 1;
            format!("popup-{}", state.next)
        };
        self.add_target(&popup);
        self.tell_browser(
            "Target.targetCreated",
            json!({"targetInfo": {"targetId": popup, "type": "page", "url": "", "openerId": opener}}),
        );
        popup
    }

    /// A page goes to `url` by itself, as a click on a link does.
    pub(crate) fn follow_link(&self, target: &str, url: &str) {
        let mut state = self.state();
        state
            .targets
            .get_mut(target)
            .unwrap()
            .history
            .push(url.to_string());
        drop(state);
        self.tell_browser(
            "Target.targetInfoChanged",
            json!({"targetInfo": {"targetId": target, "type": "page", "url": url}}),
        );
    }

    /// A page closes without being asked to, as `window.close` does.
    pub(crate) fn destroy(&self, target: &str) {
        self.state().targets.remove(target);
        self.tell_browser("Target.targetDestroyed", json!({"targetId": target}));
    }

    /// The whole browser disappears. As with a real one, its pages' connections end first.
    pub(crate) fn crash(&self) {
        {
            let mut state = self.state();
            state.dead = true;
            state.targets.clear();
        }
        std::thread::sleep(Duration::from_millis(50));
        self.state().browser = None;
    }

    /// How many times the browser was started.
    pub(crate) fn launches(&self) -> usize {
        self.state().launches
    }

    /// The server behind `refused` addresses starts.
    pub(crate) fn accept_refused(&self) {
        self.state().accepting = true;
    }

    pub(crate) fn set_screenshots(&self, screenshots: Screenshots) {
        self.state().screenshots = screenshots;
    }

    /// What is selected in every page, as the page tells it.
    pub(crate) fn set_selection(&self, selection: Value) {
        self.state().selection = selection;
    }

    /// How many screenshots were asked for.
    pub(crate) fn screenshots_asked(&self) -> usize {
        self.state().screenshots_asked
    }

    async fn serve(self, stream: TcpStream) {
        let mut path = String::new();
        #[allow(clippy::result_large_err)] // The signature tungstenite asks for.
        let on_request = |request: &Request, response: Response| {
            path = request.uri().path().to_string();
            Ok(response)
        };
        let Ok(socket) = tokio_tungstenite::accept_hdr_async(stream, on_request).await else {
            return;
        };
        let target = path.strip_prefix("/devtools/page/").map(str::to_string);
        let (mut sink, mut source) = socket.split();
        let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
        // Held weakly here, so a page or browser that goes away drops its connection.
        let replies = tx.downgrade();
        match &target {
            Some(id) => self.state().targets.get_mut(id).unwrap().events = Some(tx),
            None => {
                let mut state = self.state();
                state.browser = Some(tx);
                state.launches += 1;
                (state.dead, state.closed) = (false, false);
            }
        }
        let writer = async {
            while let Some(message) = rx.recv().await {
                if sink.send(Message::text(message.to_string())).await.is_err() {
                    break;
                }
            }
        };
        let reader = async {
            while let Some(Ok(message)) = source.next().await {
                let Ok(command) = serde_json::from_str::<Value>(message.to_text().unwrap()) else {
                    continue;
                };
                let (fake, target, replies) = (self.clone(), target.clone(), replies.clone());
                tokio::spawn(async move {
                    let method = command["method"].as_str().unwrap();
                    let result = match &target {
                        Some(id) => fake.on_page(id, method, &command["params"]).await,
                        None => fake.on_browser(method, &command["params"]),
                    };
                    if let Some(replies) = replies.upgrade()
                        && !fake.state().dead
                    {
                        let _ = replies.send(json!({"id": command["id"], "result": result}));
                    }
                });
            }
        };
        tokio::select! { () = writer => {}, () = reader => {} }
    }

    fn on_browser(&self, method: &str, params: &Value) -> Value {
        match method {
            "Target.getTargets" => {
                let infos: Vec<Value> = self
                    .target_ids()
                    .iter()
                    .map(|id| json!({"targetId": id, "type": "page"}))
                    .collect();
                json!({"targetInfos": infos})
            }
            "Target.createTarget" => {
                let id = {
                    let mut state = self.state();
                    state.next += 1;
                    format!("target-{}", state.next)
                };
                self.add_target(&id);
                self.tell_browser(
                    "Target.targetCreated",
                    json!({"targetInfo": {"targetId": id, "type": "page", "url": "about:blank"}}),
                );
                json!({"targetId": id})
            }
            "Target.closeTarget" => {
                self.destroy(params["targetId"].as_str().unwrap());
                json!({"success": true})
            }
            "Browser.close" => {
                self.state().closed = true;
                json!({})
            }
            _ => json!({}),
        }
    }

    async fn on_page(&self, id: &str, method: &str, params: &Value) -> Value {
        if method == "Runtime.evaluate" {
            return self
                .evaluate(id, params["expression"].as_str().unwrap())
                .await;
        }
        if method == "Page.captureScreenshot" && params["format"] == "png" {
            return self.capture().await;
        }
        let mut state = self.state();
        let accepting = state.accepting;
        let Some(target) = state.targets.get_mut(id) else {
            return json!({});
        };
        if method.starts_with("Input.") {
            target.input.push(params.clone());
        }
        match method {
            "Page.navigate" => {
                target.navigations += 1;
                let url = params["url"].as_str().unwrap();
                // Loading the same address again replaces its entry.
                if target.history.last().is_none_or(|last| last != url) {
                    target.history.push(url.to_string());
                }
                target.failed = url.contains("refused") && !accepting;
                if url.contains("refused") && !accepting {
                    return json!({"errorText": "net::ERR_CONNECTION_REFUSED"});
                }
            }
            "Page.resetNavigationHistory" => {
                target.history.drain(..target.history.len() - 1);
            }
            "Page.getNavigationHistory" => {
                let entries: Vec<Value> = target
                    .history
                    .iter()
                    .enumerate()
                    .map(|(id, url)| {
                        let title = if target.failed && id + 1 == target.history.len() {
                            "localhost".to_string()
                        } else {
                            format!("Title of {url}")
                        };
                        json!({"id": id, "url": url, "title": title})
                    })
                    .collect();
                return json!({"currentIndex": entries.len() - 1, "entries": entries});
            }
            "Page.startScreencast" => target.streaming = true,
            "Page.stopScreencast" => target.streaming = false,
            "Emulation.setFocusEmulationEnabled" => {
                target.kept_visible = params["enabled"].as_bool().unwrap();
            }
            "Input.dispatchKeyEvent" => target
                .typed
                .push_str(params["text"].as_str().unwrap_or_default()),
            "Input.insertText" => target.typed.push_str(params["text"].as_str().unwrap()),
            _ => {}
        }
        json!({})
    }

    async fn capture(&self) -> Value {
        self.state().screenshots_asked += 1;
        while self.state().screenshots == Screenshots::Pending {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        if self.state().screenshots == Screenshots::Empty {
            return json!({});
        }
        let data = base64::engine::general_purpose::STANDARD.encode(&*self.screenshot);
        json!({"data": data})
    }

    /// Scripts are not run: these are the answers the tests need. `slow` never finishes in time.
    async fn evaluate(&self, id: &str, script: &str) -> Value {
        if script == "slow" {
            tokio::time::sleep(Duration::from_secs(15)).await;
        }
        let url = self.state().targets.get(id).and_then(|t| {
            if t.failed {
                return Some("chrome-error://chromewebdata/".to_string());
            }
            t.history.last().cloned()
        });
        let value = match script {
            "document.readyState" => json!("complete"),
            "location.href" => json!(url),
            _ if script == selection::script() => self.state().selection.clone(),
            _ => json!({"url": url, "title": "", "elements": [], "text": ""}),
        };
        json!({"result": {"value": value}})
    }
}

fn png(picture: image::RgbaImage) -> Vec<u8> {
    let mut png = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut png, image::ImageFormat::Png).unwrap();
    png.into_inner()
}
