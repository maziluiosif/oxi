//! Paint-only feedback for the visible turn. No extra widgets or hit targets.
use std::time::{Duration, Instant};

use super::OxiApp;
use crate::model::AssistantBlock;
use crate::theme::*;
use eframe::egui::{self, Color32, Id, Rect, Stroke, StrokeKind, Ui, epaint};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Activity {
    Idle,
    Paused,
    Approval,
    Working,
    Writing(usize),
    Tool(usize),
}

impl OxiApp {
    fn composer_activity(&self) -> Activity {
        let Some(run) = self.active_run_state() else {
            return Activity::Idle;
        };
        if !run.waiting_response {
            return if run.stream_error.is_some() {
                Activity::Paused
            } else {
                Activity::Idle
            };
        }
        let key = self.active_session_key();
        if self.remote_offline(key)
            || run.stream_retrying.is_some()
            || self.stall_for(key).is_some()
        {
            return Activity::Paused;
        }
        if run.pending_approval.is_some() {
            return Activity::Approval;
        }
        let Some(reply) = self
            .active_session()
            .messages
            .last()
            .filter(|m| m.streaming)
        else {
            return Activity::Working;
        };
        match reply.blocks.last() {
            Some(AssistantBlock::Answer(text)) if !text.is_empty() => Activity::Writing(text.len()),
            Some(AssistantBlock::Tool { .. }) => Activity::Tool(reply.blocks.len()),
            _ => Activity::Working,
        }
    }

    pub(super) fn paint_composer_activity(&self, ui: &Ui, card: Rect, send: Rect) {
        if !ui.is_rect_visible(card) {
            return;
        }
        let activity = self.composer_activity();
        let id = Id::new("composer_activity");
        let previous = ui.ctx().data(|d| d.get_temp::<Motion>(id));
        if activity == Activity::Idle && previous.is_none() {
            return;
        }
        let now = ui.input(|i| i.time);
        let chat = Id::new((
            self.active_session_key(),
            &self.active_session().session_file,
        ));
        let turn = self.active_run_state().and_then(|r| r.stream_started_at);
        let Some(motion) = Motion::advance(previous, chat, turn, activity, now) else {
            if previous.is_some() {
                ui.ctx().data_mut(|d| d.remove::<Motion>(id));
            }
            return;
        };
        ui.ctx().data_mut(|d| d.insert_temp(id, motion));

        // Working turns already have a repaint timer. Only the short outro outlives it.
        let painter = ui.painter();
        if activity == Activity::Idle {
            ui.ctx().request_repaint_after(Duration::from_millis(32));
        }
        if activity == Activity::Approval {
            let alpha = 0.53 + 0.24 * (now as f32 * 2.4).sin();
            painter.rect_stroke(
                card,
                RADIUS_PANEL,
                Stroke::new(1.5, c_warning_fg().gamma_multiply(alpha)),
                StrokeKind::Inside,
            );
            return;
        }
        let accent = c_accent();
        let age = (now - motion.started) as f32;
        let pulse = (1.0 - (now - motion.pulse) as f32 / 0.6).clamp(0.0, 1.0);
        let fade = if activity == Activity::Idle {
            (1.0 - (now - motion.ended) as f32 / FADE).clamp(0.0, 1.0)
        } else {
            1.0
        };
        if age < 0.45 && activity != Activity::Idle {
            let t = age / 0.45;
            painter.circle_stroke(
                send.center(),
                send.width() * 0.5 + 1.0 + 8.0 * t,
                Stroke::new(1.6, accent.gamma_multiply(0.8 * (1.0 - t).powi(2))),
            );
        }
        let wash = 0.06 + 0.32 * pulse * pulse + 0.42 * (1.0 - fade);
        paint_trail(painter, card, motion.phase, accent, wash, fade);
    }
}

const FADE: f32 = 0.52;

#[derive(Clone, Copy)]
struct Motion {
    chat: Id,
    turn: Option<Instant>,
    activity: Activity,
    last: f64,
    started: f64,
    ended: f64,
    pulse: f64,
    phase: f32,
    boost: f32,
}

