//! A deploy to a Skipper is one frozen deploy (PR #684 round five, the
//! owner's rule, 2026-11-29): it fixes what it deploys when it starts,
//! replays exactly that on the box, and sends exactly that, or it sends
//! nothing. "Sends" is every call that puts something on the Skipper: the
//! I/O list's check and save, and the program.
//!
//! The choices the contract leaves open, as these tests hold them (the
//! safer one for someone standing at the machine):
//! - Until the I/O list is saved on the Skipper, any edit or save of the
//!   open project stops the deploy, which says the project changed, even
//!   if the text is typed back (G3: the box replays its own files, so the
//!   text alone does not say what it replayed). The machine runs what it
//!   ran, and nobody who saw a mistake and typed over it finds the mistake
//!   running.
//! - Once the list is saved the Skipper restarts with its old program on
//!   the new list, stopped (no boot starts a program, #761), so a Run
//!   there would run the old program on the new list. Nothing the page
//!   does then may leave it like that: the program that was replayed with
//!   that list still goes.
//! - A deploy another project or a sign-out ends, ends at once, not when
//!   its slow answer comes, which may be never.
//!
//! The box is the bench box's real API; the Skipper is
//! [`super::skipper_running_tests`]'s, helmsman-nodecore's router and the
//! firmware's restart on a saved list. Each replay is kept with the
//! `main.st` the box had when it ran (the box replays its own files) and
//! the I/O list it was given, and each write to the Skipper is held to
//! the last replay before it, byte for byte ([`only_what_was_replayed`]).

use super::skipper_running_tests::{
    Made, Skipper, Write, answer_again, answer_late, frame_at, skipper_page, step, text_rects_in,
};
use super::*;
use crate::skipper_map_tests::{DRIVE, lines_of, recorded};
use helmsman_nodecore::api::State;
use helmsman_nodecore::check::Check;

/// What the Skipper has run for days.
const OLD: &str = "PROGRAM first_time\nVAR_INPUT\n  enabled : BOOL;\nEND_VAR\nVAR_OUTPUT\n  enable : INT;\nEND_VAR\nenable := 0;\nEND_PROGRAM\n";

/// The project's program.
const MAIN_ST: &str = "PROGRAM first_time\nVAR_INPUT\n  light_switch : BOOL;\nEND_VAR\nVAR_OUTPUT\n  lamp_on : BOOL;\nEND_VAR\nlamp_on := light_switch;\nEND_PROGRAM\n";

/// Project `other`'s program in these tests: never the Skipper's.
const OTHERS_MARK: &str = "motor_run";

/// The project's io.map: the Skipper's E1213 as `IO`, its first input
/// under the user's name, and the output a placeholder.
const MAP_IO: &str = "device IO device:moxa-iologik-e1213 192.168.33.60\nin  light_switch bool IO ch:DI-00\nout lamp_on bool sim\n";

const PROFILE: &str = include_str!("../../../../docs/devices/moxa-iologik-e1213.device");

fn is_check(q: &PReq) -> bool {
    q.method == "POST" && q.url.starts_with("/api/projects/") && q.url.ends_with("/check")
}

fn is_replay(q: &PReq) -> bool {
    q.method == "POST" && q.url.starts_with("/api/projects/") && q.url.ends_with("/replay")
}

/// The Skipper's answer to the start of its check of the I/O list.
fn is_map_check(q: &PReq) -> bool {
    q.call.on_node() && q.method == "POST" && q.url == "/api/io_map/check"
}

/// How that check went.
fn is_map_result(q: &PReq) -> bool {
    q.call.on_node() && q.method == "GET" && q.url == "/api/io_map/check"
}

/// A page watching a Skipper, and both of their boxes.
struct Rig {
    b: Bench,
    jar: Jar,
    sk: Skipper,
    h: Harness,
}

impl Rig {
    /// `first_time` with `files` open, the Skipper running [`OLD`] on `list`.
    fn new(list: &str, files: &[(&str, &str)]) -> Self {
        Self::on(Bench::new(), list, files)
    }

    fn on(b: Bench, list: &str, files: &[(&str, &str)]) -> Self {
        let jar = Jar::default();
        let mut sk = Skipper::new(Some(("first_time", OLD, State::Running)), list);
        sk.view.check = Some(Check::default());
        let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(files));
        h.app.chrome.show_code();
        let mut r = Self { b, jar, sk, h };
        r.steps(10);
        r
    }

    /// The recording's project, whose list the Skipper does not have yet.
    fn recording() -> Self {
        Self::new(
            &recorded(),
            &[
                ("main.st", MAIN_ST),
                (helmsman_project::IO_MAP, MAP_IO),
                ("moxa-iologik-e1213.device", PROFILE),
            ],
        )
    }

    /// `n` rounds of [`step`], half a second of page time each, so what is
    /// due (the check's result, the Skipper's restart) comes due.
    fn steps(&mut self, n: usize) {
        for _ in 0..n {
            step(&self.b, &self.jar, &mut self.sk, &mut self.h);
            self.h.time += 0.5;
        }
    }

    fn p(&mut self) -> &mut BoxProjects {
        &mut self.h.bv().projects
    }

    fn deploy(&self) -> &Deploy {
        &self.h.app.boxv.as_ref().unwrap().projects.deploy
    }

    /// Deploy on the toolbar, then Deploy on the sheet it opens. What the
    /// sheet itself asked the box is forgotten: what follows is the
    /// deploy's own.
    fn press_deploy(&mut self) {
        self.h.press("code deploy");
        self.steps(12);
        self.h.frame(vec![]);
        assert!(
            self.h.app.chrome.rect("deploy sheet deploy").is_some(),
            "setup: the sheet offers Deploy: {:?}",
            self.deploy()
        );
        assert_eq!(self.sk.writes, [], "the sheet alone puts nothing on the Skipper");
        self.sk.replays.clear();
        self.sk.calls.clear();
        self.h.press("deploy sheet deploy");
    }

    /// [`Self::press_deploy`], then on until the answer `hold` picks is
    /// held back.
    fn deploy_until(&mut self, hold: fn(&PReq) -> bool) {
        // The sheet's own check and replay are answered as usual.
        self.press_deploy();
        self.hold_next(hold);
    }

    /// On until one more answer `hold` picks is held back.
    fn hold_next(&mut self, hold: fn(&PReq) -> bool) {
        let held = |sk: &Skipper| sk.late.iter().filter(|(q, _)| hold(q)).count();
        let before = held(&self.sk);
        self.sk.hold = Some(hold);
        for _ in 0..40 {
            self.steps(1);
            if held(&self.sk) > before {
                self.sk.hold = None;
                return;
            }
        }
        panic!(
            "setup: the deploy never asked it: {:?}, put on the Skipper {:?}",
            self.deploy(),
            self.sk.writes
        );
    }

    /// The first held answer `pick` picks, and what comes of it.
    fn late(&mut self, pick: fn(&PReq) -> bool) {
        answer_late(&mut self.sk, &mut self.h, pick);
        self.steps(60);
    }

    /// Every write held to the last replay before it, byte for byte: the
    /// I/O list to what the box was given, the program to the `main.st` it
    /// replayed. A saved list is followed by its program.
    #[track_caller]
    fn only_what_was_replayed(&self, case: &str) {
        for (w, replays) in &self.sk.writes {
            let ran = self.sk.ran_before(*replays).unwrap_or_else(|| {
                panic!(
                    "{case}: put on the Skipper with no replay that ran before it: {w:?}; replays {:?}",
                    self.sk.replays
                )
            });
            match w {
                Write::Check(t) | Write::Save(t) => assert_eq!(
                    Some(t),
                    ran.io_map.as_ref(),
                    "{case}: the I/O list sent is not the one replayed"
                ),
                Write::Program { source, .. } => {
                    assert_eq!(
                        source, &ran.main,
                        "{case}: the program sent is not the one replayed"
                    );
                }
            }
        }
    }

    /// Nothing at all was put on the Skipper, which runs what it ran.
    #[track_caller]
    fn nothing_sent(&self, case: &str) {
        assert_eq!(
            self.sk.writes,
            [],
            "{case}: put on the Skipper ({:?}); replays {:?}",
            self.deploy(),
            self.sk.replays
        );
        assert_eq!(
            self.sk.view.module.as_ref().unwrap().source,
            OLD,
            "{case}: it runs what it ran"
        );
    }

    /// The page is not left at work, on the state or on the screen.
    #[track_caller]
    fn not_busy(&mut self, case: &str) {
        assert!(
            !self.deploy().busy(),
            "{case}: the page is left at {:?}",
            self.deploy()
        );
        self.h.frame(vec![]);
        assert!(
            !self.h.drew("Replaying in the simulation")
                && self.h.app.chrome.rect("agent deploying").is_none(),
            "{case}: the spinner is left on screen"
        );
    }

    /// Why the deploy ended, in words a controls engineer reads.
    #[track_caller]
    fn reason(&mut self, case: &str) -> String {
        let why = match self.deploy() {
            Deploy::Failed(w) => w.clone(),
            other => match &self.h.app.boxv.as_ref().unwrap().projects.notice {
                Some((n, true)) => n.clone(),
                _ => panic!("{case}: the deploy ended with no reason: {other:?}"),
            },
        };
        let low = why.to_lowercase();
        for jargon in ["io_map", "sha256", "sha-256", "hash", "frozen", "buffer", "agent"] {
            assert!(!low.contains(jargon), "{case}: plain words: {why}");
        }
        assert!(!why.trim().is_empty(), "{case}: a reason");
        why
    }
}

/// The whole way: the sheet, the box's check and replay, the Skipper's
/// check of the list, its save and restart, then the program. What the
/// Skipper gets is what was replayed, byte for byte, and it ends up
/// running the project on its list. The page reads the Skipper's list
/// again after the restart, and that being the new one stops nothing.
#[test]
fn a_whole_deploy_puts_on_the_skipper_exactly_what_was_replayed() {
    let mut r = Rig::recording();
    r.press_deploy();
    r.steps(80);
    r.only_what_was_replayed("the whole deploy");
    let kinds: Vec<&str> =
        r.sk.writes
            .iter()
            .map(|(w, _)| match w {
                Write::Check(_) => "check",
                Write::Save(_) => "save",
                Write::Program { .. } => "program",
            })
            .collect();
    assert_eq!(kinds, ["check", "save", "program"], "{:?}", r.deploy());
    assert_eq!(r.sk.restarts, 1, "it restarted on the list");
    assert!(matches!(r.deploy(), Deploy::Done(_)), "{:?}", r.deploy());
    r.not_busy("the whole deploy");
    assert_eq!(r.sk.view.module.as_ref().unwrap().source, MAIN_ST);
    let list = r.sk.view.io_map.clone();
    assert!(
        lines_of(&list)
            .iter()
            .any(|l| l == "in light_switch bool IO di:0"),
        "{list}"
    );
    assert_eq!(
        r.h.bv().state.io_map.as_deref(),
        Some(list.as_str()),
        "the page read the Skipper's new list"
    );
    // The project's own files are as the user left them.
    assert_eq!(r.b.json("/api/projects/first_time/files/io.map")["text"], MAP_IO);
    assert_eq!(
        r.b.json("/api/projects/first_time/files/main.st")["text"],
        MAIN_ST
    );
}

// ---- A: always replayed ----

/// A program with a parameter, and its map: every port has a point, so a
/// deploy to a Skipper adds none.
const WITH_PARAM: &str = "PROGRAM first_time\nVAR_INPUT\n  light_switch : BOOL;\n  speed : INT;\nEND_VAR\nVAR_OUTPUT\n  lamp_on : BOOL;\nEND_VAR\nlamp_on := light_switch AND speed > 3;\nEND_PROGRAM\n";
const PARAM_MAP: &str = "in  light_switch bool sim\nin  speed int sim\nout lamp_on bool sim\n";

fn speed(n: u8) -> String {
    format!("param first_time speed int {n} min=0 max=10\n")
}

/// The box runs `first_time` as it is saved now.
fn run_on_the_box(b: &Bench) {
    let jar = Jar::default();
    let mut w = page(b, &jar, Some(("alice", ALICE)));
    w.projects.open_project("first_time");
    settle(b, &jar, &mut w.projects);
    w.projects.deploy();
    settle(b, &jar, &mut w.projects);
    assert!(
        matches!(w.projects.deploy, Deploy::Done(_)),
        "setup: the box runs it: {:?}",
        w.projects.deploy
    );
}

/// What the box says of the saved project's change.
fn box_wants_a_replay(b: &Bench, jar: &Jar) -> bool {
    let check = PReq::json(
        crate::box_projects::PCall::List,
        "POST",
        "/api/projects/first_time/check".into(),
        &serde_json::json!({}),
    );
    let j: Json = serde_json::from_str(&b.send(jar, &check).body).unwrap();
    assert_eq!(j["ok"], true, "setup: {j}");
    j["approval"]["needs"]["replay"].as_bool().unwrap()
}

