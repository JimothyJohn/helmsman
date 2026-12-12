//! Round 3 of `skipper-wrong-unit` (the second review, of a8bd1afe,
//! 2026-11-30): what a refusal says when the project's device is one of
//! the Skipper's under the name of another (Q1), what the page says when
//! the Skipper stops answering after this deploy saved its list (Q2), a
//! project device under a Skipper device's name at another address is
//! refused whether or not the program uses its points (Q3), and a located
//! refusal's wording.

use super::*;

/// Whether `word` is in `text` as a whole word, in the case it is written.
fn has_exact(text: &str, word: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .any(|s| s == word)
}

/// Lower case, the typographic apostrophe made plain.
fn plain(text: &str) -> String {
    text.to_lowercase().replace('\u{2019}', "'")
}

/// Whether `text` has one of `any` (lower case), case aside.
fn says_any(text: &str, any: &[&str]) -> bool {
    let low = plain(text);
    any.iter().any(|w| low.contains(w))
}

/// What is wrong, if anything, with a deploy that must have been refused
/// before anything was sent or written: the Skipper sent nothing, io.map
/// as it was on the page and the box, the Skipper's list as it was, and
/// the deploy failed. Its words, when it did.
fn refused_with_nothing_done(
    b: &Bench,
    h: &mut Harness,
    sk: &Skipper,
    node: &str,
    map: &str,
) -> Result<String, String> {
    let wrote = writes(sk);
    if !wrote.is_empty() {
        return Err(format!("the Skipper was sent {wrote:?}"));
    }
    let page = text_of(&h.bv().projects, "io.map");
    let on_box = box_map(b, "first_time");
    if page != map || on_box != map {
        return Err(format!(
            "io.map was rewritten: on the page {page:?}, on the box {on_box}"
        ));
    }
    if sk.view.io_map != node {
        return Err(format!("the Skipper's list changed: {:?}", sk.view.io_map));
    }
    match h.bv().projects.deploy.clone() {
        Deploy::Failed(why) => Ok(why),
        other => Err(format!("not refused: {other:?}")),
    }
}

// ---- Q1. The project's device is the Skipper's under another name, and
// the Skipper has a different device of the project's name ----

/// What it is, the Skipper's list, the project's io.map, the project's
/// device name and the Skipper's name for that device, both as written.
type Renamed = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

const RENAMED: &[Renamed] = &[
    (
        "names with capitals",
        "device Rio_1 modbus-tcp 192.168.33.60 unit=1\nout valve bool Rio_1 coil:0\ndevice Conveyor_A modbus-tcp 192.168.33.70 unit=1\nin  gate bool Conveyor_A di:0\n",
        "device Conveyor_A modbus-tcp 192.168.33.60:502 unit=1\nin  seen bool Conveyor_A di:6\n",
        "Conveyor_A",
        "Rio_1",
    ),
    (
        "round 2's row: line is the Skipper's rio, which has its own line",
        "device rio modbus-tcp 192.168.33.60 unit=1\nout valve bool rio coil:0\nin  part bool rio di:0\ndevice line modbus-tcp 192.168.33.70 unit=1\nin  gate bool line di:0\n",
        "device line modbus-tcp 192.168.33.60:502 unit=1\nin  seen bool line di:6\n",
        "line",
        "rio",
    ),
];

/// The program uses only `valve` (a port with no line: the Skipper's), not
/// `seen`. Refused before anything is sent or written, through Deploy and
/// the sheet. The refusal names the project's device as the project wrote
/// it, names the Skipper's device it is by the Skipper's own name, says
/// the Skipper has a different device of the project's name and to give
/// the project's device another name; it never says "under that name"
/// (the project's device is the Skipper's under ANOTHER name), and never
/// gives the same-channel advice.
#[test]
fn the_skippers_device_under_another_name_beside_one_of_that_name_is_refused_naming_both_as_written() {
    let main = "PROGRAM main\nVAR_OUTPUT\n  valve : BOOL;\nEND_VAR\nvalve := TRUE;\nEND_PROGRAM\n";
    let mut wrong = Vec::new();
    for sheet in [false, true] {
        for (what, node, map, name, theirs) in RENAMED {
            let row = format!("## {what} (sheet: {sheet})");
            let b = Bench::new();
            let jar = Jar::default();
            let (mut h, mut sk) = checking_page(&b, &jar, node, Some(map), main);
            press_deploy(&b, &jar, &mut sk, &mut h, sheet);
            let why = match refused_with_nothing_done(&b, &mut h, &sk, node, map) {
                Ok(why) => why,
                Err(e) => {
                    wrong.push(format!("{row}: {e}"));
                    continue;
                }
            };
            let mut missing = Vec::new();
            if !has_exact(&why, name) {
                missing.push(format!("the project's device as written, {name:?}"));
            }
            let lowered = name.to_lowercase();
            if lowered != *name && has_exact(&why, &lowered) {
                missing.push(format!("not lower-cased ({lowered:?} is in it)"));
            }
            if !has_exact(&why, theirs) {
                missing.push(format!("the Skipper's name for it, {theirs:?}"));
            }
            if !says_any(&why, &["different device", "another device", "other device"]) {
                missing.push("that the Skipper has a different device of that name".into());
            }
            if !says_any(&why, &["another name", "rename", "other name"]) {
                missing.push("to give the project's device another name".into());
            }
            if plain(&why).contains("under that name") {
                missing.push("never \"under that name\"".into());
            }
            if let Some(w) = rewires(&why) {
                missing.push(format!("never {w:?}"));
            }
            if !missing.is_empty() {
                wrong.push(format!("{row}: the refusal lacks {}: {why}", missing.join(", ")));
            }
        }
    }
    none_wrong(&wrong, RENAMED.len() * 2);
}