impl Motion {
    fn advance(
        previous: Option<Self>,
        chat: Id,
        turn: Option<Instant>,
        activity: Activity,
        now: f64,
    ) -> Option<Self> {
        if activity == Activity::Paused {
            return None;
        }
        let previous = previous.filter(|m| m.chat == chat && now - m.last < 0.8);
        if activity == Activity::Idle {
            let mut m = previous?;
            if m.activity != Activity::Idle {
                m.ended = now;
                m.activity = activity;
            }
            m.last = now;
            return (now - m.ended < FADE as f64).then_some(m);
        }
        let Some(mut m) = previous.filter(|m| m.turn == turn && m.activity != Activity::Idle)
        else {
            // Returning to a running chat shouldn't replay the send ripple.
            let age = turn.map_or(1.0, |t| t.elapsed().as_secs_f64().min(1.0));
            return Some(Self {
                chat,
                turn,
                activity,
                last: now,
                started: now - age,
                ended: 0.0,
                pulse: now - age,
                phase: 0.0,
                boost: 0.0,
            });
        };
        let dt = (now - m.last) as f32;
        m.boost = (m.boost - dt * 1.8).max(0.0);
        if activity != m.activity {
            match activity {
                Activity::Tool(_) => m.pulse = now,
                Activity::Writing(_) => m.boost = 1.0,
                _ => {}
            }
        }
        // Integrate speed so text bursts never jump the highlight around the border.
        if activity != Activity::Approval {
            m.phase = (m.phase + dt * (0.18 + 0.07 * m.boost)).fract();
        }
        m.last = now;
        m.activity = activity;
        Some(m)
    }
}