/// The box says a project it runs already needs no replay: that is about
/// what the box runs, not the Skipper. The deploy to the Skipper is
/// replayed all the same, before anything is put on it. (A parameter, the
/// other such change, stops a Skipper deploy: G4.)
#[test]
fn a_project_the_box_runs_already_is_replayed_before_the_skipper() {
    let mut r = Rig::on(
        Bench::build(true),
        &recorded(),
        &[("main.st", WITH_PARAM), (helmsman_project::IO_MAP, PARAM_MAP)],
    );
    run_on_the_box(&r.b);
    assert!(
        !box_wants_a_replay(&r.b, &r.jar),
        "setup: the box needs no replay for this"
    );
    // Not from the sheet, which G7 is about.
    r.p().deploy();
    r.steps(80);
    let statuses: Vec<u16> = r.sk.replays.iter().map(|x| x.status).collect();
    assert_eq!(
        statuses,
        [201],
        "one replay; put on the Skipper: {:?}",
        r.sk.writes
    );
    r.only_what_was_replayed("the box runs it already");
    assert!(matches!(r.deploy(), Deploy::Done(_)), "{:?}", r.deploy());
}

/// A plain box deploy is as it was: for that same change it checks and
/// deploys with no replay; a logic change is replayed with no `io_map`
/// and cites it, whatever the answer says of the map.
#[test]
fn a_box_deploy_replays_only_when_the_box_wants_it_and_sends_no_map() {
    let b = Bench::build(true);
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let p = &mut v.projects;
    let five = speed(5);
    make(
        &b,
        &jar,
        p,
        "first_time",
        &[
            ("main.st", WITH_PARAM),
            (helmsman_project::IO_MAP, PARAM_MAP),
            ("project.settings", &five),
        ],
    );
    run_on_the_box(&b);
    let deployed = |p: &mut BoxProjects| -> Vec<(String, Json)> {
        let mut log = Vec::new();
        p.deploy();
        for _ in 0..40 {
            let reqs = p.poll();
            if reqs.is_empty() {
                break;
            }
            for q in reqs {
                assert!(!q.call.on_node(), "a box deploy sends a Skipper nothing: {q:?}");
                if let Some(what) = ["check", "replay", "deploy"]
                    .iter()
                    .find(|w| q.url == format!("/api/projects/first_time/{w}"))
                {
                    let body = serde_json::from_slice(q.body.as_deref().unwrap()).unwrap();
                    log.push(((*what).to_string(), body));
                }
                let mut a = b.send(&jar, &q);
                // As a box that does not say which map it replayed.
                if is_replay(&q) && a.status == 201 {
                    let mut j: Json = serde_json::from_str(&a.body).unwrap();
                    j.as_object_mut().unwrap().remove("io_map_sha256");
                    a.body = j.to_string();
                }
                p.answer(q.call, &a);
            }
        }
        assert!(matches!(p.deploy, Deploy::Done(_)), "{:?}", p.deploy);
        log
    };
    p.open_file("project.settings");
    p.current_mut().unwrap().text = speed(6);
    assert_eq!(
        deployed(p),
        [
            ("check".to_string(), serde_json::json!({})),
            ("deploy".to_string(), serde_json::json!({})),
        ],
        "a parameter: no replay"
    );
    p.open_file("main.st");
    p.current_mut().unwrap().text = WITH_PARAM.replace("speed > 3", "speed > 4");
    let log = deployed(p);
    let steps: Vec<&str> = log.iter().map(|(w, _)| w.as_str()).collect();
    assert_eq!(steps, ["check", "replay", "deploy"], "a logic change");
    assert_eq!(log[1].1, serde_json::json!({}), "no io_map for a box deploy");
    assert!(log[2].1["replay"].as_u64().is_some(), "{log:?}");
}

// ---- B: frozen ----

