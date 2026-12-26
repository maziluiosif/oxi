//! Send to all: which chats it is offered for, what it sends them, and what it is called. No
//! test reaches an agent: chats answer already, so a prompt waits in their queue, or run on an
//! API at an address where nothing listens.

use eframe::egui::{self, accesskit};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

use super::super::pane_tests::split;
use crate::agent::CompleteEvent;
use crate::app::OxiApp;
use crate::app::add_to_chat::tests::shortcut::whole_window;
use crate::app::add_to_chat::tests::{Folder, app, click_at, picker_rows, search_chats};
use crate::app::compaction::{ActiveCompaction, QueuedSend};
use crate::app::layout::{Place, Side, TabId};
use crate::app::state::SessionKey;
use crate::model::{ChatMessage, MsgRole, Session, SessionConfig, UserAttachment};
use crate::settings::LlmProviderKind;

type Window = Harness<'static, OxiApp>;

/// Chats "One" to "Four", each in a group of its own, side by side in that order. One is
/// current.
fn four_chats(folder: &Folder) -> (OxiApp, [SessionKey; 4]) {
    let mut app = app(folder);
    // Another test may have saved it on: the microphone takes room from the toggle.
    app.conv.settings.dictation.enabled = false;
    for title in ["Three", "Four"] {
        app.conv.workspaces[0].sessions.push(chat(folder, title));
    }
    app.layout_chats_changed(0);
    for si in 1..4 {
        let (left, tab) = (chat_tab(&app, si - 1), chat_tab(&app, si));
        split(&mut app, tab, left, Side::Right);
    }
    app.select_session_in_workspace(0, 0);
    let keys = [0, 1, 2, 3].map(|si| app.session_key(0, si));
    assert_eq!(app.shown_chats(), keys);
    (app, keys)
}

fn chat(folder: &Folder, title: &str) -> Session {
    let mut session = OxiApp::blank_session(title);
    let file = folder.0.join(format!("{title}.jsonl"));
    session.session_file = Some(file.to_string_lossy().into_owned());
    session
}

fn chat_tab(app: &OxiApp, si: usize) -> TabId {
    app.chat_tab_of(0, si).expect("a tab for the chat")
}

/// Opens a file in front of each of the chats `covered`, in its group, then shows One.
fn cover(app: &mut OxiApp, folder: &Folder, covered: &[usize]) {
    for si in covered {
        app.show_tab(chat_tab(app, *si));
        let file = folder.0.join(format!("{si}.rs"));
        std::fs::write(&file, "fn covering() {}\n").unwrap();
        app.open_editor_file(file);
    }
    app.show_tab(chat_tab(app, 0));
}

#[test]
fn it_is_offered_for_every_chat_on_screen_whatever_the_other_groups_show() {
    let folder = Folder::new();
    let (mut app, _) = four_chats(&folder);
    assert_eq!(app.send_to_all_offered(), Some(4));

    cover(&mut app, &folder, &[3]);
    assert_eq!(app.shown_groups().len(), 4);
    assert_eq!(app.send_to_all_offered(), Some(3));
}

#[test]
fn it_is_not_offered_while_the_current_chat_is_behind_another_tab() {
    let folder = Folder::new();
    let (mut app, chats) = four_chats(&folder);
    app.open_editor_file(folder.0.join("a.rs"));
    assert_eq!(
        app.current_chat_key(),
        Some(chats[0]),
        "no longer on screen"
    );
    assert_eq!(app.shown_chats(), chats[1..]);

    assert_eq!(app.send_to_all_offered(), None);
}