// ---- Q2. The Skipper never answers again after this deploy saved its
// list ----

/// [`settle`] until the deploy is no longer under way, at most `rounds`
/// rounds of half a second of page time: whether it ended.
fn until_ended(b: &Bench, jar: &Jar, sk: &mut Skipper, h: &mut Harness, rounds: usize) -> bool {
    for _ in 0..rounds {
        if !h.bv().projects.deploy.busy() {
            return true;
        }
        step(b, jar, sk, h);
        h.wait(0.5);
    }
    !h.bv().projects.deploy.busy()
}

/// A new list checked and saved, then no answer at all, ever: the deploy
/// ends (here by two minutes of page time, however the page reads again),
/// the program is not sent, and the page says the list WAS saved and the
/// new program was NOT sent, and that the program the Skipper had stored
/// is what it has on the new list (stopped, since #761: a list save
/// restarts it, and no restart starts a program). Never "nothing more was
/// sent", which hides the save.
#[test]
fn a_skipper_silent_after_this_deploy_saved_its_list_is_said_to_have_the_list_and_not_the_program() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk) = checking_page(&b, &jar, BENCH, Some(PRESS), &program(PRESS));
    sk.bad_reads = Some(BadReads {
        after: Some("PUT /api/io_map".into()),
        status: 0,
        body: String::new(),
        times: usize::MAX,
        answered: 0,
    });
    h.bv().projects.deploy();
    let ended = until_ended(&b, &jar, &mut sk, &mut h, 240);
    let wrote = writes(&sk);
    let deploy = h.bv().projects.deploy.clone();
    assert!(
        wrote.iter().any(|w| w == "PUT /api/io_map"),
        "setup: the list was saved; wrote {wrote:?}, {deploy:?}"
    );
    assert!(
        sk.view.io_map == format!("{BENCH}{PRESS}"),
        "setup: the Skipper has the new list"
    );
    assert!(ended, "still under way after 120 s of page time: {deploy:?}");
    assert!(
        !wrote.iter().any(|w| w == "PUT /api/modules/main"),
        "the program went with no answer from the Skipper; wrote {wrote:?}"
    );
    let Deploy::Failed(why) = &deploy else {
        panic!("not a failed deploy: {deploy:?}");
    };
    let mut missing = Vec::new();
    if !(says_any(why, &["saved"]) && says_any(why, &["list"])) {
        missing.push("that the new I/O list was saved");
    }
    if !(says_any(why, &["program"])
        && says_any(why, &["not sent", "n't sent", "not been sent", "never sent"]))
    {
        missing.push("that the new program was not sent");
    }
    if !says_any(
        why,
        &[
            "stored program",
            "old program",
            "previous program",
            "program it had",
        ],
    ) {
        missing.push("that the program the Skipper had stored is what it has now");
    }
    if plain(why).contains("nothing more was sent") {
        missing.push("never \"nothing more was sent\"");
    }
    assert!(missing.is_empty(), "the words lack {}: {why}", missing.join(", "));
}

// ---- Q3. A project device under a Skipper device's name, at another
// address, with lines in the project ----

/// What it is, the Skipper's list, the project's io.map, its program, the
/// device name.
type Foreign = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

/// A program that drives only the drive's enable (a port with no line:
/// the Skipper's).
const ENABLE_ONLY: &str = "PROGRAM main\nVAR_OUTPUT\n  enable : DINT;\nEND_VAR\nenable := 1;\nEND_PROGRAM\n";
const VALVE_ONLY: &str = "PROGRAM main\nVAR_OUTPUT\n  valve : BOOL;\nEND_VAR\nvalve := TRUE;\nEND_PROGRAM\n";

