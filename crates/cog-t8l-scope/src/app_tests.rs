//! App-level rules, with a recording chain in place of the cogs.

use std::cell::RefCell;
use std::rc::Rc;

use cog_gamepad_map::profile::{AxisMap, Launch, Profile};
use serde_json::{Value, json};
use web_time::Instant;

use crate::actions::Action;
use crate::app::{App, Caps, Mode};
use crate::chain::{Chain, ChainConfig, ChainError, ChainEvent, FrameSource, VirtualOut};
use crate::library::MemLibrary;
use crate::model::Tone;
use crate::settings::sample_state;

#[derive(Default)]
struct Fake {
    running: bool,
    started: Vec<ChainConfig>,
    commands: Vec<Value>,
    profiles: Vec<(String, Profile)>,
    events: Vec<ChainEvent>,
    refuse_commands: bool,
}

#[derive(Clone, Default)]
struct Handle(Rc<RefCell<Fake>>);

impl Chain for Handle {
    fn start(&mut self, cfg: &ChainConfig) -> Result<(), ChainError> {
        cfg.validate()?;
        let mut f = self.0.borrow_mut();
        f.running = true;
        f.started.push(cfg.clone());
        Ok(())
    }
    fn stop(&mut self) {
        self.0.borrow_mut().running = false;
    }
    fn is_running(&self) -> bool {
        self.0.borrow().running
    }
    fn poll(&mut self) -> Vec<ChainEvent> {
        std::mem::take(&mut self.0.borrow_mut().events)
    }
    fn send_command(&mut self, cmd: &Value) -> Result<(), ChainError> {
        let mut f = self.0.borrow_mut();
        if f.refuse_commands {
            return Err(ChainError::Refused("invalid_argument: test".into()));
        }
        f.commands.push(cmd.clone());
        Ok(())
    }
    fn send_profile(&mut self, name: &str, profile: &Profile) -> Result<(), ChainError> {
        self.0
            .borrow_mut()
            .profiles
            .push((name.to_string(), profile.clone()));
        Ok(())
    }
    fn describe(&self) -> &'static str {
        "fake"
    }
}

fn app() -> (App, Handle) {
    let h = Handle::default();
    let a = App::new(
        Box::new(h.clone()),
        Box::new(MemLibrary::default()),
        Caps::native(),
    );
    (a, h)
}

fn last_note(a: &App) -> (Tone, String) {
    let n = a.note.clone().expect("a note was set");
    (n.tone, n.text)
}

fn feed(a: &mut App, h: &Handle, ev: ChainEvent) {
    h.0.borrow_mut().events.push(ev);
    a.pump(Instant::now());
}

#[test]
fn starting_on_the_simulated_t8l_streams_channels_and_applies_the_starter_profile() {
    let (mut a, h) = app();
    a.start();
    let f = h.0.borrow();
    assert_eq!(f.started.len(), 1);
    assert_eq!(f.started[0].frames, FrameSource::T8lChannels);
    assert_eq!(
        f.profiles[0].0, "t8l-starter",
        "the built-in profile cannot map the radio stream"
    );
    drop(f);
    assert_eq!(last_note(&a).0, Tone::Ok);
}

#[test]
fn a_hid_source_keeps_the_built_in_profile() {
    let (mut a, h) = app();
    a.connect.mode = Mode::HidSimulated;
    a.start();
    assert_eq!(h.0.borrow().profiles[0].0, "default");
}

#[test]
fn a_profile_the_user_chose_survives_starting_a_chain() {
    let (mut a, h) = app();
    let mut p = Profile::standard();
    p.description = Some("mine".into());
    a.library.save("mine", &p).expect("saves");
    a.activate_game("mine");
    a.start();
    let f = h.0.borrow();
    assert_eq!(f.profiles.last().map(|p| p.0.as_str()), Some("mine"));
}

#[test]
fn an_incomplete_selection_starts_nothing_and_says_why() {
    let (mut a, h) = app();
    a.connect.mode = Mode::T8lPort;
    a.start();
    assert!(h.0.borrow().started.is_empty());
    let (tone, text) = last_note(&a);
    assert_eq!(tone, Tone::Crit);
    assert!(text.contains("serial port"), "{text}");
}