#[test]
fn a_view_only_chat_is_left_out() {
    let folder = Folder::new();
    let (mut app, chats) = four_chats(&folder);
    let mut worker = chat(&folder, "Worker");
    worker.config = Some(SessionConfig {
        lead: app.session_by_key(chats[0]).session_file.clone(),
        ..SessionConfig::from_provider(app.conv.settings.active_config())
    });
    app.conv.workspaces[0].sessions.push(worker);
    app.open_chat_tab(0, 4, Place::Active);
    let (one, worker) = (chat_tab(&app, 0), chat_tab(&app, 4));
    split(&mut app, worker, one, Side::Right);
    app.show_tab(one);
    assert_eq!(app.shown_chats().len(), 5);

    assert_eq!(app.send_to_all_offered(), Some(4));

    // Nor is it offered from the view-only chat.
    app.show_tab(worker);
    assert_eq!(app.send_to_all_offered(), None);
}

/// Puts a prompt with an image and a text attachment in the composer.
fn write_prompt(app: &mut OxiApp) {
    let composer = app.current_composer_mut();
    composer.input = "compare the parsers".to_owned();
    composer.pending_images = vec![("image/png".to_owned(), vec![1, 2, 3])];
    composer.pending_texts = vec![UserAttachment::Text {
        name: "a.rs:1-2".to_owned(),
        text: "fn a() {}".to_owned(),
    }];
}

fn nothing_in_the_composer(app: &OxiApp) -> bool {
    let composer = app.current_composer();
    composer.input.is_empty() && !composer.has_attachments()
}

/// Whether `text` with `attachments` is what [`write_prompt`] wrote.
fn is_the_prompt(text: &str, attachments: &[UserAttachment]) -> bool {
    let [
        UserAttachment::Image { mime, data },
        UserAttachment::Text { name, text: added },
    ] = attachments
    else {
        return false;
    };
    text == "compare the parsers"
        && (mime.as_str(), data.as_slice()) == ("image/png", &[1, 2, 3])
        && (name.as_str(), added.as_str()) == ("a.rs:1-2", "fn a() {}")
}

/// The prompts sent in chat `key`.
fn sent(app: &OxiApp, key: SessionKey) -> Vec<&ChatMessage> {
    let messages = &app.session_by_key(key).messages;
    messages
        .iter()
        .filter(|message| message.role == MsgRole::User)
        .collect()
}

/// The prompts waiting for chat `key` to finish its response.
fn queued(app: &OxiApp, key: SessionKey) -> Vec<&QueuedSend> {
    app.run_state(key)
        .map_or_else(Vec::new, |run| run.queued.iter().collect())
}

#[test]
fn a_prompt_reaches_every_chat_once_each_with_its_own_agent_and_model() {
    use LlmProviderKind::{CustomAnthropic, OpenAi, OpenRouter};
    let folder = Folder::new();
    let (mut app, chats) = four_chats(&folder);
    // Three's group shows a file, so Three gets nothing.
    cover(&mut app, &folder, &[2]);
    let agents = [
        (chats[0], OpenAi, "gpt-one"),
        (chats[1], OpenRouter, "router-two"),
        (chats[3], CustomAnthropic, "claude-four"),
    ];
    for (key, provider, model) in agents {
        // Nothing listens there.
        app.conv.settings.provider_mut(provider).base_url = "http://127.0.0.1:9/v1".to_owned();
        let config = app.conv.settings.provider(provider);
        app.session_mut_by_key(key).config = Some(SessionConfig {
            model_id: model.to_owned(),
            ..SessionConfig::from_provider(config)
        });
    }
    app.toggle_send_to_all();
    write_prompt(&mut app);

    app.send_message();

    for (key, provider, model) in agents {
        let prompts = sent(&app, key);
        assert_eq!(prompts.len(), 1, "{model}");
        assert!(is_the_prompt(&prompts[0].text, &prompts[0].attachments));
        let reply = app.session_by_key(key).messages.last().unwrap();
        let route = reply.route.as_deref().expect("who answers");
        assert_eq!((route.provider, route.model.as_str()), (provider, model));
    }
    assert!(sent(&app, chats[2]).is_empty());
    assert_eq!(app.current_chat_key(), Some(chats[0]));
    assert!(
        nothing_in_the_composer(&app),
        "sent, so not left as a draft"
    );
}

