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
//!   the new list. Nothing the page does then may leave it like that: the
//!   program that was replayed with that list still goes.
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

/// After the save the Skipper runs its old program on the new list.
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
    apply_on_box(r.h.bv());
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
#[track_caller]
fn an_apply_sends_nothing(fails: bool) {
    for (when, hold) in &BEFORE_THE_SAVE[..2] {
        let case = format!("applied {when}, its placeholder pass fails: {fails}");
        let mut r = described();
        r.deploy_until(*hold);
        apply(&mut r, fails);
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
    // of the later deploy.
    for (file, text) in [
        (
            helmsman_project::IO_MAP,
            format!("{MAP_IO}in  spare bool IO ch:DI-01\n"),
        ),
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
    assert!(r.sk.view.io_map.contains("spare"), "{case}: {}", r.sk.view.io_map);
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

/// A program that uses neither deploys as today, without the moved unit.
#[test]
fn a_program_using_no_point_of_a_moved_device_deploys_as_today() {
    let mut r = Rig::new(
        &recorded(),
        &[("main.st", MAIN_ST), (helmsman_project::IO_MAP, MOVED)],
    );
    r.p().deploy();
    r.steps(80);
    assert!(matches!(r.deploy(), Deploy::Done(_)), "{:?}", r.deploy());
    r.only_what_was_replayed("no point of the moved device");
    assert!(
        !r.sk.view.io_map.contains("192.168.33.99"),
        "{}",
        r.sk.view.io_map
    );
}

// ---- E: the box says which map it replayed ----

/// What a 201 is changed to, and how.
type Altered = (&'static str, fn(&mut Json));

/// Nothing is sent after a 201 changed by `alter`; what the page says.
#[track_caller]
fn refused_with(case: &str, alter: fn(&mut Json)) -> String {
    refused_on(Rig::recording(), case, alter)
}

/// [`refused_with`] on `r`.
#[track_caller]
fn refused_on(mut r: Rig, case: &str, alter: fn(&mut Json)) -> String {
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
    // H7: what counts is the same input of the same device.
    for stale in ["wired", "other device", "another device", "by name and type"] {
        assert!(!low.contains(stale), "`{stale}` is no longer so: {words:?}");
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

// ---- J1: another unit, port or transport is another device ----

/// The Skipper's `press`: Modbus unit 1, `valve` on its first coil.
const PRESS: &str =
    "device press modbus-tcp 192.168.33.70 unit=1\nin  part bool press di:0\nout valve bool press coil:0\n";

/// `press` with its line edited, `pump` on the first coil it has then.
fn edited_press(line: &str, coil: &str) -> String {
    format!(
        "device press {line}\nout pump bool press {coil} safe=false\nin  go bool sim\nout lamp bool sim\n"
    )
}

/// Its unit, port or transport edited under the Skipper's name for it: a
/// program that drives `pump` is refused, naming both, and nothing is sent
/// (`valve` would be the coil it drove). No placeholder stands in for it.
#[test]
fn an_edited_unit_port_or_transport_never_drives_the_old_device() {
    for (what, line, coil) in [
        ("the unit", "modbus-tcp 192.168.33.70 unit=2", "coil:0"),
        ("the port", "modbus-tcp 192.168.33.70:503 unit=1", "coil:0"),
        (
            "the transport",
            "enip-io 192.168.33.70 profile=moxa-e1213 rpi_ms=100",
            "do:0",
        ),
    ] {
        let map = edited_press(line, coil);
        let main = "PROGRAM first_time\nVAR_INPUT\n  go : BOOL;\nEND_VAR\nVAR_OUTPUT\n  pump : BOOL;\nEND_VAR\npump := go;\nEND_PROGRAM\n";
        let mut r = Rig::new(PRESS, &[("main.st", main), (helmsman_project::IO_MAP, &map)]);
        r.p().deploy();
        r.steps(80);
        r.nothing_sent(what);
        r.not_busy(what);
        let why = r.reason(what);
        assert!(
            why.contains("pump") && why.contains("press"),
            "{what}: names the point and its device: {why}"
        );
        assert!(
            !text_of(r.p(), helmsman_project::IO_MAP).contains("out pump bool sim"),
            "{what}: no placeholder in its place"
        );
    }
}

/// Unit 2 under a name of its own, beside the Skipper's unit 1: both go,
/// and the program's output is unit 2's coil.
#[test]
fn a_second_unit_at_the_skippers_host_is_deployed_as_its_own_device() {
    let map = "device second modbus-tcp 192.168.33.70 unit=2\nout pump bool second coil:0 safe=false\nin  go bool sim\n";
    let main = "PROGRAM first_time\nVAR_INPUT\n  go : BOOL;\nEND_VAR\nVAR_OUTPUT\n  pump : BOOL;\nEND_VAR\npump := go;\nEND_PROGRAM\n";
    let mut r = Rig::new(PRESS, &[("main.st", main), (helmsman_project::IO_MAP, map)]);
    r.p().deploy();
    r.steps(80);
    assert!(matches!(r.deploy(), Deploy::Done(_)), "{:?}", r.deploy());
    r.only_what_was_replayed("a second unit");
    let list = lines_of(&r.sk.view.io_map);
    for want in [
        "device press modbus-tcp 192.168.33.70 unit=1",
        "out valve bool press coil:0",
        "device second modbus-tcp 192.168.33.70 unit=2",
    ] {
        assert!(list.iter().any(|l| l == want), "`{want}`: {list:?}");
    }
    assert!(
        list.iter().any(|l| l.starts_with("out pump bool second coil:0")),
        "{list:?}"
    );
}

// ---- what the mutants of ff563a76 got through ----

/// The address a scan gave a device named by its identity is part of what
/// the deploy fixed: a scan that finds it elsewhere meanwhile changes
/// nothing that goes. Either the list replayed is sent, or nothing.
#[test]
fn a_device_a_scan_finds_elsewhere_meanwhile_changes_nothing_sent() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let map = "device IO device:moxa-iologik-e1213 cip=991:515:0x2a629eae\nin  light_switch bool IO ch:DI-00\nout lamp_on bool sim\n";
    let p = &mut v.projects;
    make(
        &b,
        &jar,
        p,
        "first_time",
        &[
            ("main.st", MAIN_ST),
            (helmsman_project::IO_MAP, map),
            ("moxa-iologik-e1213.device", PROFILE),
        ],
    );
    let found = |host: &str| vec![("cip=991:515:0x2a629eae".to_string(), host.to_string())];
    p.node_map = Some(DRIVE.into());
    p.to_node = true;
    p.found_hosts = found("192.168.33.60");
    p.deploy();
    let mut replayed = None;
    let mut sent = None;
    for _ in 0..40 {
        for q in p.poll() {
            if q.call.on_node() {
                sent = sent.or(Some(q));
                continue;
            }
            let a = b.send(&jar, &q);
            if is_replay(&q) {
                assert_eq!(a.status, 201, "setup: {}", a.body);
                let body: Json = serde_json::from_slice(q.body.as_deref().unwrap()).unwrap();
                replayed = body["io_map"].as_str().map(str::to_string);
                // The next scan answers before the replay does.
                p.found_hosts = found("192.168.33.61");
            }
            p.answer(q.call, &a);
        }
    }
    let replayed = replayed.unwrap_or_else(|| panic!("setup: replayed: {:?}", p.deploy));
    assert!(replayed.contains("192.168.33.60"), "setup: {replayed}");
    if let Some(q) = sent {
        assert_eq!(
            skipper_names::checked_text(&q),
            replayed,
            "the list sent is the one replayed"
        );
    } else {
        assert!(!p.deploy.busy(), "{:?}", p.deploy);
    }
}

/// Saved, with the text back before the page next looks: no edit is left
/// to see, so it is the save that ends the deploy.
#[test]
fn a_save_whose_text_is_back_before_the_page_looks_ends_the_deploy() {
    for (when, hold) in &BEFORE_THE_SAVE[..2] {
        let case = format!("saved {when}, the text back at once");
        let mut r = Rig::recording();
        r.deploy_until(*hold);
        r.p().open_file("main.st");
        r.p().current_mut().unwrap().text = second();
        r.p().save();
        r.p().current_mut().unwrap().text = MAIN_ST.into();
        r.late(*hold);
        r.nothing_sent(&case);
        r.not_busy(&case);
        assert!(r.reason(&case).to_lowercase().contains("chang"), "{case}");
    }
}

// ---- J2: the replay was of this program and these settings ----

/// The recording's project with a `project.settings`.
fn with_settings() -> Rig {
    Rig::new(
        &recorded(),
        &[
            ("main.st", MAIN_ST),
            (helmsman_project::IO_MAP, MAP_IO),
            ("moxa-iologik-e1213.device", PROFILE),
            ("project.settings", "author Nick\n"),
        ],
    )
}

/// A box that does not say which program and settings it replayed is
/// older: refused. One that says others has another copy of the project.
#[test]
fn a_replay_of_another_program_or_other_settings_sends_nothing() {
    fn without(j: &mut Json, key: &str) {
        j.as_object_mut().unwrap().remove(key);
    }
    let older: [Altered; 3] = [
        ("no program_sha256", |j| without(j, "program_sha256")),
        ("a null program_sha256", |j| j["program_sha256"] = Json::Null),
        ("no settings_sha256", |j| without(j, "settings_sha256")),
    ];
    for (case, alter) in older {
        let why = refused_with(case, alter);
        assert!(
            why.contains("box") && why.contains("updat"),
            "{case}: the box needs updating: {why}"
        );
    }
    let other: [Altered; 3] = [
        ("another program", |j| {
            j["program_sha256"] = "0".repeat(64).into();
        }),
        ("a number", |j| j["program_sha256"] = 7.into()),
        ("settings the project does not have", |j| {
            j["settings_sha256"] = "0".repeat(64).into();
        }),
    ];
    let lost: [Altered; 2] = [
        ("settings the box does not have", |j| {
            j["settings_sha256"] = Json::Null;
        }),
        ("other settings", |j| {
            j["settings_sha256"] = "0".repeat(64).into();
        }),
    ];
    let said = other
        .into_iter()
        .map(|(case, alter)| (case, refused_with(case, alter)))
        .chain(
            lost.into_iter()
                .map(|(case, alter)| (case, refused_on(with_settings(), case, alter))),
        );
    for (case, why) in said {
        assert!(
            why.contains("box") && why.contains("differ"),
            "{case}: the box's copy differs: {why}"
        );
    }
}

/// The real thing, nothing altered: a file changed on the box (not by this
/// page) after the deploy began and before the box replays it. The page
/// holds the text it fixed, and the box replayed another.
#[test]
fn a_file_changed_on_the_box_before_the_replay_sends_nothing() {
    for (file, text) in [
        ("main.st", second()),
        ("project.settings", "program first_time scan_ms=50\n".to_string()),
        (
            "block.st",
            "FUNCTION_BLOCK Extra\nEND_FUNCTION_BLOCK\n".to_string(),
        ),
    ] {
        let case = format!("{file} changed on the box");
        let mut r = Rig::recording();
        r.deploy_until(is_check);
        let put = PReq::json(
            crate::box_projects::PCall::List,
            "PUT",
            format!("/api/projects/first_time/files/{file}"),
            &serde_json::json!({ "text": text }),
        );
        let a = r.b.send(&r.jar, &put);
        assert_eq!(a.status, 200, "setup: {case}: {}", a.body);
        r.late(is_check);
        assert_eq!(
            r.sk.replays.iter().map(|x| x.status).collect::<Vec<_>>(),
            [201],
            "setup: {case}: {:?}",
            r.deploy()
        );
        r.nothing_sent(&case);
        r.not_busy(&case);
        let why = r.reason(&case).to_lowercase();
        assert!(
            why.contains("box") && why.contains("differ"),
            "{case}: the box's copy differs: {why}"
        );
    }
}

/// Several files: the Skipper is sent them joined byte for byte as written
/// here, and the box says that is what it replayed.
#[test]
fn the_files_the_skipper_gets_are_the_ones_the_box_says_it_replayed() {
    let block = "FUNCTION_BLOCK Follow\nVAR_INPUT\n  i : BOOL;\nEND_VAR\nVAR_OUTPUT\n  q : BOOL;\nEND_VAR\nq := i;\nEND_FUNCTION_BLOCK";
    let main = MAIN_ST.replace(
        "END_VAR\nlamp_on := light_switch;",
        "END_VAR\nVAR\n  f : Follow;\nEND_VAR\nf(i := light_switch);\nlamp_on := f.q;",
    );
    let mut r = Rig::new(
        &recorded(),
        &[
            ("block.st", block),
            ("main.st", &main),
            ("Test_lamp.st", "PROGRAM test_lamp\nEND_PROGRAM\n"),
            (helmsman_project::IO_MAP, MAP_IO),
            ("moxa-iologik-e1213.device", PROFILE),
        ],
    );
    let on_box = |f: &str| {
        r.b.json(&format!("/api/projects/first_time/files/{f}"))["text"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let (block, main) = (on_box("block.st"), on_box("main.st"));
    let between = if block.ends_with('\n') { "" } else { "\n" };
    let joined = format!("{block}{between}{main}");
    r.press_deploy();
    r.steps(80);
    assert!(matches!(r.deploy(), Deploy::Done(_)), "{:?}", r.deploy());
    assert_eq!(r.sk.view.module.as_ref().unwrap().source, joined, "what it got");
    let said = &r.sk.replays.last().unwrap().said;
    assert_eq!(
        said["program_sha256"],
        crate::node_api_tests::sha256(&joined).as_str(),
        "what the box replayed: {said}"
    );
    assert_eq!(said.get("settings_sha256"), Some(&Json::Null), "{said}");
}

// ---- J6: what the sheet showed is what goes ----

/// Something else is so once the sheet is up: what, how, and the words of
/// the line that then says it changed.
type Since = (&'static str, fn(&mut Rig), &'static [&'static str]);

/// The sheet is up, `since` happens, and Deploy is pressed on what it
/// showed: nothing is sent, and the sheet is up again, saying so.
#[track_caller]
fn shown_again((what, since, words): Since) -> Rig {
    let mut r = with_settings();
    r.h.press("code deploy");
    r.steps(12);
    r.h.frame(vec![]);
    assert!(
        r.h.app.chrome.rect("deploy sheet deploy").is_some(),
        "setup: {what}"
    );
    r.sk.replays.clear();
    let at = r.h.rect("deploy sheet deploy").center();
    since(&mut r);
    r.h.click(at);
    r.steps(40);
    r.h.frame(vec![]);
    r.nothing_sent(what);
    r.not_busy(what);
    assert!(
        r.h.app.chrome.rect("deploy sheet").is_some(),
        "{what}: the sheet is up again: {:?}",
        r.deploy()
    );
    let lines = sheet_lines(&r.h);
    assert!(
        lines.iter().any(|l| {
            let low = l.to_lowercase();
            low.contains("chang") && words.iter().all(|w| low.contains(w))
        }),
        "{what}: one line says it changed, with {words:?}: {lines:?}"
    );
    r
}

fn typed(r: &mut Rig, file: &str, text: &str) {
    r.p().open_file(file);
    r.p().current_mut().unwrap().text = text.into();
}

/// The program, the map, the Skipper's list and the settings, changed
/// between the sheet and Deploy.
#[test]
fn what_changed_since_the_sheet_is_shown_before_anything_goes() {
    let cases: [Since; 4] = [
        ("the program", |r| typed(r, "main.st", &second()), &["program"]),
        (
            "the map",
            |r| {
                let map = format!("{MAP_IO}in  spare bool IO ch:DI-01\n");
                typed(r, helmsman_project::IO_MAP, &map);
            },
            &["i/o list"],
        ),
        (
            "the settings",
            |r| typed(r, "project.settings", "author Jen\n"),
            &["settings"],
        ),
        (
            "the Skipper's list",
            |r| {
                let list = recorded().replace("in  moving   bool drive in:0.1\n", "");
                r.sk.view.io_map.clone_from(&list);
                r.h.bv().state.io_map = Some(list);
            },
            &["skipper", "i/o list"],
        ),
    ];
    for case in cases {
        let _ = shown_again(case);
    }
}

/// The Skipper's scan time as it reports it, another since the sheet.
#[test]
fn another_scan_time_since_the_sheet_is_shown_before_anything_goes() {
    let case: Since = (
        "the Skipper's scan time",
        |r| {
            r.sk.view.module.as_mut().unwrap().scan_ms = 20.0;
            step(&r.b, &r.jar, &mut r.sk, &mut r.h);
        },
        &["scan"],
    );
    let r = shown_again(case);
    let lines = sheet_lines(&r.h);
    assert!(
        lines
            .iter()
            .any(|l| l.contains("Skipper") && l.contains(" 20 ms")),
        "the new one is shown: {lines:?}"
    );
}

/// The deploy's own replay comes out otherwise than the sheet's.
#[test]
fn a_replay_that_differs_from_the_sheets_is_shown_before_anything_goes() {
    let cases: [Since; 3] = [
        (
            "an input simulated now",
            |r| {
                r.sk.alter_replay = Some(|j| {
                    j["stand_ins"] = serde_json::json!(["guard_closed", "light_switch"]);
                });
            },
            &["guard_closed"],
        ),
        (
            "an input simulated no more",
            |r| {
                r.sk.alter_replay = Some(|j| {
                    j["stand_ins"] = serde_json::json!([]);
                    j["recorded_inputs"] = serde_json::json!(["light_switch"]);
                });
            },
            &["light_switch"],
        ),
        (
            "an input recorded now",
            |r| {
                r.sk.alter_replay = Some(|j| {
                    j["recorded_inputs"] = serde_json::json!(["start_button"]);
                });
            },
            &["start_button"],
        ),
    ];
    for case in cases {
        let _ = shown_again(case);
    }
}

/// Shown again, the new facts are what Deploy then sends.
#[test]
fn deploy_on_the_sheet_shown_again_sends_the_new_program() {
    let case: Since = ("the program", |r| typed(r, "main.st", &second()), &["program"]);
    let mut r = shown_again(case);
    r.sk.replays.clear();
    r.h.press("deploy sheet deploy");
    r.steps(80);
    r.only_what_was_replayed("shown again");
    assert!(matches!(r.deploy(), Deploy::Done(_)), "{:?}", r.deploy());
    assert_eq!(r.sk.view.module.as_ref().unwrap().source, second());
}

// ---- J9 and H10: a Skipper's sheet compares with the Skipper ----

/// `word` as a word of `line`, case aside.
fn has_word(line: &str, word: &str) -> bool {
    line.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .any(|w| w.eq_ignore_ascii_case(word))
}

/// Nothing the sheet says is about the box's program (`conveyor`, whose
/// output is `lamp`) or compares with it.
#[track_caller]
fn nothing_of_the_boxs(r: &Rig, case: &str) -> Vec<String> {
    let lines = sheet_lines(&r.h);
    for l in &lines {
        let low = l.to_lowercase();
        for said in [
            "box already runs",
            "program the box runs",
            "ran the same",
            "outputs differ",
            "output differs",
        ] {
            assert!(!low.contains(said), "{case}: `{said}`: {l:?}");
        }
        for name in ["conveyor", "lamp"] {
            assert!(!has_word(l, name), "{case}: the box's {name}: {l:?}");
        }
    }
    assert!(
        r.h.app.chrome.rect("deploy sheet same").is_none(),
        "{case}: the box's `same`"
    );
    lines
}

fn opened_sheet(r: &mut Rig) {
    r.h.press("code deploy");
    r.steps(12);
    r.h.frame(vec![]);
    assert!(
        r.h.app.chrome.rect("deploy sheet").is_some(),
        "setup: the sheet is up: {:?}",
        r.deploy()
    );
}

/// The box runs `conveyor`, the Skipper [`OLD`] (which drives `enable`),
/// and the project drives `lamp_on`: the outputs that change are the
/// Skipper's. Deployed, the same sheet says none do.
#[test]
fn a_skippers_sheet_compares_with_what_the_skipper_runs() {
    let mut r = Rig::recording();
    opened_sheet(&mut r);
    let lines = nothing_of_the_boxs(&r, "another program on the Skipper");
    let outputs = text_in(&r.h, "deploy sheet outputs");
    for name in ["lamp_on", "enable"] {
        assert!(has_word(&outputs, name), "{name} changes: {outputs:?}: {lines:?}");
    }
    r.h.press("deploy sheet cancel");
    r.steps(4);
    r.press_deploy();
    r.steps(80);
    assert!(matches!(r.deploy(), Deploy::Done(_)), "setup: {:?}", r.deploy());
    r.steps(6);
    opened_sheet(&mut r);
    let lines = nothing_of_the_boxs(&r, "the same program on the Skipper");
    if r.h.app.chrome.rect("deploy sheet outputs").is_some() {
        let outputs = text_in(&r.h, "deploy sheet outputs");
        for name in ["lamp_on", "enable"] {
            assert!(
                !has_word(&outputs, name),
                "{name} does not change: {outputs:?}: {lines:?}"
            );
        }
    }
}

/// The box runs the very project: that says nothing of the Skipper.
#[test]
fn a_skippers_sheet_never_says_the_box_already_runs_the_program() {
    let mut r = Rig::on(
        Bench::build(true),
        &recorded(),
        &[("main.st", WITH_PARAM), (helmsman_project::IO_MAP, PARAM_MAP)],
    );
    run_on_the_box(&r.b);
    r.steps(4);
    opened_sheet(&mut r);
    let _ = nothing_of_the_boxs(&r, "the box runs it");
    let outputs = text_in(&r.h, "deploy sheet outputs");
    assert!(
        has_word(&outputs, "lamp_on"),
        "the Skipper runs another program, so it changes: {outputs:?}"
    );
}

/// The Skipper's program cannot be read: no comparison at all, and the
/// sheet says why. It still shows what the replay did.
#[test]
fn a_skipper_whose_program_cannot_be_read_gets_no_comparison() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut sk = Skipper::new(Some(("first_time", OLD, State::Running)), &recorded());
    sk.view.check = Some(Check::default());
    sk.fail_source = true;
    let files = [
        ("main.st", MAIN_ST),
        (helmsman_project::IO_MAP, MAP_IO),
        ("moxa-iologik-e1213.device", PROFILE),
    ];
    let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(&files));
    h.app.chrome.show_code();
    let mut r = Rig { b, jar, sk, h };
    r.steps(10);
    opened_sheet(&mut r);
    let lines = nothing_of_the_boxs(&r, "unread");
    let shown: Vec<&String> =
        r.h.app
            .chrome
            .hits
            .iter()
            .map(|(k, _)| k)
            .filter(|k| {
                ["counts", "outputs", "diagram", "diff"]
                    .iter()
                    .any(|p| k.starts_with(&format!("deploy sheet {p}")))
            })
            .collect();
    assert_eq!(shown, Vec::<&String>::new(), "no comparison: {lines:?}");
    assert!(
        lines.iter().any(|l| {
            let low = l.to_lowercase();
            low.contains("skipper") && low.contains("could not be read")
        }),
        "it says so: {lines:?}"
    );
    assert!(r.h.app.chrome.rect("deploy sheet replay").is_some());
}

/// A real output the program drives that only the Skipper's list names:
/// the project's io.map says nothing of it, so the sheet does.
#[test]
fn the_sheet_lists_the_real_outputs_only_the_skippers_list_names() {
    let drives = MAIN_ST
        .replace("  lamp_on : BOOL;\n", "  lamp_on : BOOL;\n  vmax : INT;\n")
        .replace("END_PROGRAM", "vmax := 5;\nEND_PROGRAM");
    for (main, listed) in [(drives.as_str(), true), (MAIN_ST, false)] {
        let mut r = Rig::new(
            &recorded(),
            &[
                ("main.st", main),
                (helmsman_project::IO_MAP, MAP_IO),
                ("moxa-iologik-e1213.device", PROFILE),
            ],
        );
        opened_sheet(&mut r);
        let lines = sheet_lines(&r.h);
        assert_eq!(
            lines
                .iter()
                .any(|l| has_word(l, "vmax") && has_word(l, "drive") && l.contains("Skipper")),
            listed,
            "one line with vmax, its device and the Skipper: {lines:?}"
        );
    }
}

// ---- J7: the sheet says no more than the modules ran ----

/// A window of 30 s in which the program ran for 2 s, or not at all: the
/// sheet never says 30 s were replayed. With nothing recorded it speaks of
/// no recorded values.
#[test]
fn the_sheet_never_says_more_was_replayed_than_the_modules_ran() {
    fn window(j: &mut Json, ms: u64) {
        j["start_ms"] = 0.into();
        j["end_ms"] = ms.into();
        j["window_ms"] = ms.into();
    }
    // The same window, run whole: there the sheet does say 30 s.
    let whole = sheet_with(|j| window(j, 30_000), SIZES[0]);
    let said = replay_words(&whole.h);
    assert!(said.contains("30 s"), "setup: a window it ran for: {said:?}");
    let cases: [Altered; 3] = [
        ("a fault after 2 s", |j| {
            window(j, 30_000);
            j["faults"] = serde_json::json!([{"at_ms": 2000, "module": "first_time",
                "fault": {"kind": "division_by_zero", "line": 9,
                    "text": "line 9: integer division by zero"}}]);
        }),
        ("the program never ran", |j| {
            window(j, 30_000);
            j["every_module_ran"] = false.into();
        }),
        ("nothing recorded", |j| {
            window(j, 0);
            j["recorded_inputs"] = serde_json::json!([]);
        }),
    ];
    for (case, alter) in cases {
        let r = sheet_with(alter, SIZES[0]);
        let lines = sheet_lines(&r.h).join(" ");
        assert!(
            !lines.contains("30 s") && !lines.contains("30.0 s"),
            "{case}: it did not run for 30 s: {lines:?}"
        );
        if case == "nothing recorded" {
            assert!(
                !lines.to_lowercase().contains("recorded values"),
                "{case}: {lines:?}"
            );
        }
    }
}

// ---- L1: an input with no value for part of the recording ----
//
// `partial_inputs` (sorted) names the stand-ins that had a value for part
// of the window and not all of it: after a restart, a reload or a loss.

#[test]
fn the_sheet_says_which_inputs_had_no_value_for_part_of_the_recording() {
    let r = sheet_with(
        |j| {
            j["stand_ins"] = serde_json::json!(["guard_closed", "level"]);
            j["partial_inputs"] = serde_json::json!(["level"]);
        },
        SIZES[0],
    );
    let words = replay_words(&r.h);
    let low = words.to_lowercase();
    let at = low
        .find("no value for part of the recording")
        .unwrap_or_else(|| panic!("it says so: {words:?}"));
    let sentence = low[..at].rfind(". ").map_or(0, |k| k + 2);
    let end = low[at..].find('.').map_or(low.len(), |k| at + k);
    let said = &low[sentence..end];
    assert!(
        has_word(said, "level") && !has_word(said, "guard_closed"),
        "`level` alone had a value for part of it: {said:?}"
    );
    let r = sheet_with(
        |j| {
            j["stand_ins"] = serde_json::json!(["guard_closed"]);
            j["partial_inputs"] = serde_json::json!([]);
        },
        SIZES[0],
    );
    let words = replay_words(&r.h);
    assert!(
        !words.to_lowercase().contains("part of the recording"),
        "none did: {words:?}"
    );
}

/// A box that does not say which inputs those are is an older one.
#[test]
fn a_replay_that_does_not_say_which_inputs_were_partial_sends_nothing() {
    let cases: [Altered; 2] = [
        ("no partial_inputs", |j| {
            j.as_object_mut().unwrap().remove("partial_inputs");
        }),
        ("partial_inputs that are no list", |j| {
            j["partial_inputs"] = "none".into();
        }),
    ];
    for (case, alter) in cases {
        let why = refused_with(case, alter);
        assert!(
            why.contains("box") && why.contains("updat"),
            "{case}: the box needs updating: {why}"
        );
    }
}

// ---- J11: what ends a deploy, and what it may say ----

fn is_save(q: &PReq) -> bool {
    q.method == "PUT" && q.url.starts_with("/api/projects/first_time/files/")
}

fn is_layout_read(q: &PReq) -> bool {
    q.method == "GET" && q.url == "/api/projects/first_time/files/diagram.layout"
}

fn is_block_read(q: &PReq) -> bool {
    q.method == "GET" && q.url == "/api/projects/first_time/files/block.st"
}

/// `first_time` opened again with `file` on the box and its read, which
/// `read` picks, still out; the other files are there.
fn opened_without(file: &str, text: &str, read: fn(&PReq) -> bool) -> Rig {
    let mut r = Rig::recording();
    let put = PReq::json(
        crate::box_projects::PCall::List,
        "PUT",
        format!("/api/projects/first_time/files/{file}"),
        &serde_json::json!({ "text": text }),
    );
    let a = r.b.send(&r.jar, &put);
    assert_eq!(a.status, 200, "setup: {}", a.body);
    r.p().open_project("other");
    r.steps(4);
    r.sk.hold = Some(read);
    r.p().open_project("first_time");
    r.steps(8);
    r.sk.hold = None;
    assert_eq!(r.sk.late.len(), 1, "setup: {file}'s read is out");
    assert!(
        r.p().open.as_ref().unwrap().bufs["main.st"].loaded,
        "setup: the others are read"
    );
    r
}

/// A file the Skipper is sent nothing of is still being read: the deploy
/// goes on, and the file arriving in the middle of it ends nothing.
#[test]
fn a_file_still_loading_that_a_deploy_does_not_need_ends_nothing() {
    for (when, hold) in &BEFORE_THE_SAVE[..2] {
        let case = format!("diagram.layout read {when}");
        let mut r = opened_without("diagram.layout", "# a layout\n", is_layout_read);
        r.p().deploy();
        r.hold_next(*hold);
        answer_late(&mut r.sk, &mut r.h, is_layout_read);
        r.steps(3);
        assert!(r.deploy().busy(), "{case}: it goes on: {:?}", r.deploy());
        r.late(*hold);
        r.steps(60);
        assert!(matches!(r.deploy(), Deploy::Done(_)), "{case}: {:?}", r.deploy());
        r.only_what_was_replayed(&case);
    }
}

/// One it does need: it waits and sends it, or it refuses by name. Never
/// without it.
#[test]
fn a_deploy_that_needs_a_file_still_loading_waits_or_says_so() {
    let block = "FUNCTION_BLOCK Follow\nVAR_INPUT\n  i : BOOL;\nEND_VAR\nEND_FUNCTION_BLOCK\n";
    let mut r = opened_without("block.st", block, is_block_read);
    r.p().deploy();
    r.steps(10);
    r.nothing_sent("block.st is not read yet");
    if r.deploy().busy() {
        r.late(is_block_read);
        r.steps(60);
        assert!(matches!(r.deploy(), Deploy::Done(_)), "{:?}", r.deploy());
        let source = &r.sk.view.module.as_ref().unwrap().source;
        assert!(source.contains("FUNCTION_BLOCK Follow"), "{source}");
    } else {
        let why = r.reason("block.st is not read yet");
        assert!(why.contains("block.st"), "it says which: {why}");
    }
}

/// Saved, typed on, then deployed with that save still out: the deploy's
/// save of the later text comes after it, and is its own as much as a
/// first one.
#[test]
fn a_second_save_of_the_deploys_own_ends_nothing() {
    let mut r = Rig::recording();
    let first = MAIN_ST.replace("light_switch;", "FALSE;");
    r.p().open_file("main.st");
    r.p().current_mut().unwrap().text = first;
    r.sk.hold = Some(is_save);
    r.p().save();
    r.steps(3);
    assert_eq!(r.sk.late.len(), 1, "setup: the first save is out");
    r.p().current_mut().unwrap().text = second();
    r.p().deploy();
    r.steps(2);
    r.sk.hold = None;
    while r.sk.late.iter().any(|(q, _)| is_save(q)) {
        answer_late(&mut r.sk, &mut r.h, is_save);
        r.steps(4);
    }
    r.steps(80);
    assert!(matches!(r.deploy(), Deploy::Done(_)), "{:?}", r.deploy());
    r.only_what_was_replayed("a second own save");
    assert_eq!(r.sk.view.module.as_ref().unwrap().source, second());
}

type Act = fn(&mut Rig);

/// "Nothing was sent" only while nothing was. Once the Skipper was asked
/// to check the list, its list and program are known to be as they were,
/// and that is what may be said.
#[test]
fn nothing_was_sent_is_said_only_when_nothing_was() {
    let ends: [(&str, Act); 3] = [
        ("typing", |r| typed(r, "main.st", &second())),
        ("another project", |r| r.p().open_project("other")),
        ("start over", |r| r.p().start_over()),
    ];
    for (k, (when, hold)) in BEFORE_THE_SAVE.into_iter().enumerate() {
        for (what, act) in ends {
            let case = format!("{what} {when}");
            let mut r = Rig::recording();
            r.deploy_until(hold);
            act(&mut r);
            r.steps(4);
            let why = r.reason(&case).to_lowercase();
            if k < 2 {
                assert_eq!(r.sk.writes, [], "setup: {case}: nothing was sent");
            } else {
                assert_eq!(r.sk.writes.len(), 1, "setup: {case}: the check was asked");
                assert!(
                    !why.contains("nothing was sent"),
                    "{case}: its check was sent: {why}"
                );
                assert!(
                    why.contains("nothing on the skipper was changed"),
                    "{case}: what is known: {why}"
                );
            }
            r.late(hold);
        }
    }
}

/// A point on a device the io.map has no line for: refused by name.
#[test]
fn a_point_on_an_undeclared_device_is_refused_by_name() {
    let map = format!("{MAP_IO}in  part bool ghost di:0\n");
    for point_used in [false, true] {
        let main = if point_used {
            MAIN_ST
                .replace(
                    "  light_switch : BOOL;\n",
                    "  light_switch : BOOL;\n  part : BOOL;\n",
                )
                .replace(":= light_switch", ":= light_switch AND part")
        } else {
            MAIN_ST.to_string()
        };
        let m = crate::skipper_map::for_skipper(
            Some(&map),
            &recorded(),
            &|s| (s == "moxa-iologik-e1213").then(|| PROFILE.to_string()),
            &|_| None,
        );
        assert!(
            m.refused.iter().any(|r| {
                let low = r.to_lowercase();
                has_word(r, "part") && has_word(r, "ghost") && low.contains("not declared")
            }),
            "names both and says it is not declared: {:?} {:?}",
            m.refused,
            m.notes
        );
        let mut r = Rig::new(
            &recorded(),
            &[
                ("main.st", &main),
                (helmsman_project::IO_MAP, &map),
                ("moxa-iologik-e1213.device", PROFILE),
            ],
        );
        r.p().deploy();
        r.steps(40);
        r.nothing_sent("an undeclared device");
        r.not_busy("an undeclared device");
    }
}

/// A project of blocks alone has no program: that is what is said.
#[test]
fn a_project_with_no_program_says_there_is_none_ready_to_send() {
    let block = "FUNCTION_BLOCK Follow\nVAR_INPUT\n  i : BOOL;\nEND_VAR\nEND_FUNCTION_BLOCK\n";
    let mut r = Rig::new(
        &recorded(),
        &[("main.st", block), (helmsman_project::IO_MAP, SIMS)],
    );
    r.p().deploy();
    r.steps(40);
    r.nothing_sent("no program");
    r.not_busy("no program");
    let why = r.reason("no program");
    assert!(why.to_lowercase().contains("no program ready to send"), "{why}");
}

/// The Skipper's scan time is what it reports, never a number the page
/// has; with none reported, the sheet says it could not be read.
#[test]
fn the_sheet_uses_the_scan_time_the_skipper_reports() {
    for (reported, says, not) in [(20.0, Some((" 20 ms", " 2 ms")), " 10 ms"), (2.0, None, " 10 ms")] {
        let mut r = Rig::new(
            &recorded(),
            &[("main.st", MAIN_ST), (helmsman_project::IO_MAP, SIMS)],
        );
        r.sk.view.module.as_mut().unwrap().scan_ms = reported;
        r.sk.cut_stream = true;
        r.steps(10);
        opened_sheet(&mut r);
        let lines = sheet_lines(&r.h);
        let scan: Vec<&String> = lines
            .iter()
            .filter(|l| l.to_lowercase().contains("scan") && l.contains(" ms"))
            .collect();
        match says {
            Some((skipper, replay)) => assert!(
                scan.iter().any(|l| l.contains("Skipper")
                    && l.contains(skipper)
                    && l.contains(replay)
                    && !l.contains(not)),
                "{reported} ms reported: {lines:?}"
            ),
            None => assert!(scan.is_empty(), "the same: {scan:?}"),
        }
    }
    let b = Bench::new();
    let jar = Jar::default();
    let mut sk = Skipper::new(None, &recorded());
    sk.view.check = Some(Check::default());
    let files = [("main.st", MAIN_ST), (helmsman_project::IO_MAP, SIMS)];
    let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(&files));
    h.app.chrome.show_code();
    let mut r = Rig { b, jar, sk, h };
    r.steps(10);
    opened_sheet(&mut r);
    let lines = sheet_lines(&r.h);
    assert!(
        lines.iter().any(|l| {
            let low = l.to_lowercase();
            l.contains("Skipper") && low.contains("scan time") && low.contains("could not be read")
        }),
        "no scan time is reported: {lines:?}"
    );
}

/// The list is saved and the Skipper restarting. What the page's module
/// editor holds meanwhile is not the program that goes: the copy fixed at
/// the start is.
#[test]
fn the_program_sent_after_the_save_is_the_one_fixed_at_the_start() {
    let mut r = Rig::recording();
    r.press_deploy();
    until_saved(&mut r);
    if let Some(m) = r.p().module.as_mut() {
        m.text = second();
    }
    r.p().track_module("first_time", &second());
    r.steps(80);
    the_pair_is_whole(&mut r, "the editor changed meanwhile");
    assert_eq!(r.sk.view.module.as_ref().unwrap().source, MAIN_ST);
}

// ---- H4, H5: what the Skipper's own compile and layout make of it ----

/// `line` (a located variable or a use of one) in [`MAIN_ST`].
fn with_located(line: &str, body: &str) -> String {
    MAIN_ST.replace(
        "END_VAR\nlamp_on := light_switch;",
        &format!(
            "END_VAR\nVAR\n  w : INT;\n  x : BOOL;\n  {line}\nEND_VAR\n{body}\nlamp_on := light_switch;"
        ),
    )
}

/// [`Rig`] of `main` with `settings`, which the box builds and takes.
fn located(main: &str, settings: &str) -> Rig {
    let r = Rig::new(
        &recorded(),
        &[
            ("main.st", main),
            (helmsman_project::IO_MAP, SIMS),
            ("project.settings", settings),
        ],
    );
    box_wants_a_replay(&r.b, &r.jar);
    r
}

/// The box builds it with the 128 bytes of memory its settings give it;
/// this Skipper has 64. It is refused before anything is sent, so never
/// after the list is saved. The last word that fits goes, whatever the
/// settings' size.
#[test]
fn a_program_the_skippers_compiler_refuses_is_refused_before_anything_is_sent() {
    for (address, fits) in [("%MW31", true), ("%MW32", false), ("%MW50", false)] {
        let main = with_located(&format!("far AT {address} : INT;"), "far := far + 1;");
        let mut r = located(&main, "program first_time m=128\n");
        r.p().deploy();
        r.steps(80);
        if fits {
            assert!(
                matches!(r.deploy(), Deploy::Done(_)),
                "{address}: {:?}",
                r.deploy()
            );
            r.only_what_was_replayed(address);
            continue;
        }
        r.nothing_sent(address);
        r.not_busy(address);
        let why = r.reason(address);
        assert!(
            why.contains("Skipper") && why.contains(address),
            "{address}: what the Skipper cannot compile: {why}"
        );
    }
}

/// The project's `i=` and `q=` move its located inputs and outputs on a
/// box and nowhere on a Skipper, so an output could be another one. Any
/// direct %I or %Q counts, with `AT` or without (K4).
#[test]
fn windows_and_located_io_together_are_refused_before_anything_is_sent() {
    let at_in = with_located("a AT %IX0.0 : BOOL;", "x := a;");
    let at_out = with_located("a AT %QX1.2 : BOOL;", "a := TRUE;");
    let direct_in = with_located("", "x := %IX0.3;");
    let direct_out = with_located("", "%QX0.1 := TRUE;");
    let rows = [
        (&at_in, "program first_time i=4+8\n", "%IX0.0"),
        (&at_out, "program first_time q=2+4\n", "%QX1.2"),
        (&direct_in, "program FIRST_TIME i=4+8\n", "%IX0.3"),
        (&direct_out, "program first_time scan_ms=10 q=2+4\n", "%QX0.1"),
        (&at_out, "program first_time i=4+8 q=0+32\n", "%QX1.2"),
        (&at_out, "program first_time i=4+8\n", "%QX1.2"),
    ];
    for (main, settings, address) in rows {
        let case = format!("{address} with {settings}");
        let mut r = located(main, settings);
        r.p().deploy();
        r.steps(80);
        r.nothing_sent(&case);
        r.not_busy(&case);
        let why = r.reason(&case);
        assert!(
            why.contains("Skipper")
                && why.contains(address)
                && (why.contains("project settings") || why.contains("project.settings")),
            "{case}: the address, the settings and the Skipper: {why}"
        );
    }
}

/// Windows with no located I/O stop nothing: an address in a comment or a
/// string is none, and neither is memory.
#[test]
fn windows_with_no_located_io_stop_nothing() {
    for main in [
        MAIN_ST.to_string(),
        MAIN_ST.replace("lamp_on :=", "(* was AT %QX0.0 *)\nlamp_on :="),
        with_located("n AT %MW2 : INT;", "n := n + 1;"),
    ] {
        let mut r = located(&main, "program first_time i=4+8 q=2+4\n");
        r.p().deploy();
        r.steps(80);
        assert!(matches!(r.deploy(), Deploy::Done(_)), "{main}: {:?}", r.deploy());
        r.only_what_was_replayed(&main);
    }
}

/// Located I/O with no windows goes, and the sheet says the replay does
/// not check those addresses on the Skipper. Only then.
#[test]
fn the_sheet_says_the_replay_does_not_check_located_io_on_the_skipper() {
    for (main, address) in [
        (with_located("a AT %QX1.2 : BOOL;", "a := TRUE;"), Some("%QX1.2")),
        (with_located("", "x := %IX0.3;"), Some("%IX0.3")),
        (with_located("n AT %MW2 : INT;", "n := n + 1;"), None),
        (MAIN_ST.to_string(), None),
    ] {
        let mut r = located(&main, "author Nick\n");
        opened_sheet(&mut r);
        let lines = sheet_lines(&r.h);
        let said = lines.iter().find(|l| l.to_lowercase().contains("does not check"));
        match address {
            Some(a) => assert!(
                said.is_some_and(|l| l.contains(a) && l.contains("Skipper")),
                "{a}: {lines:?}"
            ),
            None => assert!(said.is_none(), "{main}: {said:?}"),
        }
    }
}

// ---- K2: a refused program, and one that is not kept ----

/// What the page says of a deploy that did not end well, on the canvas
/// and as its reason.
fn all_said(r: &mut Rig, case: &str) -> String {
    let why = r.reason(case);
    r.h.wait(0.3);
    let block =
        r.h.app
            .chrome
            .rect("deploy refused")
            .map_or_else(String::new, |_| text_in(&r.h, "deploy refused"));
    format!("{why} {block}")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// What no page says once the Skipper was sent something and the result
/// is not a plain refusal before anything changed.
const FALSE_CLAIMS: [&str; 5] = [
    "keeps running",
    "still runs what it ran",
    "running its earlier program",
    "nothing on the skipper was changed",
    "nothing was sent",
];

/// The Skipper's list when it is the one `first_time` on [`SIMS`] makes,
/// so its deploy saves no list.
fn same_list() -> Rig {
    Rig::new(
        &recorded().replace(
            &format!(
                "{}\nin  start bool sim\nout running bool sim\n",
                crate::placeholders::HEADER
            ),
            SIMS,
        ),
        &[("main.st", MAIN_ST), (helmsman_project::IO_MAP, SIMS)],
    )
}

fn programs(r: &Rig) -> usize {
    r.sk.writes
        .iter()
        .filter(|(w, _)| matches!(w, Write::Program { .. }))
        .count()
}

/// The Skipper refuses the program (422) once it has dropped the one it
/// ran. It compiles that one again, stopped if it was, or cannot and is
/// faulted. The page never says it keeps running: it says what may have
/// become of it, and what it then read. (A saved list restarts it first,
/// so it runs then.)
#[test]
fn a_program_the_skipper_refuses_never_says_the_old_one_keeps_running() {
    for (list_saved, stopped, unrestorable) in [
        (false, false, false),
        (false, true, false),
        (false, false, true),
        (true, false, false),
        (true, false, true),
    ] {
        let case = format!("list saved {list_saved}, stopped {stopped}, old one lost {unrestorable}");
        let mut r = if list_saved { Rig::recording() } else { same_list() };
        if stopped {
            r.sk.view.module.as_mut().unwrap().state = State::Stopped;
            r.steps(4);
        }
        (r.sk.refuse_program, r.sk.unrestorable) = (true, unrestorable);
        r.p().deploy();
        r.steps(100);
        assert_eq!(programs(&r), 1, "setup: {case}: {:?}", r.deploy());
        assert_eq!(r.sk.restarts, usize::from(list_saved), "setup: {case}");
        r.not_busy(&case);
        let all = all_said(&mut r, &case);
        let low = all.to_lowercase();
        for claim in FALSE_CLAIMS {
            assert!(!low.contains(claim), "{case}: `{claim}`: {all:?}");
        }
        assert!(
            low.contains("refused") && low.contains("may have restarted") && low.contains("faulted"),
            "{case}: what may have become of the old one: {all:?}"
        );
        let read = [("running", !stopped && !unrestorable), ("stopped", stopped)];
        for (word, found) in read {
            assert_eq!(has_word(&all, word), found, "{case}: what it then read: {all:?}");
        }
    }
}

fn is_list_save(q: &PReq) -> bool {
    q.call.on_node() && q.method == "PUT" && q.url == "/api/io_map"
}

fn is_program(q: &PReq) -> bool {
    q.call.on_node() && q.method == "PUT" && q.url.starts_with("/api/modules/")
}

/// What the page says now of the deploy, as its state, its notice and the
/// block on the canvas.
fn said_now(r: &mut Rig) -> String {
    r.h.frame(vec![]);
    let mut all = match r.deploy() {
        Deploy::Failed(w) => w.clone(),
        _ => String::new(),
    };
    if let Some((n, _)) = &r.p().notice {
        all = format!("{all} {n}");
    }
    if r.h.app.chrome.rect("deploy refused").is_some() {
        all = format!("{all} {}", text_in(&r.h, "deploy refused"));
    }
    all.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A program or list write answered 503, 500 "the scan loop reported
/// nothing" or not at all may have been done, or be done later: the page
/// never says the Skipper runs what it ran. (Only that: how such a write
/// is settled waits for J0.)
#[test]
fn a_write_whose_result_is_not_known_never_says_the_old_program_still_runs() {
    let ways: [(&str, bool, Act, Act); 6] = [
        (
            "the program, 503",
            false,
            |r| r.sk.stuck_until = Some(f64::MAX),
            |_| (),
        ),
        (
            "the program, 500 as another screen's Stop took its place",
            false,
            |r| r.sk.stuck_until = Some(f64::MAX),
            |r| {
                use helmsman_nodecore::router::Control;
                r.sk.slot = Some(super::skipper_running_tests::Slot::Control(Control::Stop));
                r.sk.stuck_until = Some(0.0);
            },
        ),
        (
            "the program, no reply, done",
            false,
            |r| r.sk.no_reply = Some((is_program, true)),
            |_| (),
        ),
        (
            "the program, no reply, never got there",
            false,
            |r| r.sk.no_reply = Some((is_program, false)),
            |_| (),
        ),
        (
            "the list, no reply, saved",
            true,
            |r| r.sk.no_reply = Some((is_list_save, true)),
            |_| (),
        ),
        (
            "the list, no reply, never got there",
            true,
            |r| r.sk.no_reply = Some((is_list_save, false)),
            |_| (),
        ),
    ];
    for (case, list, before, sent) in ways {
        let mut r = if list { Rig::recording() } else { same_list() };
        let write: fn(&PReq) -> bool = if list { is_list_save } else { is_program };
        r.p().deploy();
        before(&mut r);
        for _ in 0..60 {
            if r.sk.calls.iter().any(write) {
                break;
            }
            r.steps(1);
        }
        assert!(
            r.sk.calls.iter().any(write),
            "setup: {case}: it was sent: {:?}",
            r.deploy()
        );
        let saves = |r: &Rig| {
            r.sk.writes
                .iter()
                .filter(|(w, _)| matches!(w, Write::Save(_)))
                .count()
        };
        if !list {
            assert_eq!(saves(&r), 0, "setup: {case}: only the program goes");
            assert_eq!(
                r.sk.slot.is_some(),
                r.sk.stuck_until.is_some(),
                "setup: {case}: a held write is in the slot"
            );
        }
        sent(&mut r);
        let mut seen: Vec<String> = Vec::new();
        for _ in 0..80 {
            r.steps(1);
            let now = said_now(&mut r);
            if seen.last() != Some(&now) {
                seen.push(now);
            }
        }
        for s in &seen {
            let low = s.to_lowercase();
            for claim in FALSE_CLAIMS {
                assert!(!low.contains(claim), "{case}: `{claim}`: {s:?}");
            }
        }
    }
}

/// It runs and could not be kept (202, `kept` false): never "deployed".
/// The page says it runs now and a restart runs the older one, as it does.
#[test]
fn a_program_that_runs_but_is_not_kept_is_never_called_deployed() {
    let mut r = Rig::recording();
    r.sk.keep_fails = true;
    r.press_deploy();
    r.steps(80);
    assert_eq!(
        r.sk.view.module.as_ref().unwrap().source,
        MAIN_ST,
        "setup: it runs: {:?}",
        r.deploy()
    );
    r.not_busy("not kept");
    assert!(!matches!(r.deploy(), Deploy::Done(_)), "{:?}", r.deploy());
    assert!(
        r.p().flash.as_ref().is_none_or(|f| f.word != "Deployed"),
        "{:?}",
        r.p().flash
    );
    let all = all_said(&mut r, "not kept");
    let low = all.to_lowercase();
    assert!(
        low.contains("runs now") && low.contains("restart") && low.contains("older"),
        "it runs now, and a restart runs the older one: {all:?}"
    );
    r.sk.back_at = Some(r.h.time);
    r.steps(6);
    assert_eq!(
        r.sk.view.module.as_ref().unwrap().source,
        OLD,
        "setup: and so it does"
    );
}