#[test]
fn a_write_is_held_until_confirmed_then_sent_exactly_once() {
    let (mut a, h) = app();
    a.start();
    feed(&mut a, &h, ChainEvent::State(sample_state()));
    a.device
        .draft
        .as_mut()
        .expect("draft follows the radio")
        .volume = 12;
    a.request_settings_write();
    assert!(
        h.0.borrow().commands.is_empty(),
        "nothing is sent before the confirm click"
    );
    assert!(a.device.gate.pending().is_some());
    a.confirm();
    a.confirm();
    let f = h.0.borrow();
    assert_eq!(f.commands.len(), 1, "a confirmed write is sent once");
    assert_eq!(f.commands[0]["cmd"], "write_settings");
    assert_eq!(f.commands[0]["settings"], json!({"volume": 12}));
}

#[test]
fn a_cancelled_write_is_never_sent() {
    let (mut a, h) = app();
    a.start();
    a.request(Action::TrimReset);
    a.cancel();
    a.confirm();
    assert!(h.0.borrow().commands.is_empty());
}

#[test]
fn writing_unchanged_settings_is_refused_with_a_reason() {
    let (mut a, h) = app();
    a.start();
    a.request_settings_write();
    assert_eq!(last_note(&a).0, Tone::Warn, "no settings yet");
    feed(&mut a, &h, ChainEvent::State(sample_state()));
    a.request_settings_write();
    assert!(last_note(&a).1.contains("nothing to write"));
    assert!(a.device.gate.pending().is_none());
}

#[test]
fn the_form_follows_the_radio_until_the_user_has_edits() {
    let (mut a, h) = app();
    a.start();
    feed(&mut a, &h, ChainEvent::State(sample_state()));
    assert_eq!(a.device.draft, a.device.base);
    a.device.draft.as_mut().expect("draft").volume = 3;
    let mut s2 = sample_state();
    s2["device_info"]["volume"] = json!(20);
    feed(&mut a, &h, ChainEvent::State(s2));
    assert_eq!(
        a.device.base.as_ref().expect("base").volume,
        20,
        "the radio's value is tracked"
    );
    assert_eq!(
        a.device.draft.as_ref().expect("draft").volume,
        3,
        "the user's edit is kept"
    );
    a.revert_settings();
    assert_eq!(a.device.draft, a.device.base);
}

#[test]
fn the_answer_to_a_sent_command_becomes_a_note_and_clears_it_from_pending() {
    let (mut a, h) = app();
    a.start();
    a.send_read("version");
    let id = h.0.borrow().commands[0]["id"]
        .as_str()
        .expect("id")
        .to_string();
    assert_eq!(a.device.pending, std::slice::from_ref(&id));
    feed(
        &mut a,
        &h,
        ChainEvent::Event(json!({"id": id, "cmd": "version", "status": "ok"})),
    );
    assert!(a.device.pending.is_empty());
    assert_eq!(last_note(&a), (Tone::Ok, "version: ok".to_string()));
    a.send_read("read_settings");
    let id2 = h.0.borrow().commands[1]["id"]
        .as_str()
        .expect("id")
        .to_string();
    feed(
        &mut a,
        &h,
        ChainEvent::Event(
            json!({"id": id2, "cmd": "read_settings", "status": "error", "reason": "timeout", "detail": "no reply"}),
        ),
    );
    let (tone, text) = last_note(&a);
    assert_eq!(tone, Tone::Crit);
    assert!(
        text.contains("timeout") && text.contains("no reply"),
        "{text}"
    );
}

#[test]
fn a_refused_command_is_reported_and_not_left_pending() {
    let (mut a, h) = app();
    a.start();
    h.0.borrow_mut().refuse_commands = true;
    a.send_read("version");
    assert!(a.device.pending.is_empty());
    let (tone, text) = last_note(&a);
    assert_eq!(tone, Tone::Crit);
    assert!(text.starts_with("not sent"), "{text}");
}