#[test]
fn a_prompt_waits_in_the_queue_of_each_chat_that_is_answering() {
    let folder = Folder::new();
    let (mut app, chats) = four_chats(&folder);
    for key in chats {
        app.run_state_mut(key).begin_waiting_response();
    }
    app.toggle_send_to_all();
    write_prompt(&mut app);

    app.send_message();

    for key in chats {
        let [prompt] = queued(&app, key)[..] else {
            panic!("{} prompts for {key:?}", queued(&app, key).len());
        };
        let images = prompt.images.iter().cloned();
        let images = images.map(|(mime, data)| UserAttachment::Image { mime, data });
        let attachments: Vec<_> = images.chain(prompt.texts.iter().cloned()).collect();
        assert!(is_the_prompt(&prompt.text, &attachments));
    }
    assert!(nothing_in_the_composer(&app));

    // A slash command is for the current chat.
    app.current_composer_mut().input = "/plan the parsers".to_owned();
    app.send_message();
    assert_eq!(chats.map(|key| queued(&app, key).len()), [2, 1, 1, 1]);
}

/// Has chat `key` summarize its older messages, which it can't take a prompt during.
fn compact(app: &mut OxiApp, key: SessionKey) -> std::sync::mpsc::Sender<CompleteEvent> {
    let (summarizer, rx) = std::sync::mpsc::channel();
    app.conv.compaction = Some(ActiveCompaction {
        key,
        session_file: app.session_by_key(key).session_file.clone(),
        rx,
        split_len: 0,
        queued_send: None,
    });
    summarizer
}

#[test]
fn a_prompt_the_current_chat_cannot_take_stays_a_draft_and_reaches_no_other_chat() {
    let folder = Folder::new();
    let (mut app, chats) = four_chats(&folder);
    for key in &chats[1..] {
        app.run_state_mut(*key).begin_waiting_response();
    }
    let _summarizer = compact(&mut app, chats[0]);
    app.toggle_send_to_all();
    write_prompt(&mut app);

    app.send_message();

    assert_eq!(app.current_composer().input, "compare the parsers");
    assert_eq!(app.current_composer().pending_images.len(), 1);
    assert_eq!(app.current_composer().pending_texts.len(), 1);
    // They would get it twice when it is sent again.
    assert_eq!(chats.map(|key| queued(&app, key).len()), [0; 4]);

    app.conv.compaction = None;
    app.run_state_mut(chats[0]).begin_waiting_response();
    app.send_message();
    assert_eq!(chats.map(|key| queued(&app, key).len()), [1; 4]);
}

#[test]
fn a_prompt_another_chat_cannot_take_yet_waits_in_its_queue() {
    let folder = Folder::new();
    let (mut app, chats) = four_chats(&folder);
    for key in [chats[0], chats[1], chats[3]] {
        app.run_state_mut(key).begin_waiting_response();
    }
    let _summarizer = compact(&mut app, chats[2]);
    app.toggle_send_to_all();
    write_prompt(&mut app);

    app.send_message();

    assert_eq!(chats.map(|key| queued(&app, key).len()), [1; 4]);
    assert!(nothing_in_the_composer(&app));
    assert_eq!(
        app.composer_notice(app.active_session_key()).as_deref(),
        Some("Queued in \"Three\", which is compacting its context. Send it from the queue there.")
    );
}

/// The texts waiting for chat `key`, first the next one to go, now and after a restart.
fn waiting(app: &OxiApp, key: SessionKey) -> [Vec<String>; 2] {
    let now = queued(app, key).iter().map(|q| q.text.clone()).collect();
    let file = app.session_by_key(key).session_file.as_deref().unwrap();
    let saved = crate::session_store::run_journal::recover(file);
    [now, saved.map_or_else(Vec::new, |saved| saved.queued)]
}