/// One continuous mesh, with a bright hairline and a soft halo on either side.
/// Walk the same rounded corners as the frame, starting beside Send (bottom right).
fn paint_trail(
    painter: &egui::Painter,
    card: Rect,
    phase: f32,
    accent: Color32,
    wash: f32,
    fade: f32,
) {
    let rect = card.shrink(0.5);
    let radius = RADIUS_PANEL as f32 - 0.5;
    if rect.size().min_elem() <= 2.0 * radius {
        return;
    }
    let inner = rect.shrink(radius);
    let mut path = Vec::with_capacity(40);
    epaint::tessellator::path::rounded_rectangle(
        &mut path,
        rect,
        epaint::CornerRadiusF32::same(radius),
    );
    path.push(path[0]);
    let perimeter: f32 = path.windows(2).map(|p| p[0].distance(p[1])).sum();
    // Cross-section of the light, from the inside of the card to the outside.
    const PROFILE: [(f32, f32); 6] = [
        (-5.0, 0.0),
        (-1.1, 0.14),
        (-0.45, 1.0),
        (0.45, 1.0),
        (1.1, 0.14),
        (5.0, 0.0),
    ];
    let mut mesh = egui::Mesh::default();
    let sections = (perimeter / 9.0) as usize + path.len();
    mesh.reserve_vertices(sections * PROFILE.len());
    mesh.reserve_triangles(sections * (PROFILE.len() - 1) * 2);
    let mut distance = 0.0;
    for pair in path.windows(2) {
        let [a, b] = [pair[0], pair[1]];
        let length = a.distance(b);
        let steps = (length / 9.0).ceil() as usize;
        for i in 0..=steps {
            if i == 0 && distance > 0.0 {
                continue;
            }
            let t = i as f32 / steps as f32;
            let p = a.lerp(b, t);
            let normal = (p - inner.clamp(p)).normalized();
            let behind = (phase - (distance + length * t) / perimeter + 0.5).rem_euclid(1.0) - 0.5;
            let span = if behind < 0.0 { 0.06 } else { 0.32 };
            let light = (1.0 - (behind / span).powi(2)).max(0.0).powi(3);
            let strength = (wash + 0.91 * light).min(1.0) * fade;
            let base = mesh.vertices.len() as u32;
            for (offset, opacity) in PROFILE {
                mesh.colored_vertex(
                    p + normal * offset,
                    accent.gamma_multiply(strength * opacity),
                );
            }
            if base > 0 {
                let stride = PROFILE.len() as u32;
                for j in base..base + stride - 1 {
                    let prev = j - stride;
                    mesh.add_triangle(prev, prev + 1, j);
                    mesh.add_triangle(j, prev + 1, j + 1);
                }
            }
        }
        distance += length;
    }
    painter.add(egui::Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::PendingApproval;
    use crate::model::ChatMessage;

    fn app() -> OxiApp {
        crate::secrets::use_mock_store();
        let mut app = OxiApp::new();
        app.conv.no_workspace = false;
        app.conv.composer = Default::default();
        app.flow.sessions.clear();
        let workspace = app.active_workspace_mut();
        workspace.root_path = ".".into();
        workspace.active = 0;
        workspace.sessions = vec![OxiApp::blank_session("Test")];
        app
    }

    #[test]
    fn follows_the_turn_even_while_composing_a_followup() {
        let mut app = app();
        let key = app.active_session_key();
        assert_eq!(app.composer_activity(), Activity::Idle);
        app.run_state_mut(key).begin_waiting_response();
        app.conv.composer.input = "Include tests".into();
        assert!(!app.composer_send_control().stop);
        assert_eq!(app.composer_activity(), Activity::Working);
        let mut reply = ChatMessage::streaming_assistant(None);
        reply.append_answer("Hi");
        app.active_session_mut().messages.push(reply);
        assert_eq!(app.composer_activity(), Activity::Writing(2));
        app.active_session_mut().messages[0].start_tool("read", Some("1"), None);
        assert_eq!(app.composer_activity(), Activity::Tool(2));
        app.run_state_mut(key).last_event_at = Some(Instant::now() - Duration::from_secs(310));
        assert_eq!(app.composer_activity(), Activity::Paused);
        app.run_state_mut(key).pending_approval =
            Some(PendingApproval::for_elicitation(&serde_json::json!({})));
        assert_eq!(app.composer_activity(), Activity::Approval);
        app.run_state_mut(key).pending_approval = None;
        app.run_state_mut(key).last_event_at = Some(Instant::now());
        app.run_state_mut(key).stream_retrying = Some("retry".into());
        assert_eq!(app.composer_activity(), Activity::Paused);
        app.run_state_mut(key).end_waiting_response();
        assert_eq!(app.composer_activity(), Activity::Idle);
    }

    #[test]
    fn transitions_preserve_phase_and_never_flash_another_chat() {
        let chat = Id::new("one");
        let turn = Some(Instant::now());
        let next = |m, activity, t| Motion::advance(m, chat, turn, activity, t).unwrap();
        let a = next(None, Activity::Working, 0.0);
        let b = next(Some(a), Activity::Working, 0.1);
        let c = next(Some(b), Activity::Writing(25), 0.2);
        assert!(c.phase - b.phase > b.phase);
        let d = next(Some(c), Activity::Tool(1), 0.3);
        assert_eq!(d.pulse, 0.3);
        let e = next(Some(d), Activity::Tool(1), 0.4);
        assert_eq!(e.pulse, d.pulse);
        let f = next(Some(e), Activity::Approval, 0.5);
        assert_eq!(f.phase, e.phase);
        assert!(Motion::advance(Some(f), Id::new("two"), None, Activity::Idle, 0.6).is_none());
        assert!(Motion::advance(Some(f), chat, turn, Activity::Paused, 0.6).is_none());
        let g = Motion::advance(Some(e), chat, None, Activity::Idle, 0.6).unwrap();
        assert!(Motion::advance(Some(g), chat, None, Activity::Idle, 1.2).is_none());
    }

    #[test]
    #[ignore = "renders the actual composer with simulated turn events"]
    fn render_activity_preview() {
        use egui_kittest::kittest::Queryable;
        let dir = std::path::PathBuf::from(std::env::var("OXI_ACTIVITY_PREVIEW").unwrap());
        for (theme, width) in [("dark", 720.0), ("light", 320.0), ("dark", 200.0)] {
            let mut initialized = false;
            let mut harness = egui_kittest::Harness::builder()
                .with_size(egui::vec2(width + 48.0, 130.0))
                .with_step_dt(1.0 / 30.0)
                .wgpu()
                .build_ui_state(
                    |ui, app: &mut OxiApp| {
                        if !initialized {
                            apply_theme(ui.ctx(), theme);
                            initialized = true;
                            return;
                        }
                        let screen = ui.ctx().content_rect();
                        ui.painter()
                            .with_clip_rect(screen)
                            .rect_filled(screen, 0, c_bg_main());
                        ui.scope_builder(
                            egui::UiBuilder::new().max_rect(screen.shrink(24.0)),
                            |ui| {
                                app.render_composer(ui, width);
                            },
                        );
                    },
                    app(),
                );
            harness.run_steps(4);
            let key = harness.state().active_session_key();
            let send = harness.get_by_label("Send message").rect();
            for frame in 0..240 {
                let app = harness.state_mut();
                match frame {
                    10 => {
                        app.run_state_mut(key).begin_waiting_response();
                        app.active_session_mut()
                            .messages
                            .push(ChatMessage::streaming_assistant(None));
                    }
                    62 => app.active_session_mut().messages[0].start_tool("read", Some("1"), None),
                    97..=139 => app.active_session_mut().messages[0].append_answer("a"),
                    145 => {
                        app.run_state_mut(key).pending_approval =
                            Some(PendingApproval::for_elicitation(&serde_json::json!({})))
                    }
                    187 => app.run_state_mut(key).pending_approval = None,
                    212 => app.run_state_mut(key).end_waiting_response(),
                    _ => {}
                }
                harness.step();
                if frame == 50 {
                    assert_eq!(harness.get_by_label("Stop generation").rect(), send);
                    assert!(send.right() < width + 32.0);
                }
                if width == 720.0 || matches!(frame, 12 | 65 | 114 | 165 | 238) {
                    harness
                        .render()
                        .unwrap()
                        .save(dir.join(format!("{theme}-{width}-{frame:03}.png")))
                        .unwrap();
                }
            }
        }
    }
}