#[test]
fn a_dead_child_is_shown_and_the_app_keeps_running() {
    use crate::chain::{ChildKind, ChildStatus};
    let (mut a, h) = app();
    a.start();
    feed(
        &mut a,
        &h,
        ChainEvent::Child {
            kind: ChildKind::T8lLink,
            status: ChildStatus::Exited(Some(2)),
        },
    );
    assert_eq!(
        a.live.children[&ChildKind::T8lLink],
        ChildStatus::Exited(Some(2))
    );
    a.start();
    assert_eq!(last_note(&a).0, Tone::Ok, "the chain can be started again");
}

#[test]
fn profiles_are_created_saved_edited_and_deleted_through_the_library() {
    let (mut a, _h) = app();
    a.create_game("flight", &Profile::standard());
    assert_eq!(a.games.names, ["flight"]);
    assert_eq!(a.games.selected.as_deref(), Some("flight"));
    // An existing profile is never overwritten by Create.
    let before = a.games.text.clone();
    a.create_game("flight", &crate::library::t8l_starter());
    assert_eq!(last_note(&a).0, Tone::Warn);
    assert_eq!(a.games.text, before);
    // Broken text is refused and the stored profile is untouched.
    a.games.text = "bogus = 1".into();
    assert!(a.games.dirty());
    a.save_game();
    assert_eq!(last_note(&a).0, Tone::Crit);
    assert_eq!(
        a.library.load("flight").expect("still there"),
        Profile::standard()
    );
    // A valid edit is saved in the mapper's format.
    let mut p = Profile::standard();
    p.description = Some("edited".into());
    a.games.text = p.to_toml().expect("serialises");
    a.save_game();
    assert_eq!(
        a.library
            .load("flight")
            .expect("saved")
            .description
            .as_deref(),
        Some("edited")
    );
    assert!(!a.games.dirty());
    // Delete.
    a.delete_game();
    assert!(a.games.names.is_empty() && a.games.selected.is_none());
    assert!(a.library.load("flight").expect_err("gone").is_not_found());
}

#[test]
fn a_bad_profile_name_is_refused_by_the_mappers_rules() {
    let (mut a, _h) = app();
    for bad in ["../evil", "a/b", ".x", "CON"] {
        a.create_game(bad, &Profile::standard());
        assert_eq!(last_note(&a).0, Tone::Crit, "{bad}");
    }
    assert!(a.games.names.is_empty());
}

#[test]
fn activating_a_profile_sends_it_to_a_running_chain() {
    let (mut a, h) = app();
    a.library.save("g", &Profile::standard()).expect("saves");
    a.activate_game("g");
    assert!(
        h.0.borrow().profiles.is_empty(),
        "no chain running: nothing to send to"
    );
    assert_eq!(a.active.name, "g");
    a.start();
    a.activate_game("g");
    assert_eq!(
        h.0.borrow().profiles.last().map(|p| p.0.as_str()),
        Some("g")
    );
}

#[test]
fn editing_the_active_profile_is_validated_before_it_reaches_the_mapper() {
    let (mut a, h) = app();
    a.start();
    let sent = h.0.borrow().profiles.len();
    a.active.profile.axes.lx = Some(AxisMap {
        deadzone: 3.0,
        ..AxisMap::from_source(0)
    });
    a.apply_active();
    assert_eq!(last_note(&a).0, Tone::Crit);
    assert_eq!(
        h.0.borrow().profiles.len(),
        sent,
        "an invalid profile is not sent"
    );
    a.save_active("bad");
    assert!(
        a.library.names().expect("readable").is_empty(),
        "nor stored"
    );
    a.active.profile.axes.lx = Some(AxisMap {
        deadzone: 0.1,
        ..AxisMap::from_source(0)
    });
    a.apply_active();
    assert_eq!(h.0.borrow().profiles.len(), sent + 1);
    assert!(!a.active.edited());
    a.save_active("good");
    assert_eq!(a.library.names().expect("readable"), ["good"]);
}