#[test]
fn prompts_wait_for_a_compacting_chat_in_the_order_they_were_sent_and_survive_a_restart() {
    let folder = Folder::new();
    let (mut app, chats) = four_chats(&folder);
    for key in [chats[0], chats[1], chats[3]] {
        app.run_state_mut(key).begin_waiting_response();
    }
    let _summarizer = compact(&mut app, chats[2]);
    app.toggle_send_to_all();

    for prompt in ["first", "second"] {
        app.current_composer_mut().input = prompt.to_owned();
        app.send_message();
    }

    let in_order = ["first", "second"].map(str::to_owned).to_vec();
    assert_eq!(waiting(&app, chats[2]), [in_order.clone(), in_order]);
}

/// Gives chat `key` an agent whose context is nearly full, so that it compacts before it takes
/// a prompt.
fn fill_context(app: &mut OxiApp, key: SessionKey) {
    let provider = LlmProviderKind::OpenAi;
    let config = app.conv.settings.provider_mut(provider);
    // Nothing listens there.
    config.base_url = "http://127.0.0.1:9/v1".to_owned();
    let mut config = SessionConfig::from_provider(config);
    config.context_window = Some(1_000);
    let session = app.session_mut_by_key(key);
    session.config = Some(config);
    session.messages = (0..6)
        .map(|_| ChatMessage::user(&"earlier ".repeat(500), &[]))
        .collect();
    session.messages_loaded = true;
}

/// Ends the running compaction with an error.
fn fail_compaction(app: &mut OxiApp) {
    let (summarizer, rx) = std::sync::mpsc::channel();
    app.conv.compaction.as_mut().expect("compacting").rx = rx;
    let failed = CompleteEvent::Done(Err("no summary".to_owned()));
    summarizer.send(failed).unwrap();
    app.drain_compaction(&egui::Context::default());
    assert!(app.conv.compaction.is_none());
}

#[test]
fn a_prompt_waits_in_the_queue_of_another_chat_whose_compaction_failed_not_in_the_draft() {
    let folder = Folder::new();
    let (mut app, chats) = four_chats(&folder);
    for key in [chats[0], chats[1], chats[3]] {
        app.run_state_mut(key).begin_waiting_response();
    }
    fill_context(&mut app, chats[2]);
    app.toggle_send_to_all();
    app.current_composer_mut().input = "first".to_owned();
    app.send_message();
    assert!(app.compaction_active_for(chats[2]));
    app.current_composer_mut().input = "second".to_owned();
    app.send_message();
    // The user writes on while it compacts.
    app.current_composer_mut().input = "a new idea".to_owned();

    fail_compaction(&mut app);

    assert_eq!(app.current_composer().input, "a new idea");
    let in_order = ["first", "second"].map(str::to_owned).to_vec();
    assert_eq!(waiting(&app, chats[2]), [in_order.clone(), in_order]);
}

#[test]
fn the_others_do_not_get_a_prompt_again_when_the_current_chats_compaction_failed() {
    let folder = Folder::new();
    let (mut app, chats) = four_chats(&folder);
    for key in &chats[1..] {
        app.run_state_mut(*key).begin_waiting_response();
    }
    fill_context(&mut app, chats[0]);
    app.toggle_send_to_all();
    app.current_composer_mut().input = "first".to_owned();
    app.send_message();
    assert!(app.compaction_active_for(chats[0]));

    fail_compaction(&mut app);

    // Back in the composer, Enter would send it to all of them once more.
    assert!(nothing_in_the_composer(&app));
    assert_eq!(chats.map(|key| queued(&app, key).len()), [1; 4]);
}

/// `app` in a window with room for the toggle in each of four groups.
fn window(app: OxiApp) -> Window {
    let mut window = whole_window(app);
    window.set_size(egui::vec2(2400.0, 800.0));
    window.run_steps(6);
    window
}