/// One race: the answer held back while something else happens.
type Hold = (&'static str, fn(&PReq) -> bool);

/// Until the list is saved: the Skipper's own check of the list changes
/// nothing on it, so in the last two it has been asked.
const BEFORE_THE_SAVE: [Hold; 4] = [
    ("during the check", is_check),
    ("during the replay", is_replay),
    ("as the Skipper starts its check", is_map_check),
    ("as the Skipper's check ends", is_map_result),
];

/// The Skipper's save of the new I/O list (`PUT /api/io_map`): carried
/// out at once, the Skipper restarting on the list, its answer held.
fn is_list_save(q: &PReq) -> bool {
    q.call.on_node() && q.method == "PUT" && q.url == "/api/io_map"
}

/// R-2's hold point: the list save is out, its answer not yet handled.
/// Not one of [`BEFORE_THE_SAVE`], whose cases all hold that nothing was
/// sent: here the save has reached the Skipper.
const AT_THE_SAVE: Hold = ("with the list save out", is_list_save);

/// `first_time`'s second text.
fn second() -> String {
    MAIN_ST.replace(":= light_switch", ":= NOT light_switch")
}

/// Nothing was put on the Skipper after the first `before` writes, and
/// those are its check of the list that was replayed.
#[track_caller]
fn nothing_changed_on_it(r: &Rig, before: usize, case: &str) {
    assert_eq!(
        r.sk.writes.len(),
        before,
        "{case}: put on the Skipper after it: {:?}",
        r.sk.writes
    );
    assert!(
        r.sk.writes.iter().all(|(w, _)| matches!(w, Write::Check(_))),
        "{case}: {:?}",
        r.sk.writes
    );
    r.only_what_was_replayed(case);
    assert_eq!(r.sk.view.module.as_ref().unwrap().source, OLD, "{case}");
}

/// Typing in the program or the I/O list before the list is saved:
/// nothing more is sent, and the page says the project changed, on the
/// canvas too. The typing is kept.
#[track_caller]
fn typing_stops_it(hold: Hold, file: &str, typed: &str) {
    let (when, hold) = hold;
    let case = format!("{file} typed in {when}");
    let mut r = Rig::recording();
    r.deploy_until(hold);
    let before = r.sk.writes.len();
    r.p().open_file(file);
    r.p().current_mut().unwrap().text = typed.into();
    r.steps(4);
    r.late(hold);
    nothing_changed_on_it(&r, before, &case);
    r.not_busy(&case);
    let why = r.reason(&case);
    assert!(
        why.to_lowercase().contains("chang"),
        "{case}: says it changed: {why}"
    );
    r.h.wait(0.3);
    let shown = text_in(&r.h, "deploy refused").replace('\n', " ");
    assert!(
        shown.to_lowercase().contains("chang"),
        "{case}: the canvas says it too: {shown:?}"
    );
    assert_eq!(text_of(r.p(), file), typed, "{case}: the typing is kept");
}

#[test]
fn typing_during_the_check_stops_the_deploy_and_says_so() {
    typing_stops_it(BEFORE_THE_SAVE[0], "main.st", &second());
    let more = format!("{MAP_IO}in  spare bool IO ch:DI-01\n");
    typing_stops_it(BEFORE_THE_SAVE[0], helmsman_project::IO_MAP, &more);
}

#[test]
fn typing_during_the_replay_stops_the_deploy_and_says_so() {
    typing_stops_it(BEFORE_THE_SAVE[1], "main.st", &second());
    let more = format!("{MAP_IO}in  spare bool IO ch:DI-01\n");
    typing_stops_it(BEFORE_THE_SAVE[1], helmsman_project::IO_MAP, &more);
}

#[test]
fn typing_while_the_skipper_checks_the_list_saves_nothing_and_says_so() {
    typing_stops_it(BEFORE_THE_SAVE[2], "main.st", &second());
    typing_stops_it(BEFORE_THE_SAVE[3], "main.st", &second());
}

/// Saved and then typed back before the replay's answer: the page holds
/// the text it began with, but the box replayed the other. The save ended
/// the deploy.
#[test]
fn a_change_saved_and_typed_back_never_sends_a_program_the_box_did_not_replay() {
    let case = "saved, then typed back";
    let mut r = Rig::recording();
    r.deploy_until(is_check);
    r.p().open_file("main.st");
    r.p().current_mut().unwrap().text = second();
    r.p().save();
    r.steps(6);
    assert_eq!(
        r.b.json("/api/projects/first_time/files/main.st")["text"],
        second().as_str(),
        "setup: the box has the change"
    );
    r.p().current_mut().unwrap().text = MAIN_ST.into();
    r.steps(1);
    r.late(is_check);
    r.only_what_was_replayed(case);
    r.nothing_sent(case);
    r.not_busy(case);
    assert!(r.reason(case).to_lowercase().contains("chang"), "{case}");
}

/// Typed and typed back, never saved, the text the same at the answer:
/// the edit ended the deploy all the same.
#[test]
fn an_edit_typed_back_still_ends_the_deploy() {
    for (when, hold) in BEFORE_THE_SAVE {
        let case = format!("typed back {when}");
        let mut r = Rig::recording();
        r.deploy_until(hold);
        let before = r.sk.writes.len();
        r.p().open_file("main.st");
        r.p().current_mut().unwrap().text = second();
        r.steps(2);
        r.p().current_mut().unwrap().text = MAIN_ST.into();
        r.steps(2);
        r.late(hold);
        nothing_changed_on_it(&r, before, &case);
        r.not_busy(&case);
        assert!(r.reason(&case).to_lowercase().contains("chang"), "{case}");
    }
}

/// Any file of the project: here the device's profile.
#[test]
fn an_edit_of_any_file_of_the_project_ends_the_deploy() {
    typing_stops_it(
        BEFORE_THE_SAVE[1],
        "moxa-iologik-e1213.device",
        &format!("{PROFILE}# typed\n"),
    );
}

/// An edit while the deploy's own save is out. That save is the deploy's
/// and ends nothing; the typing after it does.
#[test]
fn typing_during_the_deploys_own_save_ends_it() {
    fn is_save(q: &PReq) -> bool {
        q.method == "PUT" && q.url == "/api/projects/first_time/files/main.st"
    }
    for typed in [None, Some(MAIN_ST.replace("light_switch;", "FALSE;"))] {
        let case = format!("typed during its own save: {typed:?}");
        let mut r = Rig::recording();
        r.p().open_file("main.st");
        r.p().current_mut().unwrap().text = second();
        r.p().deploy();
        r.hold_next(is_save);
        if let Some(t) = &typed {
            r.p().current_mut().unwrap().text.clone_from(t);
            r.steps(2);
        }
        r.late(is_save);
        r.steps(60);
        r.not_busy(&case);
        if typed.is_some() {
            r.nothing_sent(&case);
            assert!(r.reason(&case).to_lowercase().contains("chang"), "{case}");
        } else {
            r.only_what_was_replayed(&case);
            assert!(matches!(r.deploy(), Deploy::Done(_)), "{case}: {:?}", r.deploy());
        }
    }
}

fn is_others_file(q: &PReq) -> bool {
    q.method == "GET" && q.url.starts_with("/api/projects/other/files/")
}

/// A deploy left behind says why and leaves the page free at once, its
/// slow answer still out.
#[track_caller]
fn left(r: &mut Rig, case: &str) {
    r.steps(4);
    r.not_busy(&format!("{case}, its answer still out"));
    r.reason(case);
}

/// Another project opened while the deploy is out, its files read or not:
/// nothing more goes to the Skipper, the other project's program least of
/// all.
#[track_caller]
fn another_project_sends_nothing(hold: Hold, loaded: bool) {
    let (when, hold) = hold;
    let case = format!("another project {when}, its files read: {loaded}");
    let mut r = Rig::recording();
    r.deploy_until(hold);
    let before = r.sk.writes.len();
    if !loaded {
        r.sk.hold = Some(is_others_file);
    }
    r.p().open_project("other");
    r.steps(4);
    let o = r.p().open.as_ref().expect("other is open");
    assert_eq!(o.name, "other", "setup: {case}");
    let read = o.bufs.get("main.st").is_some_and(|f| f.loaded);
    assert_eq!(read, loaded, "setup: {case}");
    r.late(hold);
    nothing_changed_on_it(&r, before, &case);
    r.not_busy(&case);
    r.reason(&case);
    if !loaded {
        r.sk.hold = None;
        while r.sk.late.iter().any(|(q, _)| is_others_file(q)) {
            r.late(is_others_file);
        }
        assert!(
            text_of(r.p(), "main.st").contains(OTHERS_MARK),
            "setup: {case}: read now"
        );
        nothing_changed_on_it(&r, before, &format!("{case}, read since"));
        r.not_busy(&case);
    }
}

#[test]
fn another_project_during_the_check_sends_nothing() {
    another_project_sends_nothing(BEFORE_THE_SAVE[0], true);
    another_project_sends_nothing(BEFORE_THE_SAVE[0], false);
}

#[test]
fn another_project_whose_files_are_read_during_the_replay_sends_nothing() {
    another_project_sends_nothing(BEFORE_THE_SAVE[1], true);
}

#[test]
fn another_project_whose_files_are_not_read_during_the_replay_sends_nothing() {
    another_project_sends_nothing(BEFORE_THE_SAVE[1], false);
}

#[test]
fn another_project_while_the_skipper_checks_the_list_saves_nothing() {
    another_project_sends_nothing(BEFORE_THE_SAVE[2], true);
    another_project_sends_nothing(BEFORE_THE_SAVE[3], true);
}

/// The page is free at once when another project opens, not when the slow
/// answer comes, which may be never.
#[test]
fn another_project_frees_the_page_with_the_answer_still_out() {
    for (when, hold) in BEFORE_THE_SAVE {
        let mut r = Rig::recording();
        r.deploy_until(hold);
        r.p().open_project("other");
        left(&mut r, &format!("another project {when}"));
    }
}

/// Another person signing in starts the page over: nothing is sent, and
/// the page is free at once.
#[test]
fn starting_over_ends_the_deploy_and_sends_nothing() {
    for (when, hold) in BEFORE_THE_SAVE {
        let case = format!("start over {when}");
        let mut r = Rig::recording();
        r.deploy_until(hold);
        let before = r.sk.writes.len();
        r.p().start_over();
        left(&mut r, &case);
        r.late(hold);
        nothing_changed_on_it(&r, before, &case);
        r.not_busy(&case);
    }
}

/// Another project opened and the first one again before the answer: it is
/// open with the same text, and its deploy is still over.
#[test]
fn going_to_another_project_and_back_does_not_bring_the_deploy_back() {
    for (when, hold) in BEFORE_THE_SAVE {
        let case = format!("there and back {when}");
        let mut r = Rig::recording();
        r.deploy_until(hold);
        let before = r.sk.writes.len();
        r.p().open_project("other");
        r.steps(4);
        r.p().open_project("first_time");
        r.steps(6);
        assert_eq!(text_of(r.p(), "main.st"), MAIN_ST, "setup: {case}");
        r.late(hold);
        nothing_changed_on_it(&r, before, &case);
        r.not_busy(&case);
    }
}

// ---- R-2 (review of the salvage, round 3): the list save is out ----

/// How a deploy whose list save is out ends.
#[derive(Clone, Copy, Debug)]
enum Ending {
    Typing,
    AnotherProject,
    StartOver,
    /// The page's own read of the Skipper's list sees the new list.
    ListRead,
}

/// What becomes of the held save's answer.
#[derive(Clone, Copy, Debug)]
enum Fate {
    Ok,
    Error,
    Never,
}

/// Whatever the page says of this deploy once its list save was sent:
/// never that nothing was sent or changed; it speaks of the list, and
/// (unless the Skipper said the save failed) that the Skipper may have
/// restarted on it, its program stopped. A deploy still under way, or
/// done, says nothing yet.
#[track_caller]
fn says_the_save_went(r: &mut Rig, case: &str, fate: Option<Fate>) {
    if r.deploy().busy() || matches!(r.deploy(), Deploy::Done(_)) {
        return;
    }
    let why = r.reason(case);
    let low = why.to_lowercase();
    for never in [
        "nothing was sent",
        "nothing was changed",
        "sent nothing",
        "nothing is sent",
    ] {
        assert!(!low.contains(never), "{case}: the list save was sent: {why}");
    }
    assert!(low.contains("list"), "{case}: speaks of the I/O list: {why}");
    if !matches!(fate, Some(Fate::Error)) {
        assert!(
            low.contains("restart") && low.contains("stopped"),
            "{case}: the Skipper may have restarted on it, stopped: {why}"
        );
    }
}

/// A deploy whose list save is out, ended `ending`, its save answered
/// `fate`. What goes on the Skipper is only what was replayed, and no
/// word the page says claims nothing was sent.
fn a_save_out_is_never_called_nothing_sent(ending: Ending) {
    let (when, hold) = AT_THE_SAVE;
    for fate in [Fate::Ok, Fate::Error, Fate::Never] {
        let case = format!("{ending:?} {when}, the save's answer {fate:?}");
        let mut r = Rig::recording();
        r.deploy_until(hold);
        assert!(
            r.sk.writes.iter().any(|(w, _)| matches!(w, Write::Save(_))),
            "setup: {case}: the save reached the Skipper"
        );
        match ending {
            Ending::Typing => {
                r.p().open_file("main.st");
                r.p().current_mut().unwrap().text = second();
                r.steps(4);
            }
            Ending::AnotherProject => {
                r.p().open_project("other");
                r.steps(4);
            }
            Ending::StartOver => {
                r.p().start_over();
                r.steps(4);
            }
            Ending::ListRead => {
                let saved = r.sk.view.io_map.clone();
                r.sk.cut_stream = true;
                for _ in 0..60 {
                    r.steps(1);
                    if r.h.bv().state.io_map.as_deref() == Some(saved.as_str()) {
                        break;
                    }
                }
                assert_eq!(
                    r.h.bv().state.io_map.as_deref(),
                    Some(saved.as_str()),
                    "setup: {case}: the page read the new list"
                );
            }
        }
        says_the_save_went(&mut r, &format!("{case}, as it ends"), None);
        match fate {
            Fate::Ok => r.late(hold),
            Fate::Error => {
                let at = r.sk.late.iter().position(|(q, _)| hold(q)).expect("setup: held");
                r.sk.late[at].1.status = 500;
                r.sk.late[at].1.body = r#"{"error":"the map could not be written"}"#.into();
                r.late(hold);
            }
            Fate::Never => {
                r.sk.late.retain(|(q, _)| !hold(q));
                r.steps(60);
            }
        }
        r.only_what_was_replayed(&case);
        says_the_save_went(&mut r, &case, Some(fate));
    }
}

#[test]
fn typing_with_the_list_save_out_never_says_nothing_was_sent() {
    a_save_out_is_never_called_nothing_sent(Ending::Typing);
}

#[test]
fn another_project_with_the_list_save_out_never_says_nothing_was_sent() {
    a_save_out_is_never_called_nothing_sent(Ending::AnotherProject);
}

#[test]
fn starting_over_with_the_list_save_out_never_says_nothing_was_sent() {
    a_save_out_is_never_called_nothing_sent(Ending::StartOver);
}

#[test]
fn the_pages_read_of_the_new_list_with_the_save_out_never_says_nothing_was_sent() {
    a_save_out_is_never_called_nothing_sent(Ending::ListRead);
}

/// Two deploys, each ended by typing with its list save out, both saves
/// held: the first deploy's, then the second's.
fn two_saves_out() -> Rig {
    let mut r = Rig::recording();
    r.deploy_until(is_list_save);
    r.p().open_file("main.st");
    r.p().current_mut().unwrap().text = second();
    r.steps(4);
    assert!(
        !r.deploy().busy(),
        "setup: the first deploy ended: {:?}",
        r.deploy()
    );
    // The Skipper back on the first list; the second deploy has another:
    // the switch renamed, in the list and the program alike.
    r.steps(30);
    r.p().open_file(helmsman_project::IO_MAP);
    r.p().current_mut().unwrap().text = MAP_IO.replace("light_switch", "switch_one");
    r.p().open_file("main.st");
    r.p().current_mut().unwrap().text = MAIN_ST.replace("light_switch", "switch_one");
    r.steps(4);
    r.sk.writes.clear();
    r.deploy_until(is_list_save);
    assert_eq!(
        r.sk.late.iter().filter(|(q, _)| is_list_save(q)).count(),
        2,
        "setup: both saves are held"
    );
    r.p().current_mut().unwrap().text = MAIN_ST.into();
    r.steps(4);
    assert!(
        !r.deploy().busy(),
        "setup: the second deploy ended: {:?}",
        r.deploy()
    );
    r
}

/// The held save `nth` (0 the first deploy's, 1 the second's) answered
/// 500, the firmware's refusal to write the list.
fn refuse_save(r: &mut Rig, nth: usize) {
    let at: Vec<usize> =
        r.sk.late
            .iter()
            .enumerate()
            .filter(|(_, (q, _))| is_list_save(q))
            .map(|(i, _)| i)
            .collect();
    let at = at[nth];
    r.sk.late[at].1.status = 500;
    r.sk.late[at].1.body = r#"{"error":"the map could not be written"}"#.into();
    // Answered before any other held save.
    let held = r.sk.late.remove(at);
    r.sk.late.insert(0, held);
    r.late(is_list_save);
}

/// The first deploy's save answer comes last, an error: it speaks for the
/// first deploy only, never for the second, whose own save is still
/// unanswered.
#[test]
fn an_earlier_deploys_late_save_answer_never_speaks_for_a_later_one() {
    let mut r = two_saves_out();
    let case = "the second deploy, ended with its save out";
    refuse_save(&mut r, 0);
    let why = r.reason(case);
    assert!(
        !why.to_lowercase().contains("did not save"),
        "{case}: the first deploy's answer speaks for it: {why}"
    );
    says_the_save_went(&mut r, case, None);
}

/// The second deploy's own save is answered first, a refusal: that answer
/// is the second deploy's, and its message says the Skipper did not save
/// the list, though the first deploy's save is still unanswered.
#[test]
fn a_later_deploys_save_refusal_answered_first_speaks_for_it() {
    let mut r = two_saves_out();
    let case = "the second deploy's save refused before the first's answer";
    refuse_save(&mut r, 1);
    let why = r.reason(case);
    assert!(
        why.to_lowercase().contains("did not save"),
        "{case}: its own refusal: {why}"
    );
    says_the_save_went(&mut r, case, Some(Fate::Error));
}

// ---- Round 4 (the reviewer's round 2 on the save-out endings) ----

/// The Skipper's list read after a save-out ending (the deploy's own
/// re-reads are over by then).
fn is_list_read(q: &PReq) -> bool {
    q.call.on_node() && q.method == "GET" && q.url == "/api/io_map"
}

/// A recording deploy ended by typing with its list save out, the save's
/// answer held; with `hold_read`, the list read that follows is held too.
fn ended_with_the_save_out(hold_read: bool) -> Rig {
    let mut r = Rig::recording();
    r.deploy_until(is_list_save);
    if hold_read {
        r.sk.hold = Some(is_list_read);
    }
    r.p().open_file("main.st");
    r.p().current_mut().unwrap().text = second();
    r.steps(4);
    assert!(!r.deploy().busy(), "setup: it ended: {:?}", r.deploy());
    r
}

/// The held answer `pick` picks, given `status` and `body` in its place.
fn answer_held_as(r: &mut Rig, pick: fn(&PReq) -> bool, status: u16, body: &str) {
    let at =
        r.sk.late
            .iter()
            .position(|(q, _)| pick(q))
            .expect("setup: the answer is held");
    r.sk.late[at].1.status = status;
    r.sk.late[at].1.body = body.into();
    r.late(pick);
}

/// N1. The save's late answer is no refusal when it is no answer at all
/// (status 0) or the router's 504 "did not finish ... in time; it may
/// still happen": the list was saved, or still may be. The page says the
/// Skipper did not say whether it saved, never that it did not save; a
/// wait that ran out says so. The read that follows decides, and when
/// that read fails too, the text claims neither.
#[test]
fn a_late_save_answer_that_is_no_refusal_never_says_it_did_not_save() {
    let not_finished = String::from_utf8(helmsman_nodecore::router::not_finished("list save").body).unwrap();
    for (what, status, body) in [("no answer", 0, String::new()), ("504", 504, not_finished)] {
        for read_fails in [false, true] {
            let case = format!("{what}, the read after it fails: {read_fails}");
            let mut r = ended_with_the_save_out(read_fails);
            answer_held_as(&mut r, is_list_save, status, &body);
            if read_fails {
                answer_held_as(&mut r, is_list_read, 500, r#"{"error":"internal error"}"#);
            }
            let why = r.reason(&case);
            let low = why.to_lowercase();
            assert!(!low.contains("did not save"), "{case}: {why}");
            assert!(
                low.contains("did not say whether"),
                "{case}: says it did not say: {why}"
            );
            if read_fails {
                assert!(!low.contains("saved the new"), "{case}: claims neither: {why}");
            }
            if status == 0 {
                assert!(
                    low.contains("timed out") || low.contains("no answer") || low.contains("did not answer"),
                    "{case}: says no answer came: {why}"
                );
            }
        }
    }
}

/// The read that follows a save-out ending gets no answer. The page is
/// a Skipper's: what it says names the Skipper, never "the box".
#[test]
fn a_failed_read_after_a_save_out_ending_speaks_of_the_skipper() {
    let mut r = ended_with_the_save_out(true);
    r.late(is_list_save);
    answer_held_as(&mut r, is_list_read, 0, "");
    let case = "no answer to the read";
    let why = r.reason(case);
    assert!(why.contains("could not be read"), "{case}: {why}");
    assert!(
        !why.to_lowercase().contains("the box"),
        "{case}: the Skipper's page: {why}"
    );
}

/// N1, the other side: a definite refusal of the save (409 until the
/// check passed, 422 a bad line) says it did not save.
#[test]
fn a_late_save_refusal_says_it_did_not_save() {
    for (status, body) in [
        (409, r#"{"error":"the list was not checked"}"#),
        (422, r#"{"error":"line 2: no such device"}"#),
    ] {
        let case = format!("{status}");
        let mut r = ended_with_the_save_out(false);
        answer_held_as(&mut r, is_list_save, status, body);
        let why = r.reason(&case);
        assert!(why.to_lowercase().contains("did not save"), "{case}: {why}");
    }
}

/// The firmware's own words for a list it wrote but could not confirm,
/// read from its source: a rewording there fails here.
fn list_landed() -> String {
    let src = include_str!("../../../helmsman-node-p4/src/server.rs");
    let (_, rest) = src
        .split_once("const LIST_LANDED: &str = \"")
        .expect("the firmware's LIST_LANDED");
    let (words, _) = rest.split_once("\";").unwrap();
    serde_json::json!({ "error": words }).to_string()
}

/// A list the Skipper wrote but could not confirm is there: the page never
/// says it was not saved, says the program is stopped, and says to restart
/// the Skipper before the next deploy, which would put the old list back.
#[track_caller]
fn says_restart_first(why: &str, case: &str) {
    let low = why.to_lowercase();
    assert!(!low.contains("not save"), "{case}: {why}");
    assert!(low.contains("saved the new i/o list"), "{case}: {why}");
    assert!(low.contains("program is stopped"), "{case}: {why}");
    let restart = low
        .find("power off and on")
        .unwrap_or_else(|| panic!("{case}: how to restart it: {why}"));
    let again = low.find("deploy again").expect("what to do next");
    assert!(restart < again, "{case}: the restart comes first: {why}");
    assert_eq!(low.matches("deploy again").count(), 1, "{case}: {why}");
}

#[test]
fn a_list_saved_but_not_confirmed_says_to_restart_the_skipper_first() {
    // The deploy is still waiting for the save's answer.
    let mut r = Rig::recording();
    r.deploy_until(is_list_save);
    r.sk.view.io_map = recorded();
    answer_held_as(&mut r, is_list_save, 500, &list_landed());
    let why = r.reason("waiting");
    says_restart_first(&why, "waiting");
    r.not_busy("waiting");
    assert!(
        !r.sk
            .writes
            .iter()
            .any(|(w, _)| matches!(w, Write::Program { .. })),
        "no program follows it: {:?}",
        r.sk.writes
    );

    // The deploy ended before the answer came.
    let mut r = ended_with_the_save_out(true);
    answer_held_as(&mut r, is_list_save, 500, &list_landed());
    says_restart_first(&r.reason("ended"), "ended");

    // Read back with the new list, it has restarted: nothing to power off.
    r.sk.hold = None;
    r.late(is_list_read);
    let why = r.reason("restarted since");
    assert!(why.contains("has the new I/O list now"), "{why}");
    assert!(!why.contains("power off"), "{why}");
}

/// N2. With the save out, the page's own read of the Skipper's list comes
/// back with exactly the list this deploy sent, before the save's answer
/// is handled: the save landed. The deploy goes on and sends the program
/// it replayed with that list (the frozen rule: once the Skipper has the
/// list, the program replayed with it goes), whether the save's answer
/// then comes or is lost.
#[test]
fn the_skippers_list_read_as_the_one_sent_counts_as_the_save_landed() {
    for answered in [true, false] {
        let case = format!("the save's answer comes later: {answered}");
        let mut r = Rig::recording();
        r.deploy_until(is_list_save);
        let saved = r.sk.view.io_map.clone();
        r.sk.cut_stream = true;
        for _ in 0..60 {
            r.steps(1);
            if r.h.bv().state.io_map.as_deref() == Some(saved.as_str()) {
                break;
            }
        }
        assert_eq!(
            r.h.bv().state.io_map.as_deref(),
            Some(saved.as_str()),
            "setup: {case}: the page read the list it sent"
        );
        if answered {
            r.late(is_list_save);
        } else {
            r.sk.late.retain(|(q, _)| !is_list_save(q));
        }
        r.steps(60);
        assert!(matches!(r.deploy(), Deploy::Done(_)), "{case}: {:?}", r.deploy());
        the_pair_is_whole(&mut r, &case);
    }
}

/// N3. The read after a save-out ending answered 401: the text says the
/// list could not be read and asks for the Skipper's token, as any 401
/// from the Skipper does; it never stays "reading ... again".
#[test]
fn a_401_to_the_read_after_a_save_out_ending_asks_for_the_token() {
    let mut r = ended_with_the_save_out(true);
    r.late(is_list_save);
    answer_held_as(&mut r, is_list_read, 401, r#"{"error":"a token is needed"}"#);
    let case = "a 401 to the read";
    let why = r.reason(case);
    let low = why.to_lowercase();
    assert!(
        !low.contains("reading the skipper's i/o list again"),
        "{case}: {why}"
    );
    assert!(low.contains("could not be read"), "{case}: {why}");
    assert!(
        low.contains("token") && low.contains("sign in (top right)"),
        "{case}: asks for the token: {why}"
    );
}

/// N5. After a save-out ending, the module editor deploys a program and
/// it is done. The ended deploy's late answers (the save's, the read's)
/// never replace that newer message.
#[test]
fn a_late_answer_of_an_ended_deploy_never_replaces_a_newer_message() {
    let mut r = ended_with_the_save_out(true);
    // The Skipper back from its restart.
    r.steps(20);
    r.sk.hold = None;
    let source = r.sk.view.module.as_ref().unwrap().source.clone();
    r.p().track_module("first_time", &source);
    r.p().module.as_mut().unwrap().text = source.replace("enable := 0;", "enable := 1;");
    r.p().deploy_module();
    r.steps(10);
    let Deploy::Done(done) = r.deploy().clone() else {
        panic!("setup: the module deploy is done: {:?}", r.deploy())
    };
    r.late(is_list_save);
    assert_eq!(r.deploy(), &Deploy::Done(done.clone()), "the save's late answer");
    r.late(is_list_read);
    assert_eq!(r.deploy(), &Deploy::Done(done), "the read's late answer");
}

/// On until the new list is saved on the Skipper, which is restarting.
fn until_saved(r: &mut Rig) {
    for _ in 0..60 {
        r.steps(1);
        if r.sk.back_at.is_some() {
            return;
        }
    }
    panic!(
        "setup: the list was never saved: {:?} {:?}",
        r.deploy(),
        r.sk.writes
    );
}

/// The program replayed with the saved list reached the Skipper.
#[track_caller]
fn the_pair_is_whole(r: &mut Rig, case: &str) {
    r.only_what_was_replayed(case);
    assert_eq!(r.sk.restarts, 1, "setup: {case}");
    assert_eq!(
        r.sk.view.module.as_ref().unwrap().source,
        r.sk.replays.last().unwrap().main,
        "{case}: the new list is left with the old program ({:?})",
        r.deploy()
    );
    r.not_busy(case);
}

/// After the save the Skipper has its old program on the new list, stopped.
/// Whatever the page does then, the program replayed with that list goes,
/// and nothing else.
#[track_caller]
fn still_goes(what: &str, act: fn(&mut Rig)) {
    let case = format!("{what} once the list is saved");
    let mut r = Rig::recording();
    r.press_deploy();
    until_saved(&mut r);
    act(&mut r);
    r.steps(80);
    the_pair_is_whole(&mut r, &case);
}

#[test]
fn typing_once_the_list_is_saved_still_sends_the_replayed_program() {
    still_goes("typing", |r| {
        r.p().open_file("main.st");
        r.p().current_mut().unwrap().text = second();
    });
}

#[test]
fn another_project_once_the_list_is_saved_still_sends_the_replayed_program() {
    still_goes("another project", |r| r.p().open_project("other"));
}

#[test]
fn starting_over_once_the_list_is_saved_still_sends_the_replayed_program() {
    still_goes("start over", |r| r.p().start_over());
}

// ---- B: a Describe change meanwhile ----

/// The project of the Describe races: `LAMP`, whose ports the Skipper's
/// drive has, and a point on an E1213 the Skipper does not have.
const DESCRIBED_MAP: &str = "device IO device:moxa-iologik-e1213 192.168.33.60\nin  part bool IO ch:DI-00\n";

/// That project open, with "invert the lamp" answered and held.
fn described() -> Rig {
    use crate::instruct_tests::{LAMP, st};
    let mut r = Rig::new(
        SKIPPER_LIST,
        &[
            ("main.st", LAMP),
            (helmsman_project::IO_MAP, DESCRIBED_MAP),
            ("moxa-iologik-e1213.device", PROFILE),
        ],
    );
    r.h.app.chrome.dock(crate::editor::Pane::Claude, true);
    r.h.wait(0.2);
    if r.h.app.chrome.rect("agent instruction").is_none() {
        r.h.press("tab claude");
    }
    r.h.bv().instruct.draft = "invert the lamp".into();
    r.h.press("agent send");
    r.steps(4);
    let inverted = LAMP.replace("lamp := start;", "lamp := NOT start;");
    for _ in 0..3 {
        let n = r.h.bv().chat_sent.len();
        box_answer(&mut r.h, &st(&inverted));
        r.steps(6);
        if !r.h.bv().instruct.busy() || r.h.bv().chat_sent.len() == n {
            break;
        }
    }
    assert!(
        r.h.bv().instruct.pending.is_some(),
        "setup: held: {:?}",
        r.h.bv().instruct.outcome
    );
    r.h.app.chrome.show_code();
    r.h.wait(0.3);
    r
}

/// Apply. With `fails`, its placeholder pass meets a point the Skipper
/// cannot have (typed in io.map, unsaved, and typed back after).
fn apply(r: &mut Rig, fails: bool) {
    if fails {
        r.p().open_file(helmsman_project::IO_MAP);
        r.p().current_mut().unwrap().text = format!("{DESCRIBED_MAP}in  bad bool IO ch:DI-99\n");
        assert!(
            r.p().for_skipper().is_some_and(|m| !m.refused.is_empty()),
            "setup: the placeholder pass will fail"
        );
        r.p().open_file("main.st");
    }
    // A deploy is under way, so the green arrow cannot apply and deploy:
    // the Apply tick shows and applies (dev 7b50970d, Nick 2026-12-04).
    apply_by_tick_on_box(r.h.bv());
    if fails {
        r.p().open_file(helmsman_project::IO_MAP);
        r.p().current_mut().unwrap().text = DESCRIBED_MAP.into();
        r.p().open_file("main.st");
    }
    r.steps(4);
    assert!(text_of(r.p(), "main.st").contains("NOT start"), "setup: applied");
}

/// A Describe change applied during the check or the replay changes the
/// project: nothing is sent.
///
/// With `fails`, the line that makes the placeholder pass fail is itself
/// typed into io.map while the deploy waits, and that edit stops the
/// deploy at once, saying the project changed (the feature: any edit of
/// the open project stops it). No deploy is then under way, so the green
/// arrow applies and deploys: that deploy is refused, naming the point
/// and the channel the unit lacks. The line typed back, the first
/// deploy's late answer comes: still nothing is sent.
#[track_caller]
fn an_apply_sends_nothing(fails: bool) {
    for (when, hold) in &BEFORE_THE_SAVE[..2] {
        let case = format!("applied {when}, its placeholder pass fails: {fails}");
        let mut r = described();
        r.deploy_until(*hold);
        if fails {
            r.p().open_file(helmsman_project::IO_MAP);
            r.p().current_mut().unwrap().text = format!("{DESCRIBED_MAP}in  bad bool IO ch:DI-99\n");
            r.p().open_file("main.st");
            r.steps(1);
            r.nothing_sent(&case);
            r.not_busy(&case);
            let why = r.reason(&case);
            assert!(
                why.to_lowercase().contains("chang"),
                "{case}: the edit stops it: {why}"
            );
            // The edit saves the desk (the open tab moved); that save is
            // answered before the held change is applied.
            for _ in 0..20 {
                if !r.h.bv().psent.iter().any(|q| q.method == "PUT") {
                    break;
                }
                r.steps(1);
            }
            r.nothing_sent(&case);
            apply_on_box(r.h.bv());
            r.steps(4);
            r.nothing_sent(&case);
            let why = r.reason(&case);
            assert!(
                why.contains("bad") && why.contains("DI-99"),
                "{case}: the arrow's deploy is refused by name: {why}"
            );
            r.p().open_file(helmsman_project::IO_MAP);
            r.p().current_mut().unwrap().text = DESCRIBED_MAP.into();
            r.p().open_file("main.st");
            r.late(*hold);
            r.nothing_sent(&case);
            r.not_busy(&case);
            continue;
        }
        apply(&mut r, false);
        r.late(*hold);
        r.nothing_sent(&case);
        r.not_busy(&case);
        let why = r.reason(&case);
        assert!(why.to_lowercase().contains("chang"), "{case}: {why}");
    }
}

#[test]
fn a_describe_change_applied_during_the_check_or_the_replay_sends_nothing() {
    an_apply_sends_nothing(false);
}

#[test]
fn a_describe_change_whose_placeholder_pass_fails_meanwhile_sends_nothing() {
    an_apply_sends_nothing(true);
}

/// Applied once the list is saved, it neither changes nor clears what the
/// deploy sends, whether or not its placeholder pass works.
#[test]
fn a_describe_change_applied_once_the_list_is_saved_changes_nothing_sent() {
    for fails in [false, true] {
        let case = format!("applied once the list is saved, its placeholder pass fails: {fails}");
        let mut r = described();
        r.press_deploy();
        until_saved(&mut r);
        apply(&mut r, fails);
        r.steps(80);
        the_pair_is_whole(&mut r, &case);
        assert!(
            !r.sk.view.module.as_ref().unwrap().source.contains("NOT start"),
            "{case}: the change is not on the Skipper"
        );
    }
}

// ---- B: the Skipper's list, and late answers ----

/// The Skipper's list changed behind the page, which reads it meanwhile:
/// what was replayed is no longer what would run. Refused, saying so.
#[test]
fn a_skipper_whose_list_changed_meanwhile_is_sent_nothing() {
    let changed = recorded().replace("in  moving   bool drive in:0.1\n", "");
    assert_ne!(changed, recorded(), "setup");
    for (when, hold) in BEFORE_THE_SAVE {
        let case = format!("the list changed {when}");
        let mut r = Rig::recording();
        r.deploy_until(hold);
        let before = r.sk.writes.len();
        r.sk.view.io_map.clone_from(&changed);
        r.sk.cut_stream = true;
        for _ in 0..60 {
            r.steps(1);
            if r.h.bv().state.io_map.as_deref() == Some(changed.as_str()) {
                break;
            }
        }
        assert_eq!(
            r.h.bv().state.io_map.as_deref(),
            Some(changed.as_str()),
            "setup: {case}: the page read the new list"
        );
        r.late(hold);
        nothing_changed_on_it(&r, before, &case);
        assert_eq!(r.sk.view.io_map, changed, "{case}: its list is as it was changed");
        r.not_busy(&case);
        let why = r.reason(&case);
        assert!(
            why.contains("Skipper") && why.to_lowercase().contains("chang"),
            "{case}: says the Skipper's list changed: {why}"
        );
    }
}

/// A deploy whose `hold` answer is out, ended by another project; then
/// `first_time` again with its [`second`] text, deployed until its own
/// `hold` answer is out. The first deploy's comes: the second neither
/// moves nor ends. Then its own comes, and it goes with what it replayed.
#[track_caller]
fn an_earlier_deploys_answer_drives_nothing(hold: Hold) {
    let (when, hold) = hold;
    let case = format!("an earlier deploy's answer from {when}");
    let mut r = Rig::recording();
    r.deploy_until(hold);
    r.p().open_project("other");
    r.steps(4);
    r.p().open_project("first_time");
    r.steps(6);
    r.not_busy(&format!("{case}: the first deploy ended"));
    r.sk.writes.clear();
    r.p().open_file("main.st");
    r.p().current_mut().unwrap().text = second();
    r.steps(2);
    r.deploy_until(hold);
    the_late_one_drives_nothing(&mut r, hold, &case);
}

/// Two answers `hold` picks are out, the first an earlier run's.
#[track_caller]
fn the_late_one_drives_nothing(r: &mut Rig, hold: fn(&PReq) -> bool, case: &str) {
    let (stage, writes, replays) = (r.deploy().clone(), r.sk.writes.len(), r.sk.replays.len());
    assert!(stage.busy(), "setup: {case}: {stage:?}");
    answer_late(&mut r.sk, &mut r.h, hold);
    r.steps(3);
    assert_eq!(
        (r.deploy(), r.sk.writes.len(), r.sk.replays.len()),
        (&stage, writes, replays),
        "{case}: it moved the later deploy: {:?}",
        r.sk.writes
    );
    r.late(hold);
    r.steps(60);
    r.only_what_was_replayed(case);
    assert!(matches!(r.deploy(), Deploy::Done(_)), "{case}: {:?}", r.deploy());
    assert_eq!(
        r.sk.view.module.as_ref().unwrap().source,
        second(),
        "{case}: the later deploy's program runs"
    );
}

#[test]
fn a_late_check_of_an_earlier_deploy_never_drives_a_later_one() {
    an_earlier_deploys_answer_drives_nothing(BEFORE_THE_SAVE[0]);
}

#[test]
fn a_late_replay_of_an_earlier_deploy_never_drives_a_later_one() {
    an_earlier_deploys_answer_drives_nothing(BEFORE_THE_SAVE[1]);
}

#[test]
fn a_late_answer_of_the_skipper_to_an_earlier_deploy_never_drives_a_later_one() {
    an_earlier_deploys_answer_drives_nothing(BEFORE_THE_SAVE[2]);
    an_earlier_deploys_answer_drives_nothing(BEFORE_THE_SAVE[3]);
}

/// The sheet's own replay, of a text typed over since, answered while the
/// deploy waits for its own.
#[test]
fn a_late_replay_of_a_cancelled_sheet_never_drives_a_deploy() {
    let mut r = Rig::recording();
    r.h.press("code deploy");
    r.hold_next(is_replay);
    r.h.frame(vec![]);
    r.h.press("deploy sheet cancel");
    r.steps(4);
    r.not_busy("the sheet cancelled, its replay still out");
    r.p().open_file("main.st");
    r.p().current_mut().unwrap().text = second();
    r.steps(2);
    r.deploy_until(is_replay);
    the_late_one_drives_nothing(&mut r, is_replay, "the cancelled sheet's replay");
}

/// Delivered whatever the page does: an earlier deploy (or sheet) ends as
/// usual, a copy of its `pick` answer is kept, and that copy is given to
/// its own call again while the next deploy, of another program and list,
/// waits for its own. The page sees that call's answer come late. Nothing
/// may move until the later deploy's own answer comes.
#[track_caller]
fn the_copy_drives_nothing(pick: fn(&PReq) -> bool, from_the_sheet: bool, case: &str) {
    let mut r = Rig::recording();
    if from_the_sheet {
        r.sk.copy = Some(pick);
        r.h.press("code deploy");
        r.steps(12);
        r.h.frame(vec![]);
        r.h.press("deploy sheet cancel");
        r.steps(4);
    } else {
        r.press_deploy();
        r.sk.copy = Some(pick);
        r.steps(80);
        assert!(
            matches!(r.deploy(), Deploy::Done(_)),
            "setup: {case}: the first deploy ended as usual: {:?}",
            r.deploy()
        );
    }
    r.sk.copy = None;
    assert!(!r.sk.copies.is_empty(), "setup: {case}: its answer is kept");
    assert!(!r.deploy().busy(), "setup: {case}: {:?}", r.deploy());
    r.sk.writes.clear();
    // Another program and another list, saved, so the edits are no part
    // of the later deploy. The list differs by the E1213's name in the
    // project, which the Skipper is sent (contract C); a new point on a
    // channel the Skipper lists none for would be left out (W5), so it
    // would not make another list.
    for (file, text) in [
        (helmsman_project::IO_MAP, MAP_IO.replace(" IO ", " spare ")),
        ("main.st", second()),
    ] {
        r.p().open_file(file);
        r.p().current_mut().unwrap().text = text;
    }
    r.p().save();
    r.steps(8);
    assert!(!r.p().dirty(), "setup: {case}: saved");
    r.deploy_until(pick);
    let now = |r: &Rig| {
        (
            r.deploy().clone(),
            r.sk.writes.clone(),
            r.sk.replays.len(),
            r.sk.late.len(),
            // Reading how a check went is a step of the deploy too: the
            // late start of one check is not this one's.
            r.sk.calls.iter().filter(|q| is_map_result(q)).count(),
        )
    };
    let before = now(&r);
    assert!(before.0.busy(), "setup: {case}: the later one waits");
    answer_again(&mut r.sk, &mut r.h);
    r.steps(3);
    assert_eq!(now(&r), before, "{case}: the late answer moved the later deploy");
    r.late(pick);
    r.steps(60);
    r.only_what_was_replayed(case);
    assert!(matches!(r.deploy(), Deploy::Done(_)), "{case}: {:?}", r.deploy());
    assert_eq!(r.sk.view.module.as_ref().unwrap().source, second(), "{case}");
    assert!(
        lines_of(&r.sk.view.io_map)
            .iter()
            .any(|l| l.starts_with("device spare ")),
        "{case}: the later list is the Skipper's: {}",
        r.sk.view.io_map
    );
}

#[test]
fn a_copy_of_an_earlier_deploys_check_drives_nothing() {
    the_copy_drives_nothing(is_check, false, "its check");
}

#[test]
fn a_copy_of_an_earlier_deploys_replay_drives_nothing() {
    the_copy_drives_nothing(is_replay, false, "its replay");
}

#[test]
fn a_copy_of_the_skippers_answer_to_an_earlier_map_check_drives_nothing() {
    the_copy_drives_nothing(is_map_check, false, "its map check's start");
}

#[test]
fn a_copy_of_the_skippers_earlier_map_result_drives_nothing() {
    the_copy_drives_nothing(is_map_result, false, "its map check's result");
}

#[test]
fn a_copy_of_a_cancelled_sheets_replay_drives_nothing() {
    the_copy_drives_nothing(is_replay, true, "a cancelled sheet's replay");
}

// ---- C: no io.map, every port on the Skipper's list ----

/// A project with no io.map whose every port the Skipper's list has is
/// replayed on that list and goes. The Skipper has the list already: the
/// program alone is sent, and no io.map is made.
#[test]
fn a_project_with_no_map_is_replayed_on_the_skippers_list_and_goes() {
    let main = OLD.replace(
        "enable := 0;",
        "IF enabled THEN\n  enable := 1;\nELSE\n  enable := 0;\nEND_IF;",
    );
    let mut r = Rig::new(DRIVE, &[("main.st", &main)]);
    r.press_deploy();
    r.steps(80);
    let ran = r.sk.replays.last().cloned();
    let given = ran.as_ref().and_then(|x| x.io_map.clone()).unwrap_or_else(|| {
        panic!(
            "the replay was given no I/O list: {:?} {:?}",
            r.sk.replays,
            r.deploy()
        )
    });
    assert_eq!(
        lines_of(given.trim_end()),
        lines_of(DRIVE.trim_end()),
        "it is the Skipper's list"
    );
    assert_eq!(ran.unwrap().status, 201, "{:?}", r.deploy());
    assert!(matches!(r.deploy(), Deploy::Done(_)), "{:?}", r.deploy());
    assert!(
        matches!(r.sk.writes.as_slice(), [(Write::Program { .. }, _)]),
        "the program alone: {:?}",
        r.sk.writes
    );
    r.only_what_was_replayed("no io.map");
    assert_eq!(r.sk.restarts, 0);
    assert_eq!(
        r.b.get("/api/projects/first_time/files/io.map").0,
        404,
        "none is made"
    );
}

// ---- D: a project device with a Skipper device's name at a new address ----

/// `drive` moved to another unit, with a point the Skipper's drive does
/// not have and one of the Skipper's own names.
const MOVED: &str = "device drive modbus-tcp 192.168.33.99 unit=1\nin  part bool drive di:3\nin  enabled bool drive di:0\nin  light_switch bool sim\nout lamp_on bool sim\n";

/// A program that uses such a point is refused by name: the point would
/// be left out, or read from the unit at the old address. No placeholder
/// stands in for it.
#[track_caller]
fn a_moved_point_is_refused(point: &str) {
    let main = MAIN_ST.replace("light_switch", point);
    let mut r = Rig::new(
        &recorded(),
        &[("main.st", &main), (helmsman_project::IO_MAP, MOVED)],
    );
    r.p().deploy();
    r.steps(80);
    r.nothing_sent(point);
    r.not_busy(point);
    let why = r.reason(point);
    assert!(
        why.contains(point) && why.contains("drive"),
        "{point}: names the point and its device: {why}"
    );
    for map in [
        text_of(r.p(), helmsman_project::IO_MAP),
        r.b.json("/api/projects/first_time/files/io.map")["text"]
            .as_str()
            .unwrap()
            .to_string(),
    ] {
        assert!(
            !lines_of(&map)
                .iter()
                .any(|l| l == &format!("in {point} bool sim")),
            "{point}: no placeholder in its place:\n{map}"
        );
    }
}

#[test]
fn a_program_using_a_moved_devices_left_out_point_is_refused_by_name() {
    a_moved_point_is_refused("part");
}

#[test]
fn a_program_using_a_moved_devices_point_at_the_old_address_is_refused_by_name() {
    a_moved_point_is_refused("enabled");
}

/// A program that uses neither is refused too, before anything is sent:
/// the project's `drive` has lines and is not the Skipper's drive (dev
/// round three, Q3, 2026-11-30, later than #684's "deploys as today"). The
/// refusal names the device, says it is not the Skipper's of that name
/// and to give it another name, and the moved unit never reaches the
/// Skipper.
#[test]
fn a_program_using_no_point_of_a_moved_device_is_refused_naming_the_device() {
    let case = "no point of the moved device used";
    let mut r = Rig::new(
        &recorded(),
        &[("main.st", MAIN_ST), (helmsman_project::IO_MAP, MOVED)],
    );
    r.p().deploy();
    r.steps(80);
    r.nothing_sent(case);
    r.not_busy(case);
    let why = r.reason(case);
    let low = why.to_lowercase();
    assert!(
        why.contains("drive") && low.contains("not the skipper's drive") && low.contains("another name"),
        "{case}: names drive, says it is not the Skipper's and to rename it: {why}"
    );
    assert!(
        !r.sk.view.io_map.contains("192.168.33.99"),
        "{case}: {}",
        r.sk.view.io_map
    );
    assert_eq!(
        text_of(r.p(), helmsman_project::IO_MAP),
        MOVED,
        "{case}: io.map as it was"
    );
}

// ---- E: the box says which map it replayed ----

/// What a 201 is changed to, and how.
type Altered = (&'static str, fn(&mut Json));

/// Nothing is sent after a 201 changed by `alter`; what the page says.
#[track_caller]
fn refused_with(case: &str, alter: fn(&mut Json)) -> String {
    let mut r = Rig::recording();
    r.press_deploy();
    r.sk.alter_replay = Some(alter);
    r.steps(80);
    assert_eq!(
        r.sk.replays.iter().map(|x| x.status).collect::<Vec<_>>(),
        [201],
        "setup: {case}: {:?}",
        r.deploy()
    );
    r.nothing_sent(case);
    r.not_busy(case);
    r.reason(case).to_lowercase()
}

/// An older box passes `io_map` over and replays its own map: its 201 says
/// nothing of which, and nothing is sent.
#[test]
fn a_replay_by_a_box_that_does_not_say_which_list_it_ran_sends_nothing() {
    let cases: [Altered; 2] = [
        ("no hash", |j| {
            j.as_object_mut().unwrap().remove("io_map_sha256");
        }),
        ("a null hash", |j| j["io_map_sha256"] = Json::Null),
    ];
    for (case, alter) in cases {
        let why = refused_with(case, alter);
        assert!(
            why.contains("box") && why.contains("updat"),
            "{case}: the box needs updating: {why}"
        );
    }
}

#[test]
fn a_replay_of_another_list_sends_nothing() {
    let cases: [Altered; 3] = [
        ("another map's hash", |j| {
            j["io_map_sha256"] = "0".repeat(64).into();
        }),
        ("an empty hash", |j| j["io_map_sha256"] = "".into()),
        ("a number", |j| j["io_map_sha256"] = 7.into()),
    ];
    for (case, alter) in cases {
        let why = refused_with(case, alter);
        assert!(
            why.contains("replay") && (why.contains("i/o list") || why.contains("map")),
            "{case}: the replay was not of this list: {why}"
        );
    }
}

// ---- F1: the replay runs on stand-ins, and only one that ran will do ----
//
// Nick, 2026-11-30. The 201 names the real inputs it ran at zero
// (`stand_ins`) and says whether every module scanned (`every_module_ran`).

/// The Skipper's only input here is one the box never recorded: the box
/// runs it on a stand-in and says so, and the deploy goes.
#[test]
fn a_deploy_whose_input_the_box_never_recorded_runs_it_on_a_stand_in_and_goes() {
    let mut r = Rig::recording();
    r.press_deploy();
    r.steps(80);
    let said = &r
        .sk
        .replays
        .last()
        .unwrap_or_else(|| panic!("no replay: {:?}", r.deploy()))
        .said;
    assert_eq!(said["stand_ins"], serde_json::json!(["light_switch"]), "{said}");
    assert_eq!(said["recorded_inputs"], serde_json::json!([]), "{said}");
    assert_eq!(said["every_module_ran"], true, "{said}");
    assert_eq!(said["faults"], serde_json::json!([]), "{said}");
    r.only_what_was_replayed("on a stand-in");
    assert!(matches!(r.deploy(), Deploy::Done(_)), "{:?}", r.deploy());
}

/// An older box does not say what it ran on or whether it ran: refused.
#[test]
fn a_replay_that_does_not_say_what_ran_sends_nothing() {
    fn without(j: &mut Json, key: &str) {
        j.as_object_mut().unwrap().remove(key);
    }
    let cases: [Altered; 6] = [
        ("no recorded_inputs", |j| without(j, "recorded_inputs")),
        ("no stand_ins", |j| without(j, "stand_ins")),
        ("stand_ins that are no list", |j| j["stand_ins"] = "none".into()),
        ("no every_module_ran", |j| without(j, "every_module_ran")),
        ("every_module_ran in words", |j| {
            j["every_module_ran"] = "true".into();
        }),
        ("no faults", |j| without(j, "faults")),
    ];
    for (case, alter) in cases {
        let why = refused_with(case, alter);
        assert!(
            why.contains("box") && why.contains("updat"),
            "{case}: the box needs updating: {why}"
        );
    }
}

/// A module that never ran showed nothing: refused, saying it did not run.
#[test]
fn a_replay_in_which_a_module_never_ran_sends_nothing() {
    let why = refused_with("a module never ran", |j| j["every_module_ran"] = false.into());
    assert!(
        ["not run", "never ran", "did not all run"]
            .iter()
            .any(|w| why.contains(w)),
        "says it did not run: {why}"
    );
}

/// `main`, which divides by zero on its first scan, deployed with `map`:
/// nothing is sent, and the refusal names the module, its fault and each
/// of the inputs `simulated` (G2: a fault on a simulated 0 can then be
/// understood), or speaks of none. Not from the sheet, which may have
/// Deploy off once it knows.
#[track_caller]
fn a_fault_sends_nothing(case: &str, main: &str, map: &str, simulated: &[&str]) {
    let mut r = Rig::new(
        &recorded(),
        &[
            ("main.st", main),
            (helmsman_project::IO_MAP, map),
            ("moxa-iologik-e1213.device", PROFILE),
        ],
    );
    r.p().deploy();
    r.steps(80);
    assert!(
        !r.sk.replays.is_empty(),
        "setup: {case}: replayed: {:?}",
        r.deploy()
    );
    r.nothing_sent(case);
    r.not_busy(case);
    let why = r.reason(case);
    let low = why.to_lowercase();
    assert!(
        why.contains("first_time") && low.contains("division by zero"),
        "{case}: names the module and its fault: {why}"
    );
    assert_eq!(
        low.contains("simulated"),
        !simulated.is_empty(),
        "{case}: says whether inputs were simulated: {why}"
    );
    for name in simulated {
        assert!(why.contains(name), "{case}: lists {name}: {why}");
    }
}

/// [`MAIN_ST`] dividing by a variable that is zero.
fn divides_by_its_own_zero() -> String {
    let main = MAIN_ST.replace(
        "END_VAR\nlamp_on",
        "END_VAR\nVAR\n  n : INT;\n  z : INT;\nEND_VAR\nn := 10 / z;\nlamp_on",
    );
    assert_ne!(main, MAIN_ST, "setup");
    main
}

#[test]
fn a_program_that_faults_in_the_replay_sends_nothing_and_names_the_fault() {
    a_fault_sends_nothing(
        "on placeholders",
        &divides_by_its_own_zero(),
        "in  light_switch bool sim\nout lamp_on bool sim\n",
        &[],
    );
}

/// The same with an input the box never recorded: held, the program would
/// hide its fault until the Skipper ran it.
#[test]
fn an_unrecorded_input_never_hides_a_fault_from_the_replay() {
    a_fault_sends_nothing(
        "on an input never recorded",
        &divides_by_its_own_zero(),
        MAP_IO,
        &["light_switch"],
    );
}

/// A good program that faults only because `position` was simulated at 0:
/// the refusal lists every simulated input, `position` among them.
#[test]
fn a_fault_on_a_simulated_zero_lists_the_simulated_inputs() {
    let main = "PROGRAM first_time\nVAR_INPUT\n  enabled : BOOL;\n  position : INT;\nEND_VAR\nVAR_OUTPUT\n  lamp_on : BOOL;\nEND_VAR\nlamp_on := enabled AND (1000 / position) > 3;\nEND_PROGRAM\n";
    a_fault_sends_nothing(
        "on a simulated zero",
        main,
        "out lamp_on bool sim\n",
        &["enabled", "position"],
    );
}

/// One frame at `size`, with `events`.
fn frame_with(h: &mut Harness, size: Vec2, events: Vec<Event>) {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        time: Some(h.time),
        events,
        ..Default::default()
    };
    h.time += 1.0 / 60.0;
    let Harness { ctx, app, .. } = h;
    let mut out = ctx.run_ui(input, |ui| app.show(ui));
    out.textures_delta.clear();
    h.shapes = out.shapes;
}

/// The sheet open on a replay whose stand-ins `alter` sets, at `size`.
fn sheet_with(alter: fn(&mut Json), size: Vec2) -> Rig {
    let mut r = Rig::recording();
    r.sk.alter_replay = Some(alter);
    r.h.press("code deploy");
    r.steps(12);
    for _ in 0..30 {
        frame_at(&mut r.h, size);
    }
    assert!(
        r.h.app.chrome.rect("deploy sheet").is_some(),
        "setup: the sheet is up"
    );
    assert!(
        !r.sk.replays.is_empty(),
        "the sheet ran the replay it speaks of: {:?}",
        r.deploy()
    );
    r
}

/// Scrolls the sheet until its words on the replay are all above its
/// buttons, as a person does on a short window.
#[track_caller]
fn scroll_to_the_replay(h: &mut Harness, size: Vec2) {
    let over = h.rect("deploy sheet counts").center();
    for _ in 0..60 {
        if h.rect("deploy sheet replay").bottom() <= h.rect("deploy sheet deploy").top() {
            return;
        }
        frame_with(
            h,
            size,
            vec![
                Event::PointerMoved(over),
                Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: Vec2::new(0.0, -40.0),
                    phase: egui::TouchPhase::Move,
                    modifiers: Modifiers::NONE,
                    source: egui::MouseWheelSource::Wheel,
                },
            ],
        );
        for _ in 0..20 {
            frame_with(h, size, vec![]);
        }
    }
    panic!(
        "{size:?}: the replay's words cannot be scrolled clear of Deploy: {:?}, {:?}",
        h.rect("deploy sheet replay"),
        h.rect("deploy sheet deploy")
    );
}

/// The sheet's words on the replay, on one line.
fn replay_words(h: &Harness) -> String {
    text_in(h, "deploy sheet replay")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Every text the sheet drew, its diagram and diffs aside. (`deploy sheet`
/// itself is only the title; the diagram has the column's width.)
fn sheet_lines(h: &Harness) -> Vec<String> {
    fn walk(s: &egui::Shape, area: Rect, skip: &[Rect], out: &mut Vec<String>) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, area, skip, out)),
            egui::Shape::Text(t) => {
                let at = t.visual_bounding_rect().center();
                if area.contains(at) && !skip.iter().any(|k| k.contains(at)) {
                    out.push(t.galley.text().split_whitespace().collect::<Vec<_>>().join(" "));
                }
            }
            _ => {}
        }
    }
    let parts = || {
        h.app
            .chrome
            .hits
            .iter()
            .filter(|(k, _)| k.starts_with("deploy sheet"))
    };
    let drawn = |k: &str| k.contains("diagram") || k.contains("diff");
    let skip: Vec<Rect> = parts().filter(|(k, _)| drawn(k)).map(|(_, r)| *r).collect();
    let area = parts().map(|(_, r)| *r).reduce(Rect::union).expect("the sheet");
    let mut out = Vec::new();
    for c in &h.shapes {
        walk(&c.shape, area.expand(4.0), &skip, &mut out);
    }
    out
}

fn many_inputs(of: &str) -> Vec<String> {
    (0..20)
        .map(|n| format!("{of}_{n:02}_photo_eye_blocked"))
        .collect()
}

/// The default window and a laptop's.
const SIZES: [Vec2; 2] = [Vec2::new(1400.0, 1180.0), Vec2::new(1280.0, 800.0)];

/// The sheet names each simulated input ("simulated at 0 or FALSE") and
/// each one that used the box's recording (G1), says that came from the
/// box and that conditions needing another value may not have run (G2),
/// and claims nothing of the machine.
#[test]
fn the_sheet_names_the_simulated_and_the_recorded_inputs_and_claims_no_more() {
    let r = sheet_with(
        |j| {
            j["stand_ins"] = serde_json::json!(["guard_closed", "level"]);
            j["recorded_inputs"] = serde_json::json!(["start_button", "stop_button"]);
            j["every_module_ran"] = true.into();
        },
        SIZES[0],
    );
    let words = replay_words(&r.h);
    let low = words.to_lowercase();
    for part in [
        "guard_closed",
        "level",
        "simulated at 0 or false",
        "may not have run",
        "start_button",
        "stop_button",
        "recorded",
        "box",
    ] {
        assert!(low.contains(part), "`{part}`: {words:?}");
    }
    for claim in ["passed", "proven", "proved", "verified", "safe", "agent"] {
        assert!(!low.contains(claim), "`{claim}` was not shown: {words:?}");
    }
    let r = sheet_with(
        |j| {
            j["stand_ins"] = serde_json::json!([]);
            j["recorded_inputs"] = serde_json::json!(["start_button"]);
            j["every_module_ran"] = true.into();
        },
        SIZES[0],
    );
    let words = replay_words(&r.h);
    let low = words.to_lowercase();
    assert!(low.contains("start_button") && low.contains("box"), "{words:?}");
    assert!(
        !low.contains("simulated at") && !low.contains("may not have run"),
        "none were simulated: {words:?}"
    );
    // No input used the recording: it is not said to have.
    let r = sheet_with(
        |j| {
            j["stand_ins"] = serde_json::json!(["level"]);
            j["recorded_inputs"] = serde_json::json!([]);
            j["every_module_ran"] = true.into();
        },
        SIZES[0],
    );
    let words = replay_words(&r.h);
    assert!(
        words.contains("level") && !words.to_lowercase().contains("of recorded values"),
        "nothing recorded was used: {words:?}"
    );
}

/// Twenty long names in each list wrap at both widths: each is there, none
/// past the column's edge, the column no wider, and Deploy in the window.
/// On the short window the sheet scrolls to them.
#[test]
fn long_lists_of_inputs_wrap_inside_the_sheet() {
    for size in SIZES {
        let one = sheet_with(
            |j| {
                j["stand_ins"] = serde_json::json!(["level"]);
                j["recorded_inputs"] = serde_json::json!(["start_button"]);
                j["every_module_ran"] = true.into();
            },
            size,
        );
        let width = one.h.rect("deploy sheet diagram").width();
        let mut r = sheet_with(
            |j| {
                j["stand_ins"] = many_inputs("simulated").into();
                j["recorded_inputs"] = many_inputs("recorded").into();
                j["every_module_ran"] = true.into();
            },
            size,
        );
        let column = r.h.rect("deploy sheet diagram");
        assert!(
            (column.width() - width).abs() <= 1.0,
            "{size:?}: the sheet grew from {width} to {}",
            column.width()
        );
        scroll_to_the_replay(&mut r.h, size);
        let words = replay_words(&r.h);
        for name in many_inputs("simulated")
            .into_iter()
            .chain(many_inputs("recorded"))
        {
            assert!(words.contains(&name), "{size:?}: {name}: {words:?}");
        }
        for (text, at) in text_rects_in(&r.h, "deploy sheet replay") {
            assert!(
                at.left() >= column.left() - 1.0 && at.right() <= column.right() + 1.0,
                "{size:?}: past the column {column:?}: {at:?} {text:?}"
            );
        }
        let deploy = r.h.rect("deploy sheet deploy");
        assert!(
            Rect::from_min_size(Pos2::ZERO, size).contains_rect(deploy),
            "{size:?}: Deploy is out of the window: {deploy:?}"
        );
    }
}

// ---- F2: a placeholder is never a real point ----

/// A placeholder an earlier deploy added, under the name of what is now a
/// real output of the Skipper: refused before anything is sent, the file
/// left as it is. Its line deleted, as the page says, the project deploys
/// on the real one.
#[test]
fn a_placeholder_under_a_real_outputs_name_is_refused_until_its_line_is_deleted() {
    // The program uses both, so neither is cleaned out first (G7).
    let main = OLD
        .replace("  enabled : BOOL;\n", "  enabled : BOOL;\n  spare : BOOL;\n")
        .replace(
            "enable := 0;",
            "IF enabled AND spare THEN\n  enable := 1;\nELSE\n  enable := 0;\nEND_IF;",
        );
    let rest = format!("{}\nin  spare bool sim\n", crate::placeholders::HEADER);
    let map = format!("{rest}out ENABLE int sim\n");
    let mut r = Rig::new(
        &recorded(),
        &[("main.st", &main), (helmsman_project::IO_MAP, &map)],
    );
    r.p().deploy();
    r.steps(80);
    r.nothing_sent("a placeholder");
    r.not_busy("a placeholder");
    let why = r.reason("a placeholder");
    let low = why.to_lowercase();
    for part in ["enable", "drive", "out:17:u8", "rename", "delete"] {
        assert!(low.contains(part), "`{part}`: {why}");
    }
    assert_eq!(
        text_of(r.p(), helmsman_project::IO_MAP),
        map,
        "left as it was on the page"
    );
    assert_eq!(
        r.b.json("/api/projects/first_time/files/io.map")["text"],
        map.as_str(),
        "and on the box"
    );

    r.p().open_file(helmsman_project::IO_MAP);
    r.p().current_mut().unwrap().text = rest;
    r.p().deploy();
    r.steps(80);
    r.only_what_was_replayed("its line deleted");
    assert!(matches!(r.deploy(), Deploy::Done(_)), "{:?}", r.deploy());
    assert!(
        lines_of(&r.sk.view.io_map)
            .iter()
            .any(|l| l == "out enable int drive out:17:u8"),
        "{}",
        r.sk.view.io_map
    );
}

/// The same kind of placeholder the program no longer uses is cleaned out
/// first, as it always was, and refuses nothing (G7).
#[test]
fn an_unused_placeholder_under_a_real_points_name_is_cleaned_out_and_stops_nothing() {
    let map = format!(
        "{}\nin  light_switch bool sim\nout lamp_on bool sim\nout SLEW int sim\n",
        crate::placeholders::HEADER
    );
    let mut r = Rig::new(
        &recorded(),
        &[("main.st", MAIN_ST), (helmsman_project::IO_MAP, &map)],
    );
    r.p().deploy();
    r.steps(80);
    assert!(matches!(r.deploy(), Deploy::Done(_)), "{:?}", r.deploy());
    r.only_what_was_replayed("an unused placeholder");
    let own = r.b.json("/api/projects/first_time/files/io.map")["text"].to_string();
    assert!(!own.contains("SLEW"), "cleaned out: {own}");
    assert!(
        lines_of(&r.sk.view.io_map)
            .iter()
            .any(|l| l == "out slew int drive out:20:i32"),
        "the real one stays: {}",
        r.sk.view.io_map
    );
}

// ---- G4: a Skipper gets no project settings ----

const TWO_PARAMS: &str = "PROGRAM first_time\nVAR_INPUT\n  light_switch : BOOL;\n  speed : INT;\n  top : INT;\nEND_VAR\nVAR_OUTPUT\n  lamp_on : BOOL;\nEND_VAR\nlamp_on := light_switch AND speed < top;\nEND_PROGRAM\n";
const SIMS: &str = "in  light_switch bool sim\nout lamp_on bool sim\n";

/// A parameter's value never reaches a Skipper, whose port would be a
/// placeholder at 0. Refused by name before anything is sent, saying where
/// the value goes: under VAR. (`VAR_INPUT speed : INT := 5` is no way out:
/// the port still gets a placeholder, which sets it to 0.)
#[test]
fn a_project_that_sets_a_parameter_is_not_sent_to_a_skipper() {
    let sims = format!("{SIMS}in  speed int sim\nin  top int sim\n");
    let cases: [(&str, &[&str]); 3] = [
        (
            "param first_time speed int 5 min=0 max=10\nparam first_time top int 9 min=0 max=10\n",
            &["speed", "top"],
        ),
        (
            "param FIRST_TIME speed int 5 min=0 max=10\nparam First_Time top int 9 min=0 max=10\n",
            &["speed", "top"],
        ),
        (
            "author Nick\nprogram first_time scan_ms=10\nparam first_time speed int 5 min=0 max=10\n",
            &["speed"],
        ),
    ];
    for (settings, names) in cases {
        let mut r = Rig::new(
            &recorded(),
            &[
                ("main.st", TWO_PARAMS),
                (helmsman_project::IO_MAP, &sims),
                ("project.settings", settings),
            ],
        );
        // The box builds and takes it: nothing else stops this deploy.
        box_wants_a_replay(&r.b, &r.jar);
        r.p().deploy();
        r.steps(80);
        r.nothing_sent(settings);
        r.not_busy(settings);
        let why = r.reason(settings);
        for name in names {
            assert!(why.contains(name), "{settings}: names {name}: {why}");
        }
        assert!(
            why.contains("Skipper") && (why.contains("project settings") || why.contains("project.settings")),
            "{settings}: the Skipper does not use project settings: {why}"
        );
        assert!(
            why.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .any(|w| w == "VAR"),
            "{settings}: the value goes under VAR in the program: {why}"
        );
    }
}

/// What the refusal says to do works: the value under VAR, the line gone.
#[test]
fn a_parameter_moved_under_var_deploys_with_its_value() {
    let main = WITH_PARAM.replace("  speed : INT;\n", "").replace(
        "END_VAR\nlamp_on",
        "END_VAR\nVAR\n  speed : INT := 5;\nEND_VAR\nlamp_on",
    );
    let mut r = Rig::new(
        &recorded(),
        &[
            ("main.st", &main),
            (helmsman_project::IO_MAP, SIMS),
            ("project.settings", "# speed is in the program now\n"),
        ],
    );
    r.p().deploy();
    r.steps(80);
    assert!(matches!(r.deploy(), Deploy::Done(_)), "{:?}", r.deploy());
    r.only_what_was_replayed("under VAR");
    let got = &r.sk.view;
    assert!(
        got.module.as_ref().unwrap().source.contains("speed : INT := 5") && !got.io_map.contains("speed"),
        "{}",
        got.io_map
    );
}

/// The settings that set no parameter do not stop a deploy, what an
/// imported L5X's task rates become among them.
#[test]
fn settings_without_a_parameter_do_not_stop_a_skipper_deploy() {
    let (imported, _) = helmsman_project::settings::set_scans("", &[("first_time".into(), 50)]);
    for settings in [
        imported.as_str(),
        "author Nick\n# param first_time light_switch bool true\nprogram first_time scan_ms=50 m=64\n",
    ] {
        let mut r = Rig::new(
            &recorded(),
            &[
                ("main.st", MAIN_ST),
                (helmsman_project::IO_MAP, SIMS),
                ("project.settings", settings),
            ],
        );
        r.p().deploy();
        r.steps(80);
        assert!(
            matches!(r.deploy(), Deploy::Done(_)),
            "{settings}: {:?}",
            r.deploy()
        );
        r.only_what_was_replayed(settings);
    }
}

/// A Skipper scans every 10 ms whatever the project says. The sheet gives
/// both scan times in one line when the replay's is another (the
/// project's, or else the box's own, 2 ms here), and nothing when not.
#[test]
fn the_sheet_gives_both_scan_times_when_they_differ() {
    let scans = |ms| helmsman_project::settings::set_scans("", &[("first_time".into(), ms)]).0;
    for (settings, replay) in [
        (scans(50), Some(50)),
        ("# none\n".into(), Some(2)),
        (scans(10), None),
    ] {
        let mut r = Rig::new(
            &recorded(),
            &[
                ("main.st", MAIN_ST),
                (helmsman_project::IO_MAP, SIMS),
                ("project.settings", &settings),
            ],
        );
        assert!(
            (r.sk.view.module.as_ref().unwrap().scan_ms - 10.0).abs() < 1e-9,
            "setup: the Skipper's scan time"
        );
        r.h.press("code deploy");
        r.steps(12);
        r.h.frame(vec![]);
        let lines = sheet_lines(&r.h);
        let scan: Vec<&String> = lines
            .iter()
            .filter(|l| l.to_lowercase().contains("scan") && l.contains(" ms"))
            .collect();
        match replay {
            Some(ms) => assert!(
                scan.iter().any(|l| l.contains("Skipper")
                    && l.contains(" 10 ms")
                    && l.contains(&format!(" {ms} ms"))),
                "{settings}: the Skipper's 10 ms and the replay's {ms} ms: {lines:?}"
            ),
            None => assert!(scan.is_empty(), "{settings}: they are the same: {scan:?}"),
        }
    }
}

// ---- G6, G7: the sheet before a Skipper deploy ----

/// No io.map, and placeholders on the Skipper's list that the merge drops:
/// the list is another, so the sheet says the Skipper's I/O list changes,
/// and it is saved as any changed list is, then the program.
#[test]
fn dropping_the_skippers_placeholders_is_shown_and_saved() {
    let main = OLD.replace(
        "enable := 0;",
        "IF enabled THEN\n  enable := 1;\nELSE\n  enable := 0;\nEND_IF;",
    );
    let mut r = Rig::new(&recorded(), &[("main.st", &main)]);
    // Straight to the deploy first: what is put on the Skipper.
    r.p().deploy();
    r.steps(80);
    assert!(matches!(r.deploy(), Deploy::Done(_)), "{:?}", r.deploy());
    r.only_what_was_replayed("no io.map");
    assert!(
        matches!(
            r.sk.writes.as_slice(),
            [
                (Write::Check(_), _),
                (Write::Save(_), _),
                (Write::Program { .. }, _)
            ]
        ),
        "{:?}",
        r.sk.writes
    );
    let list = lines_of(&r.sk.view.io_map);
    assert!(
        !list.iter().any(|l| l.ends_with(" sim")),
        "its placeholders are gone: {list:?}"
    );
    let mut r = Rig::new(&recorded(), &[("main.st", &main)]);
    r.h.press("code deploy");
    r.steps(12);
    r.h.frame(vec![]);
    let lines = sheet_lines(&r.h);
    assert!(
        lines.iter().any(|l| {
            let low = l.to_lowercase();
            low.contains("skipper") && low.contains("i/o list") && low.contains("chang")
        }),
        "the sheet says the Skipper's I/O list changes: {lines:?}"
    );
}

/// "The box already runs this program" is about the box: Deploy on the
/// sheet still goes to the Skipper, which runs another.
#[test]
fn deploy_stays_on_for_a_skipper_when_the_box_already_runs_the_program() {
    let mut r = Rig::on(
        Bench::build(true),
        &recorded(),
        &[("main.st", WITH_PARAM), (helmsman_project::IO_MAP, PARAM_MAP)],
    );
    run_on_the_box(&r.b);
    r.steps(4);
    r.press_deploy();
    r.steps(80);
    assert!(
        matches!(r.deploy(), Deploy::Done(_)),
        "Deploy on the sheet went to the Skipper: {:?}",
        r.deploy()
    );
    r.only_what_was_replayed("the box runs it already");
    assert_eq!(r.sk.view.module.as_ref().unwrap().source, WITH_PARAM);
}

// ---- Round 5: the read after a save-out ending, read again while the
// Skipper restarts; N2's safety; N5's refused Deploy ----

/// The read of the Skipper's list an ended deploy makes after its end.
fn is_read_after(q: &PReq) -> bool {
    matches!(q.call, crate::box_projects::PCall::NodeListAfter(_))
}

/// A deploy's read of the Skipper's list before one of its writes.
fn is_recheck(q: &PReq) -> bool {
    matches!(q.call, crate::box_projects::PCall::NodeRecheck)
}

/// How many reads after the end went to the Skipper.
fn reads_after(r: &Rig) -> usize {
    r.sk.calls.iter().filter(|q| is_read_after(q)).count()
}

/// The page's message, whatever state it is in.
fn message(r: &Rig) -> String {
    match r.deploy() {
        Deploy::Failed(w) | Deploy::Done(w) => w.clone(),
        other => format!("{other:?}"),
    }
}

/// After a save-out ending the Skipper restarts on the list and does not
/// answer for a while: the page says the list could not be read yet and
/// reads it again; once the Skipper answers, the text names the list it
/// has and no longer says it could not be read. Page time only.
#[test]
fn the_read_after_a_save_out_ending_is_made_again_until_the_skipper_answers() {
    let mut r = ended_with_the_save_out(false);
    // Down for 9 s more: several reads go unanswered.
    r.sk.back_at = Some(r.h.time + 9.0);
    let mut said_yet = false;
    for _ in 0..12 {
        r.steps(1);
        let low = message(&r).to_lowercase();
        if low.contains("could not be read yet") && low.contains("reads it again") {
            said_yet = true;
        }
        assert!(
            !low.contains("ran out"),
            "a few reads unanswered is no wait run out: {low}"
        );
    }
    assert!(
        said_yet,
        "while it restarts: could not be read yet, read again: {}",
        message(&r)
    );
    r.steps(30);
    let n = reads_after(&r);
    assert!(n >= 3, "read again while it restarted: {n} reads");
    let case = "the Skipper back after a few reads";
    let why = r.reason(case);
    let low = why.to_lowercase();
    assert!(!low.contains("could not be read"), "{case}: {why}");
    assert!(
        low.contains("the skipper has the new i/o list"),
        "{case}: names the list: {why}"
    );
    // Nothing more is read once it answered.
    r.steps(30);
    assert_eq!(reads_after(&r), n, "{case}: no read after the answer");
    // The save's own answer, late, does not undo it.
    r.late(is_list_save);
    let why = r.reason(case);
    assert!(
        why.to_lowercase().contains("the skipper has the new i/o list")
            && !why.to_lowercase().contains("could not be read"),
        "{case}, the save's answer after: {why}"
    );
    r.only_what_was_replayed(case);
    assert!(
        !r.sk
            .writes
            .iter()
            .any(|(w, _)| matches!(w, Write::Program { .. })),
        "{case}: an ended deploy sends no program"
    );
}

/// A Skipper that never answers again: at most 15 reads, then the text
/// says the wait ran out after that many reads and to look at the
/// Skipper; after that nothing more is read and nothing is written.
#[test]
fn the_reads_after_a_save_out_ending_stop_after_fifteen() {
    let mut r = ended_with_the_save_out(false);
    r.sk.back_at = Some(r.h.time + 100_000.0);
    let writes = r.sk.writes.len();
    r.steps(120);
    let n = reads_after(&r);
    assert!((2..=15).contains(&n), "read again, at most 15 times: {n} reads");
    let case = "a Skipper that never answers";
    let why = r.reason(case);
    let low = why.to_lowercase();
    assert!(
        low.contains("ran out") && low.contains(&format!("after {n} reads")),
        "{case}: the wait ran out after the reads made ({n}): {why}"
    );
    assert!(low.contains("look at the skipper"), "{case}: {why}");
    assert!(
        !low.contains("reads it again"),
        "{case}: no more reads promised: {why}"
    );
    r.steps(120);
    assert_eq!(reads_after(&r), n, "{case}: nothing read after the wait ran out");
    assert_eq!(r.sk.writes.len(), writes, "{case}: nothing written");
    assert_eq!(message(&r), why, "{case}: the text stays");
}

/// What the page does next, by name.
type MoveOn = (&'static str, fn(&mut Rig));

/// While the page reads an ended deploy's list again, another project, a
/// start over or a new deploy ends those reads: none goes out after it.
#[test]
fn the_reads_after_a_save_out_ending_stop_when_the_page_moves_on() {
    let acts: [MoveOn; 2] = [
        ("another project", |r| r.p().open_project("other")),
        ("start over", |r| r.p().start_over()),
    ];
    let mut went = Vec::new();
    for (what, act) in acts {
        let mut r = ended_with_the_save_out(false);
        r.sk.back_at = Some(r.h.time + 100_000.0);
        r.steps(9);
        let before = reads_after(&r);
        assert!(before >= 2, "setup: {what}: read again ({before})");
        act(&mut r);
        r.steps(80);
        let after = reads_after(&r);
        if after != before {
            went.push(format!("{what}: {} more reads after it", after - before));
        }
    }
    assert!(
        went.is_empty(),
        "an ended deploy's reads went out after the page moved on: {went:?}"
    );
}

/// A new deploy while an ended deploy's read is still out (held): no
/// read of the ended deploy goes out after the new deploy starts, and
/// that read's late answer, another list, is not taken for the new
/// deploy's: it goes to its end and its message stays.
#[test]
fn a_new_deploy_ends_the_reads_of_an_ended_one_and_takes_none_of_their_answers() {
    let mut r = Rig::recording();
    r.deploy_until(is_list_save);
    r.sk.hold = Some(is_read_after);
    r.p().open_file("main.st");
    r.p().current_mut().unwrap().text = second();
    r.steps(4);
    assert!(!r.deploy().busy(), "setup: it ended: {:?}", r.deploy());
    r.late(is_list_save);
    // Unanswered reads while it restarts, until one is carried while it is
    // back: that one stays held.
    let mut held_ok = false;
    for _ in 0..30 {
        if let Some(at) = r.sk.late.iter().position(|(q, _)| is_read_after(q)) {
            if r.sk.late[at].1.status == 200 {
                held_ok = true;
                break;
            }
            answer_late(&mut r.sk, &mut r.h, is_read_after);
        }
        r.steps(1);
    }
    assert!(
        held_ok,
        "setup: a read after the end is held, carried: {:?}",
        r.deploy()
    );
    r.sk.hold = None;
    r.sk.writes.clear();
    // The sheet forgets the calls made before it: what follows is counted.
    r.press_deploy();
    let before = 0;
    r.steps(80);
    let case = "a new deploy";
    let Deploy::Done(done) = r.deploy().clone() else {
        panic!("setup: {case}: it is done: {:?}", r.deploy())
    };
    assert_eq!(
        reads_after(&r),
        before,
        "{case}: an ended deploy's read went out after it"
    );
    // The ended deploy's held read answers: another list.
    let at = r.sk.late.iter().position(|(q, _)| is_read_after(q)).unwrap();
    r.sk.late[at].1.body = r.sk.late[at].1.body.replace("light_switch", "other_switch");
    answer_late(&mut r.sk, &mut r.h, is_read_after);
    r.steps(40);
    assert_eq!(r.deploy(), &Deploy::Done(done), "{case}: its message stays");
    assert_eq!(reads_after(&r), before, "{case}: nothing read after");
}

/// N5, the second case: after a save-out ending, Deploy is pressed while
/// the page has no Skipper list (it lost it in the restart) and is
/// refused as not read. The ended deploy's late answers (the save's, the
/// read's) never replace that refusal.
#[test]
fn a_late_answer_of_an_ended_deploy_never_replaces_a_refused_deploys_message() {
    let mut r = ended_with_the_save_out(true);
    r.steps(20);
    r.h.bv().state.io_map = None;
    r.h.bv().projects.node_map = None;
    r.h.press("code deploy");
    r.steps(1);
    let refused = message(&r);
    assert!(
        refused.to_lowercase().contains("not been read"),
        "setup: Deploy is refused as not read: {refused}"
    );
    answer_late(&mut r.sk, &mut r.h, is_list_save);
    assert_eq!(message(&r), refused, "the save's late answer");
    answer_late(&mut r.sk, &mut r.h, is_list_read);
    assert_eq!(message(&r), refused, "the read's late answer");
}

/// N2's safety. When the list read back is the list sent, the deploy goes
/// on, and the Skipper's list is still read again before the program goes;
/// when that read shows another list, nothing more is sent and the page
/// says the list changed, never that nothing was sent.
#[test]
fn after_the_read_back_the_list_is_still_read_again_before_the_program() {
    for changed in [false, true] {
        let case = format!("the read before the program shows another list: {changed}");
        let mut r = Rig::recording();
        r.deploy_until(is_list_save);
        let saved = r.sk.view.io_map.clone();
        let rechecks = r.sk.calls.iter().filter(|q| is_recheck(q)).count();
        r.sk.cut_stream = true;
        if changed {
            r.sk.hold = Some(is_recheck);
        }
        for _ in 0..60 {
            r.steps(1);
            if r.h.bv().state.io_map.as_deref() == Some(saved.as_str()) {
                break;
            }
        }
        assert_eq!(
            r.h.bv().state.io_map.as_deref(),
            Some(saved.as_str()),
            "setup: {case}: the page read the list it sent"
        );
        if changed {
            for _ in 0..40 {
                if r.sk.late.iter().any(|(q, _)| is_recheck(q)) {
                    break;
                }
                r.steps(1);
            }
            r.sk.hold = None;
            let at =
                r.sk.late
                    .iter()
                    .position(|(q, _)| is_recheck(q))
                    .unwrap_or_else(|| {
                        panic!("{case}: no read of the list before the program: {:?}", r.deploy())
                    });
            r.sk.late[at].1.body = r.sk.late[at].1.body.replace("light_switch", "other_switch");
            answer_late(&mut r.sk, &mut r.h, is_recheck);
            r.steps(40);
            assert!(
                !r.sk
                    .writes
                    .iter()
                    .any(|(w, _)| matches!(w, Write::Program { .. })),
                "{case}: the program went on another list: {:?}",
                r.deploy()
            );
            says_the_save_went(&mut r, &case, None);
            let why = r.reason(&case);
            assert!(
                why.to_lowercase().contains("chang"),
                "{case}: says it changed: {why}"
            );
        } else {
            r.late(is_list_save);
            r.steps(40);
            assert!(
                r.sk.calls.iter().filter(|q| is_recheck(q)).count() > rechecks,
                "{case}: the list was read again before the program"
            );
            assert!(matches!(r.deploy(), Deploy::Done(_)), "{case}: {:?}", r.deploy());
        }
    }
}

/// N2's other side: the list read back is the list sent with one line
/// otherwise (another screen changed it): that is no save landed; the
/// deploy ends with the save out and sends no program.
#[test]
fn a_read_back_one_line_off_the_list_sent_ends_the_deploy() {
    let mut r = Rig::recording();
    r.deploy_until(is_list_save);
    r.sk.view.io_map = r.sk.view.io_map.replace("light_switch", "light_swatch");
    let seen = r.sk.view.io_map.clone();
    r.sk.cut_stream = true;
    for _ in 0..60 {
        r.steps(1);
        if r.h.bv().state.io_map.as_deref() == Some(seen.as_str()) {
            break;
        }
    }
    let case = "a read back one line off";
    assert_eq!(
        r.h.bv().state.io_map.as_deref(),
        Some(seen.as_str()),
        "setup: {case}: the page read it"
    );
    r.late(is_list_save);
    r.steps(40);
    assert!(
        !r.sk
            .writes
            .iter()
            .any(|(w, _)| matches!(w, Write::Program { .. })),
        "{case}: the program went: {:?}",
        r.deploy()
    );
    assert!(!matches!(r.deploy(), Deploy::Done(_)), "{case}: {:?}", r.deploy());
    says_the_save_went(&mut r, case, None);
}