#[test]
fn launch_runs_only_the_saved_profiles_command_and_reports_a_failure() {
    let (mut a, _h) = app();
    let mut p = Profile::standard();
    p.launch = Some(Launch {
        program: "/nonexistent/definitely-not-here".into(),
        args: vec!["--x".into()],
    });
    a.library.save("sim", &p).expect("saves");
    a.select_game("sim");
    a.launch_game();
    let (tone, text) = last_note(&a);
    assert_eq!(tone, Tone::Crit);
    assert!(text.starts_with("not launched"), "{text}");
    // A profile with no launch command refuses with a reason.
    a.library
        .save("plain", &Profile::standard())
        .expect("saves");
    a.select_game("plain");
    a.launch_game();
    assert!(last_note(&a).1.contains("no launch command"));
}

#[test]
fn launch_is_refused_where_programs_cannot_be_started() {
    let h = Handle::default();
    let mut a = App::new(Box::new(h), Box::new(MemLibrary::default()), Caps::web());
    a.library.save("sim", &Profile::standard()).expect("saves");
    a.select_game("sim");
    a.launch_game();
    assert_eq!(last_note(&a).0, Tone::Warn);
}

#[test]
fn the_virtual_pad_selection_reaches_the_chain_config() {
    let (mut a, h) = app();
    a.connect.virtual_out = VirtualOut::DryRun;
    a.start();
    assert_eq!(h.0.borrow().started[0].virtual_out, VirtualOut::DryRun);
}

// ---- the window draws without panicking in every tab and state ----

fn draw_frames(a: &mut App, n: usize) {
    use eframe::egui;
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    for i in 0..n {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1180.0, 780.0),
            )),
            time: Some(i as f64 * 0.016),
            ..Default::default()
        };
        let _ = ctx.run_ui(input, |ui| a.draw(ui));
    }
}

fn each_tab(a: &mut App) {
    use crate::app::Tab;
    for t in [Tab::Device, Tab::Controller, Tab::Games] {
        a.tab = t;
        draw_frames(a, 3);
    }
}

#[test]
fn every_tab_draws_while_nothing_is_running() {
    let (mut a, _h) = app();
    each_tab(&mut a);
}

#[test]
fn every_tab_draws_with_live_data_a_held_write_and_a_selected_profile() {
    use crate::chain::{ChildKind, ChildStatus};
    let (mut a, h) = app();
    a.start();
    for ev in [
        ChainEvent::Child {
            kind: ChildKind::T8lLink,
            status: ChildStatus::Running,
        },
        ChainEvent::State(sample_state()),
        ChainEvent::Frame(
            json!({"schema":"gamepad.frame.v1","provenance":"simulated","health":"ok",
            "axes":[0.1,-0.5,null,1.0,0.0,0.0,0.0,0.0,0.0,0.0],"axis_codes":[0,1,2,3,4,5,6,7,8,9],
            "buttons":[true,false],"button_codes":[0,1],"hats":[[0,1]]}),
        ),
        ChainEvent::Mapped(
            json!({"schema":"gamepad.mapped.v1","lx":0.2,"ly":-0.2,"rx":0.0,"ry":1.0,"lt":0.5,"rt":0.0,"buttons":4096,"profile":"t8l-starter","provenance":"simulated"}),
        ),
        ChainEvent::Event(
            json!({"id":"scope-1","cmd":"write_settings","status":"error","reason":"not_identified","detail":"x"}),
        ),
        ChainEvent::Log {
            kind: ChildKind::GamepadMap,
            line: "hello".into(),
        },
    ] {
        h.0.borrow_mut().events.push(ev);
    }
    a.pump(Instant::now());
    a.device.draft.as_mut().expect("draft").volume = 5;
    a.request_settings_write();
    assert!(a.device.gate.pending().is_some());
    a.create_game("g", &Profile::standard());
    each_tab(&mut a);
    // A dead link is drawn as a status.
    h.0.borrow_mut().events.push(ChainEvent::Child {
        kind: ChildKind::T8lLink,
        status: ChildStatus::Exited(Some(1)),
    });
    a.pump(Instant::now());
    each_tab(&mut a);
}