/// The toggles of all composers: where each is, what it says, and whether it is on.
fn toggles(window: &Window) -> Vec<(egui::Rect, String, bool)> {
    let toggles = window.query_all_by_role(accesskit::Role::CheckBox);
    toggles
        .map(|toggle| {
            let node = toggle.accesskit_node();
            let on = node.toggled() == Some(accesskit::Toggled::True);
            (toggle.rect(), node.label().unwrap_or_default(), on)
        })
        .collect()
}

/// What the toggle says, and whether it is on: the same in every composer it reaches.
fn toggle(window: &Window) -> Option<(String, bool)> {
    let toggles = toggles(window);
    let reached = window.state().send_to_all_offered().unwrap_or(0);
    let groups = window.state().arrangement().groups;
    assert_eq!(toggles.len(), reached, "{toggles:?} in {groups:?}");
    let (_, label, on) = toggles.first()?;
    assert!(toggles.iter().all(|(_, l, o)| (l, o) == (label, on)));
    Some((label.clone(), *on))
}

/// What the palette, left open, calls it.
fn palette_title(window: &mut Window) -> String {
    window.state_mut().open_file_picker_with(">");
    window.run_steps(3);
    search_chats(window, "send to");
    picker_rows(window).swap_remove(0)
}

#[test]
fn the_toggle_and_the_palette_say_how_many_chats_it_reaches() {
    let folder = Folder::new();
    let (app, chats) = four_chats(&folder);
    let mut window = window(app);
    let says = |text: &str, on| Some((text.to_owned(), on));
    assert_eq!(toggle(&window), says("Send to all (4)", false));
    // In any of them, here the last.
    let last = toggles(&window)[3].0.center();
    click_at(&mut window, last, egui::PointerButton::Primary);
    assert_eq!(window.state().active_session_key(), chats[3]);
    window.state_mut().focus_chat(chats[0]);
    window.run_steps(3);
    assert_eq!(toggle(&window), says("Send to all (4)", true));

    cover(window.state_mut(), &folder, &[2, 3]);
    window.run_steps(4);
    assert_eq!(toggle(&window), says("Send to both", true));
    assert_eq!(palette_title(&mut window), "Chat: Send to Both");
    window.key_press(egui::Key::Escape);
    window.run_steps(3);

    // It isn't offered with no other chat on screen, and is still on when one is back.
    cover(window.state_mut(), &folder, &[1]);
    window.run_steps(4);
    assert_eq!(toggle(&window), None);
    for si in [1, 2, 0] {
        let tab = chat_tab(window.state(), si);
        window.state_mut().show_tab(tab);
    }
    window.run_steps(4);
    assert_eq!(toggle(&window), says("Send to all (3)", true));

    assert_eq!(palette_title(&mut window), "Chat: Send to All (3)");
    window.key_press(egui::Key::Enter);
    window.run_steps(6);
    assert_eq!(toggle(&window), says("Send to all (3)", false));
}

/// The toggle as painted, "✓ Send to both" or shorter, if all of it can be seen left of send.
fn painted_toggle(window: &Window) -> Option<String> {
    let app = window.state();
    let field = app.composer_input_id(app.active_session_key());
    let column = window.ctx.read_response(field)?.rect.x_range();
    let mut sends = window.query_all_by_label("Stop generation");
    let send = sends.find(|send| column.contains(send.rect().center().x))?;
    let send = send.rect();
    window.output().shapes.iter().find_map(|clipped| {
        let egui::Shape::Text(text) = &clipped.shape else {
            return None;
        };
        let rect = text.visual_bounding_rect();
        let label = text.galley.text();
        let seen = clipped.clip_rect.contains_rect(rect) && rect.right() <= send.left();
        (label.starts_with('✓') && seen).then(|| label.to_owned())
    })
}