const FOREIGN: &[Foreign] = &[
    (
        "the review's row: drive at 10.0.0.5, its input not used",
        BENCH,
        "device drive modbus-tcp 10.0.0.5\nin  level int drive ir:0\n",
        ENABLE_ONLY,
        "drive",
    ),
    (
        "the same, its input used",
        BENCH,
        "device drive modbus-tcp 10.0.0.5\nin  level int drive ir:0\n",
        "PROGRAM main\nVAR_INPUT\n  level : DINT;\nEND_VAR\nVAR_OUTPUT\n  enable : DINT;\nEND_VAR\nenable := level;\nEND_PROGRAM\n",
        "drive",
    ),
    (
        "rio at the next host, its output not used",
        U1,
        "device rio modbus-tcp 192.168.33.61 unit=1\nout pump bool rio coil:5\n",
        VALVE_ONLY,
        "rio",
    ),
    (
        "the E1213's name on another E1213 by its profile, not used",
        BENCH,
        "device iologik_e1213 device:moxa-iologik-e1213 192.168.33.61\nin  door bool iologik_e1213 ch:DI-03\n",
        ENABLE_ONLY,
        "iologik_e1213",
    ),
    (
        "beside a device of the project's own that the program uses",
        BENCH,
        "device press modbus-tcp 192.168.33.70 unit=1\nout clamp bool press coil:0\ndevice drive modbus-tcp 10.0.0.5\nin  level int drive ir:0\n",
        "PROGRAM main\nVAR_OUTPUT\n  clamp : BOOL;\nEND_VAR\nclamp := TRUE;\nEND_PROGRAM\n",
        "drive",
    ),
];

/// Refused before anything is sent or written, used by the program or
/// not, through Deploy and the sheet: io.map as it was on the page and the
/// box, the Skipper's list as it was. The refusal names the device, says
/// it is not the Skipper's device of that name, and to give the project's
/// device another name; no same-channel advice.
#[test]
fn a_device_under_a_skippers_name_at_another_address_is_refused_used_or_not() {
    let mut wrong = Vec::new();
    for sheet in [false, true] {
        for (what, node, map, main, name) in FOREIGN {
            let row = format!("## {what} (sheet: {sheet})");
            let b = Bench::new();
            let jar = Jar::default();
            let (mut h, mut sk) = checking_page(&b, &jar, node, Some(map), main);
            press_deploy(&b, &jar, &mut sk, &mut h, sheet);
            let why = match refused_with_nothing_done(&b, &mut h, &sk, node, map) {
                Ok(why) => why,
                Err(e) => {
                    wrong.push(format!("{row}: {e}"));
                    continue;
                }
            };
            let mut missing = Vec::new();
            if !has_exact(&why, name) {
                missing.push(format!("the device, {name:?}"));
            }
            if !says_any(&why, &["not the skipper's"]) {
                missing.push("that it is not the Skipper's device of that name".into());
            }
            if !says_any(&why, &["another name", "rename", "other name"]) {
                missing.push("to give the project's device another name".into());
            }
            if let Some(w) = rewires(&why) {
                missing.push(format!("never {w:?}"));
            }
            if !missing.is_empty() {
                wrong.push(format!("{row}: the refusal lacks {}: {why}", missing.join(", ")));
            }
        }
    }
    none_wrong(&wrong, FOREIGN.len() * 2);
}

// ---- The located refusal's wording ----

/// A located address with no point in the project's list but one in the
/// list to send (%QX4.0: the list to send puts `clamp` there, behind the
/// Skipper's unit, as the page said on a8bd1afe): the refusal says the
/// address "has no point in the project's list", never "is no point".
#[test]
fn a_located_address_with_no_point_in_the_projects_list_is_said_to_have_none() {
    let project = "device press modbus-tcp 192.168.33.70 unit=1\nout clamp bool press coil:0\n";
    let sent = format!("{U1}{project}");
    let main =
        "PROGRAM main\nVAR_OUTPUT\n  clamp : BOOL;\nEND_VAR\n%QX4.0 := TRUE;\nclamp := TRUE;\nEND_PROGRAM\n";
    let why = crate::skipper_map::located_refusal(main, project, &sent)
        .expect("setup: the list to send lays the project's points out otherwise");
    let low = plain(&why);
    assert!(
        low.contains("%qx4.0"),
        "setup: the refusal names the address: {why}"
    );
    assert!(!low.contains("is no point"), "it says \"is no point\": {why}");
    assert!(
        low.contains("has no point in the project's list"),
        "it does not say the address has no point in the project's list: {why}"
    );
}