#[test]
fn while_on_it_shows_at_any_width_or_a_prompt_goes_to_the_current_chat_only() {
    let folder = Folder::new();
    let (mut app, chats) = four_chats(&folder);
    for key in chats {
        app.run_state_mut(key).begin_waiting_response();
    }
    app.toggle_send_to_all();
    app.conv.settings.dictation.enabled = true;
    let mut window = window(app);
    let mut last = f32::INFINITY;
    let mut said = Vec::new();
    for width in (200..=2400).rev().step_by(50) {
        window.set_size(egui::vec2(width as f32, 800.0));
        window.run_steps(4);
        let room = window.state().arrangement().groups[0].1.width();
        assert!(room <= last);
        last = room;
        let shown = painted_toggle(&window);

        let app = window.state_mut();
        app.current_composer_mut().input = "compare".to_owned();
        app.send_message();
        let got = chats.map(|key| {
            let queue = &mut app.run_state_mut(key).queued;
            std::mem::take(queue).len()
        });

        let reached = if shown.is_some() {
            [1; 4]
        } else {
            [1, 0, 0, 0]
        };
        assert_eq!(got, reached, "{room} px wide");
        assert!(shown.is_some() || room < 145.0, "{room} px wide");
        if shown.is_some() && said.last() != shown.as_ref() {
            said.extend(shown);
        }
    }
    assert!(last < 60.0, "narrower than anything that fits");
    assert_eq!(said, ["✓ Send to all (4)", "✓ all (4)", "✓ 4"]);
}

#[test]
fn a_prompt_goes_to_all_from_whichever_composer_it_is_sent() {
    let folder = Folder::new();
    let (mut app, chats) = four_chats(&folder);
    for key in chats {
        app.run_state_mut(key).begin_waiting_response();
        app.composer_mut(key).input = format!("draft {}", key.session_idx);
    }
    app.toggle_send_to_all();
    let mut window = window(app);

    for (at, from) in chats.into_iter().enumerate().rev() {
        window.run_steps(3);
        let sends = window.query_all_by_label("Queue message");
        let mut sends: Vec<_> = sends.map(|send| send.rect().center()).collect();
        sends.sort_by(|a, b| a.x.total_cmp(&b.x));
        click_at(&mut window, sends[at], egui::PointerButton::Primary);

        let app = window.state_mut();
        assert_eq!(app.active_session_key(), from);
        for key in chats {
            let queued = std::mem::take(&mut app.run_state_mut(key).queued);
            let texts: Vec<_> = queued.into_iter().map(|send| send.text).collect();
            assert_eq!(texts, [format!("draft {at}")]);
            let kept = if key == from { "" } else { "draft" };
            assert!(app.composer(key).input.starts_with(kept));
            assert_eq!(app.composer(key).input.is_empty(), key == from);
        }
        // Something to send from there again.
        app.composer_mut(from).input = "draft again".to_owned();
    }
}

/// Each composer has its own room: one that can't show the toggle sends to its own chat only.
#[test]
fn a_composer_too_narrow_for_the_toggle_sends_to_its_own_chat_only() {
    let folder = Folder::new();
    let mut app = app(&folder);
    let three = chat(&folder, "Three");
    app.conv.workspaces[0].sessions.push(three);
    app.layout_chats_changed(0);
    // One above, as wide as Two and Three below it together.
    let [one, two, three] = [0, 1, 2].map(|si| chat_tab(&app, si));
    split(&mut app, two, one, Side::Bottom);
    split(&mut app, three, two, Side::Right);
    let chats = [0, 1, 2].map(|si| app.session_key(0, si));
    for key in chats {
        app.run_state_mut(key).begin_waiting_response();
    }
    app.toggle_send_to_all();
    let mut window = window(app);
    window.set_size(egui::vec2(270.0, 800.0));
    window.run_steps(6);

    for (from, reached) in [(chats[0], [1, 1, 1]), (chats[2], [0, 0, 1])] {
        let app = window.state_mut();
        app.focus_chat(from);
        app.current_composer_mut().input = "compare".to_owned();
        app.send_message();
        let got = chats.map(|key| std::mem::take(&mut app.run_state_mut(key).queued).len());
        assert_eq!(got, reached, "{:?}", app.arrangement().groups);
    }
}
