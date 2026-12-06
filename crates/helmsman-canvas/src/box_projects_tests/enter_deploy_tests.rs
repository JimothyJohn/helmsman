//! Enter for the deployment on a box (Nick, 2026-12-03; docs/UI.md "Enter
//! for the instruction, Enter for the answer, Enter for the deployment";
//! docs/help/agent.md "**Deploy** is the green button"). On a box the
//! Describe tab's Deploy, by a tap or an Enter, saves a held change and
//! only then opens "What changes on the machine"; Enter there deploys once
//! the sheet has been up half a second, a new press; with the keyboard on
//! Cancel, Enter cancels; Esc cancels; a click on its Deploy works at once.
//! Against the bench box: every request is carried out on the real API.
//! The simulation's half is `ui_tests/enter_deploy.rs`.

use super::*;

/// The sheet takes no Enter for this long after it shows, page seconds.
const ARM: f64 = 0.5;

fn key_ev(key: egui::Key, pressed: bool, repeat: bool) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat,
        modifiers: Modifiers::NONE,
    }
}

/// One new press of `key` and its release.
fn tap(h: &mut Harness, key: egui::Key) {
    h.frame(vec![key_ev(key, true, false)]);
    h.frame(vec![key_ev(key, false, false)]);
}

/// A held key: key-downs every 3 frames, some flagged as repeats, no
/// release, for about `secs`; what the page asked of the box meanwhile is
/// carried out and returned.
fn hold(b: &Bench, jar: &Jar, h: &mut Harness, key: egui::Key, secs: f64) -> Vec<PReq> {
    let mut seen = Vec::new();
    let n = (secs * 20.0).ceil() as usize;
    for k in 0..n {
        h.frame(vec![key_ev(key, true, k % 2 == 1)]);
        h.frame(vec![]);
        h.frame(vec![]);
        let (ctx, now) = (h.ctx.clone(), h.time);
        seen.extend(h.bv().psent.iter().cloned());
        pump(b, jar, h.bv(), &ctx, now);
    }
    seen
}

fn puts_of_main(sent: &[PReq]) -> usize {
    sent.iter()
        .filter(|q| q.method == "PUT" && q.url.ends_with("/files/main.st"))
        .count()
}

fn sheet_up(h: &Harness) -> bool {
    h.app.chrome.rect("deploy sheet").is_some()
}

/// The page with the inverted lamp held, `after` seconds since it was.
fn held(b: &Bench, jar: &Jar, after: f64) -> (Harness, String) {
    let (mut h, _, inverted) = box_held(b, jar);
    h.wait(after);
    (h, inverted)
}

/// A tap on "agent deploy" or an Enter in the empty box, as `by` says;
/// the requests carried out until the page is quiet.
fn ask_deploy(b: &Bench, jar: &Jar, h: &mut Harness, by_enter: bool) -> Vec<PReq> {
    if by_enter {
        let at = h.rect("agent instruction").center();
        h.click(at);
        h.frame(vec![]);
        assert!(h.bv().instruct.draft.is_empty(), "the box is empty");
        tap(h, egui::Key::Enter);
    } else {
        h.press("agent deploy");
    }
    let sent = settle_box(b, jar, h);
    h.frame(vec![]);
    sent
}

/// The held change, saved by a tap or an Enter, the sheet up and nothing
/// deployed; the sheet's age is 0.
fn sheet_from_held(b: &Bench, jar: &Jar, by_enter: bool) -> (Harness, String, Vec<PReq>) {
    let (mut h, inverted) = held(b, jar, ARM + 0.3);
    let sent = ask_deploy(b, jar, &mut h, by_enter);
    assert!(sheet_up(&h), "the sheet is up: {sent:?}");
    (h, inverted, sent)
}

fn tab(h: &mut Harness) {
    h.frame(vec![
        key_ev(egui::Key::Tab, true, false),
        key_ev(egui::Key::Tab, false, false),
    ]);
}

fn focused_on(h: &Harness, key: &str) -> bool {
    let Some(id) = h.ctx.memory(egui::Memory::focused) else {
        return false;
    };
    let Some(r) = h.ctx.read_response(id).map(|r| r.rect) else {
        return false;
    };
    h.app
        .chrome
        .rect(key)
        .is_some_and(|k| k.contains(r.center()) && r.contains(k.center()))
}

/// Tab until the keyboard is on `key`.
fn tab_onto(h: &mut Harness, key: &str) {
    for _ in 0..120 {
        if focused_on(h, key) {
            break;
        }
        tab(h);
        h.frame(vec![]);
    }
    assert!(focused_on(h, key), "Tab reached {key}");
}

// ---- Deploy in the Describe tab: saves, then the sheet ----

#[test]
fn a_tap_or_an_enter_on_deploy_with_a_change_held_saves_it_once_and_only_then_opens_the_sheet() {
    for by_enter in [false, true] {
        let what = if by_enter { "Enter" } else { "a tap" };
        let b = Bench::new();
        let jar = Jar::default();
        let ran = b.json("/api/running");
        let (mut h, inverted) = held(&b, &jar, ARM + 0.3);
        let sent = ask_deploy(&b, &jar, &mut h, by_enter);
        assert!(
            h.bv().instruct.pending.is_none(),
            "{what}: the change was applied"
        );
        assert_eq!(puts_of_main(&sent), 1, "{what}: saved once: {sent:?}");
        assert_eq!(
            b.json("/api/projects/line/files/main.st")["text"],
            inverted.as_str(),
            "{what}: the change is saved on the box"
        );
        let put = sent
            .iter()
            .position(|q| q.method == "PUT" && q.url.ends_with("/files/main.st"))
            .unwrap();
        let check = sent
            .iter()
            .position(|q| q.method == "POST" && q.url.ends_with("/check"));
        assert!(
            check.is_some_and(|c| c > put),
            "{what}: the sheet's check went after the save: {sent:?}"
        );
        assert!(sheet_up(&h), "{what}: the sheet is up");
        assert!(h.drew("What changes on the machine"), "{what}: its title");
        assert_eq!(deploys(&sent), 0, "{what}: nothing deployed yet: {sent:?}");
        assert_eq!(b.json("/api/running"), ran, "{what}: the box runs what it ran");
        // Deployed from the sheet: no second save.
        h.wait(ARM + 0.2);
        h.press("deploy sheet deploy");
        let more = settle_box(&b, &jar, &mut h);
        h.wait(0.3);
        let more = [more, settle_box(&b, &jar, &mut h)].concat();
        assert_eq!(deploys(&more), 1, "{what}: one deploy: {more:?}");
        assert_eq!(puts_of_main(&more), 0, "{what}: not saved twice: {more:?}");
        assert!(
            matches!(h.bv().projects.deploy, Deploy::Done(_)),
            "{what}: {:?}",
            h.bv().projects.deploy
        );
    }
}

// ---- the sheet's Enter ----

#[test]
fn the_enter_that_opened_the_sheet_held_down_never_deploys_and_the_next_press_does() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, _) = held(&b, &jar, ARM + 0.3);
    let at = h.rect("agent instruction").center();
    h.click(at);
    h.frame(vec![]);
    // Down, and kept down while the save and the check come back.
    h.frame(vec![key_ev(egui::Key::Enter, true, false)]);
    let mut sent = hold(&b, &jar, &mut h, egui::Key::Enter, 0.5);
    assert!(sheet_up(&h), "the sheet came up under the held key: {sent:?}");
    sent.extend(hold(&b, &jar, &mut h, egui::Key::Enter, 1.5));
    sent.extend(settle_box(&b, &jar, &mut h));
    assert_eq!(deploys(&sent), 0, "a held Enter deployed: {sent:?}");
    assert!(sheet_up(&h), "the sheet is still up");
    h.frame(vec![key_ev(egui::Key::Enter, false, false)]);
    h.wait(0.2);
    let sent = settle_box(&b, &jar, &mut h);
    assert_eq!(deploys(&sent), 0, "the release deployed: {sent:?}");
    tap(&mut h, egui::Key::Enter);
    let sent = settle_box(&b, &jar, &mut h);
    h.wait(0.3);
    let sent = [sent, settle_box(&b, &jar, &mut h)].concat();
    assert_eq!(deploys(&sent), 1, "a new press deployed: {sent:?}");
}

#[test]
fn enter_in_the_sheets_first_half_second_does_not_deploy_and_after_it_does() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, _, _) = sheet_from_held(&b, &jar, false);
    let shown = h.time;
    tap(&mut h, egui::Key::Enter);
    h.wait(0.1);
    tap(&mut h, egui::Key::Enter);
    h.wait(0.1);
    let age = h.time - shown;
    let sent = settle_box(&b, &jar, &mut h);
    assert!(age < ARM, "the test ran inside the half second: {age}");
    assert_eq!(
        deploys(&sent),
        0,
        "Enter inside the half second deployed: {sent:?}"
    );
    assert!(sheet_up(&h), "the sheet is still up");
    h.wait(ARM);
    tap(&mut h, egui::Key::Enter);
    let sent = settle_box(&b, &jar, &mut h);
    h.wait(0.3);
    let sent = [sent, settle_box(&b, &jar, &mut h)].concat();
    assert_eq!(
        deploys(&sent),
        1,
        "Enter after the half second deployed once: {sent:?}"
    );
    assert!(!sheet_up(&h), "the sheet is shut");
}

#[test]
fn tab_to_cancel_then_enter_cancels_and_sends_nothing() {
    let b = Bench::new();
    let jar = Jar::default();
    let ran = b.json("/api/running");
    let (mut h, _, _) = sheet_from_held(&b, &jar, false);
    h.wait(ARM + 0.2);
    tab_onto(&mut h, "deploy sheet cancel");
    tap(&mut h, egui::Key::Enter);
    let sent = settle_box(&b, &jar, &mut h);
    h.wait(0.3);
    let sent = [sent, settle_box(&b, &jar, &mut h)].concat();
    assert_eq!(deploys(&sent), 0, "Enter on Cancel deployed: {sent:?}");
    assert!(!sheet_up(&h), "Enter on Cancel shut the sheet");
    assert_eq!(b.json("/api/running"), ran, "the box runs what it ran");
}

#[test]
fn tab_to_the_sheets_deploy_then_enter_or_space_follows_the_new_press_rule() {
    for key in [egui::Key::Enter, egui::Key::Space] {
        // Inside the half second: nothing.
        let b = Bench::new();
        let jar = Jar::default();
        let (mut h, _, _) = sheet_from_held(&b, &jar, false);
        let shown = h.time;
        tab_onto(&mut h, "deploy sheet deploy");
        let age = h.time - shown;
        assert!(
            age < ARM - 0.1,
            "{key:?}: the test ran inside the half second: {age:.2}"
        );
        tap(&mut h, key);
        let sent = settle_box(&b, &jar, &mut h);
        assert_eq!(deploys(&sent), 0, "{key:?} at {age:.2} s deployed: {sent:?}");

        // Pressed inside the half second and held across it: never; the
        // release neither; a new press after it: once.
        let b = Bench::new();
        let jar = Jar::default();
        let (mut h, _, _) = sheet_from_held(&b, &jar, false);
        tab_onto(&mut h, "deploy sheet deploy");
        h.frame(vec![key_ev(key, true, false)]);
        let mut sent = hold(&b, &jar, &mut h, key, 1.5);
        sent.extend(settle_box(&b, &jar, &mut h));
        assert_eq!(deploys(&sent), 0, "{key:?} held across the half second: {sent:?}");
        h.frame(vec![key_ev(key, false, false)]);
        h.wait(0.2);
        let sent = settle_box(&b, &jar, &mut h);
        assert_eq!(deploys(&sent), 0, "{key:?}: the release deployed: {sent:?}");
        assert!(
            focused_on(&h, "deploy sheet deploy"),
            "{key:?}: the keyboard is still on Deploy"
        );
        tap(&mut h, key);
        let sent = settle_box(&b, &jar, &mut h);
        h.wait(0.3);
        let sent = [sent, settle_box(&b, &jar, &mut h)].concat();
        assert_eq!(
            deploys(&sent),
            1,
            "{key:?}: a new press on the sheet's Deploy: {sent:?}"
        );
    }
}

#[test]
fn a_key_held_from_the_describe_tab_onto_the_sheets_deploy_never_deploys() {
    // Space and Enter held since the press that opened the sheet; the
    // keyboard lands on the sheet's Deploy with the key still down.
    for key in [egui::Key::Enter, egui::Key::Space] {
        let b = Bench::new();
        let jar = Jar::default();
        let (mut h, _) = held(&b, &jar, ARM + 0.3);
        // Shift+Tab from nothing focused onto the Describe tab's Deploy.
        h.ctx
            .memory_mut(|m| m.surrender_focus(m.focused().unwrap_or(egui::Id::NULL)));
        h.frame(vec![]);
        for _ in 0..60 {
            if focused_on(&h, "agent deploy") {
                break;
            }
            h.frame(vec![
                Event::Key {
                    key: egui::Key::Tab,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::SHIFT,
                },
                Event::Key {
                    key: egui::Key::Tab,
                    physical_key: None,
                    pressed: false,
                    repeat: false,
                    modifiers: Modifiers::SHIFT,
                },
            ]);
            h.frame(vec![]);
        }
        assert!(
            focused_on(&h, "agent deploy"),
            "{key:?}: Tab reached agent deploy"
        );
        h.frame(vec![key_ev(key, true, false)]);
        let mut sent = hold(&b, &jar, &mut h, key, 0.6);
        assert!(sheet_up(&h), "{key:?}: the press opened the sheet: {sent:?}");
        sent.extend(hold(&b, &jar, &mut h, key, 1.5));
        sent.extend(settle_box(&b, &jar, &mut h));
        assert_eq!(deploys(&sent), 0, "{key:?}: a held key deployed: {sent:?}");
        // Control: let go, then one new Enter on the sheet deploys.
        h.frame(vec![key_ev(key, false, false)]);
        h.wait(0.2);
        let sent = settle_box(&b, &jar, &mut h);
        assert_eq!(deploys(&sent), 0, "{key:?}: the release deployed: {sent:?}");
        assert!(sheet_up(&h), "{key:?}: the sheet is still up");
        tap(&mut h, egui::Key::Enter);
        let sent = settle_box(&b, &jar, &mut h);
        h.wait(0.3);
        let sent = [sent, settle_box(&b, &jar, &mut h)].concat();
        assert_eq!(deploys(&sent), 1, "{key:?}: a new Enter deployed: {sent:?}");
    }
}

#[test]
fn a_click_on_the_sheets_deploy_works_at_once() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, _, _) = sheet_from_held(&b, &jar, false);
    h.press("deploy sheet deploy");
    let sent = settle_box(&b, &jar, &mut h);
    h.wait(0.3);
    let sent = [sent, settle_box(&b, &jar, &mut h)].concat();
    assert_eq!(deploys(&sent), 1, "a click deploys at once: {sent:?}");
}

#[test]
fn esc_cancels_the_sheet_and_sends_nothing() {
    let b = Bench::new();
    let jar = Jar::default();
    let ran = b.json("/api/running");
    let (mut h, _, _) = sheet_from_held(&b, &jar, true);
    h.wait(ARM + 0.2);
    tap(&mut h, egui::Key::Escape);
    let sent = settle_box(&b, &jar, &mut h);
    h.wait(0.3);
    let sent = [sent, settle_box(&b, &jar, &mut h)].concat();
    assert_eq!(deploys(&sent), 0, "Esc deployed: {sent:?}");
    assert!(!sheet_up(&h), "Esc shut the sheet");
    assert_eq!(b.json("/api/running"), ran, "the box runs what it ran");
}

// ---- colour ----

#[test]
fn the_box_pages_deploy_buttons_are_green_and_send_stays_yellow() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, _) = held(&b, &jar, ARM + 0.3);
    let d = fill_of(&h.shapes, h.rect("agent deploy"));
    assert!(
        d.is_some_and(is_green),
        "the Describe tab's Deploy is green: {d:?}"
    );
    // One button at the row's end (docs/UI.md, Nick 2026-12-05: "even
    // having 2 to me is tacky"): typing turns the arrow into Send, which
    // stays yellow; emptying the box brings the arrow back.
    assert!(!h.has("agent send"), "no Send beside the arrow");
    let at = h.rect("agent instruction").center();
    h.click(at);
    h.frame(vec![Event::Text("x".into())]);
    h.frame(vec![]);
    assert!(!h.has("agent deploy"), "typing hides the arrow");
    let s = fill_of(&h.shapes, h.rect("agent send"));
    assert!(s.is_some_and(is_yellow), "Send stays yellow: {s:?}");
    h.frame(vec![
        key_ev(egui::Key::Backspace, true, false),
        key_ev(egui::Key::Backspace, false, false),
    ]);
    h.frame(vec![]);
    assert!(h.bv().instruct.draft.is_empty(), "the box is empty again");
    assert!(h.has("agent deploy") && !h.has("agent send"), "the arrow is back");
    let _ = ask_deploy(&b, &jar, &mut h, false);
    h.wait(0.3);
    assert!(sheet_up(&h));
    let sd = fill_of(&h.shapes, h.rect("deploy sheet deploy"));
    assert!(sd.is_some_and(is_green), "the sheet's Deploy is green: {sd:?}");
}

fn fill_of(shapes: &[egui::epaint::ClippedShape], r: Rect) -> Option<egui::Color32> {
    fn walk(s: &egui::Shape, r: Rect, out: &mut Option<egui::Color32>) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, r, out)),
            egui::Shape::Rect(rs) if rs.fill.a() > 0 => {
                let i = rs.rect.intersect(r);
                if i.is_positive() && i.area() >= 0.6 * r.area() && rs.rect.area() <= 2.0 * r.area() {
                    *out = Some(rs.fill);
                }
            }
            _ => {}
        }
    }
    let mut out = None;
    for c in shapes {
        walk(&c.shape, r, &mut out);
    }
    out
}

fn is_green(c: egui::Color32) -> bool {
    let (r, g, b) = (i32::from(c.r()), i32::from(c.g()), i32::from(c.b()));
    g >= 100 && g > r + 40 && g > b + 30
}

fn is_yellow(c: egui::Color32) -> bool {
    let (r, g, b) = (i32::from(c.r()), i32::from(c.g()), i32::from(c.b()));
    r >= 180 && g >= 140 && b < 110 && (r - g).abs() < 90
}

// ---- review round 1 (2026-12-03): the sheet opens only for the change's
// own project and file, once it is saved ----

/// Frames for `secs`, what the page asks carried out; whether the sheet
/// was up in any of them, and the requests.
fn watch_for_sheet(b: &Bench, jar: &Jar, h: &mut Harness, secs: f64) -> (bool, Vec<PReq>) {
    let mut seen = Vec::new();
    let mut up = sheet_up(h);
    let end = h.time + secs;
    while h.time < end {
        h.frame(vec![]);
        up |= sheet_up(h);
        let (ctx, now) = (h.ctx.clone(), h.time);
        seen.extend(h.bv().psent.iter().cloned());
        pump(b, jar, h.bv(), &ctx, now);
        h.frame(vec![]);
        up |= sheet_up(h);
    }
    (up, seen)
}

/// Deploy on project `line`'s held change, then project `second` opened
/// before the box has answered the change's save: the sheet never opens
/// for `second` from that press, and nothing is deployed.
#[test]
fn another_project_opened_while_the_changes_save_is_on_its_way_gets_no_sheet() {
    use crate::instruct_tests::LAMP;
    let b = Bench::new();
    let jar = Jar::default();
    // `second`, made on the box from another page.
    let other = Jar::default();
    let mut o = page(&b, &other, Some(("alice", ALICE)));
    make(&b, &other, &mut o.projects, "second", &[("main.st", LAMP)]);
    let (mut h, inverted) = held(&b, &jar, ARM + 0.3);
    h.press("agent deploy");
    let in_flight = h.sent();
    assert_eq!(
        puts_of_main(&in_flight),
        1,
        "the press sent the change's save: {in_flight:?}"
    );
    assert!(!sheet_up(&h), "no sheet before the save is answered");
    // `second` opened; its own requests answered first.
    h.bv().projects.open_project("second");
    let mut seen = settle_box(&b, &jar, &mut h);
    h.frame(vec![]);
    assert_eq!(
        h.bv().projects.open.as_ref().map(|o| o.name.clone()).as_deref(),
        Some("second"),
        "{:?}",
        h.bv().projects.notice
    );
    let mut up = sheet_up(&h);
    // Now the save of `line`'s main.st answers.
    let answers = in_flight
        .iter()
        .map(|q| (q.call.clone(), b.send(&jar, q)))
        .collect();
    let (ctx, now) = (h.ctx.clone(), h.time);
    h.bv().step_all(&ctx, vec![], answers, now);
    let (later, more) = watch_for_sheet(&b, &jar, &mut h, 1.5);
    up |= later;
    seen.extend(more);
    assert_eq!(
        b.json("/api/projects/line/files/main.st")["text"],
        inverted.as_str(),
        "the change was saved to line"
    );
    assert!(!up, "a sheet opened for second from line's Deploy: {seen:?}");
    assert_eq!(deploys(&seen), 0, "nothing deployed: {seen:?}");
}

/// An edit by hand in another file of the same project, not saved, does
/// not stop the press: once the change's own file is saved the sheet
/// opens.
#[test]
fn an_unsaved_edit_in_another_file_does_not_stop_deploy_from_opening_the_sheet() {
    for by_enter in [false, true] {
        let what = if by_enter { "Enter" } else { "a tap" };
        let b = Bench::new();
        let jar = Jar::default();
        let ran = b.json("/api/running");
        let (mut h, inverted) = held(&b, &jar, ARM + 0.3);
        {
            let p = &mut h.bv().projects;
            p.open_file("blocks.st");
            p.current_mut().expect("blocks.st is open").text = format!("{BLOCKS}(* by hand *)\n");
            p.open_file("main.st");
        }
        h.frame(vec![]);
        assert!(h.bv().projects.dirty(), "{what}: blocks.st has an unsaved edit");
        h.wait(0.2);
        let sent = ask_deploy(&b, &jar, &mut h, by_enter);
        let (later, more) = watch_for_sheet(&b, &jar, &mut h, 0.5);
        let sent = [sent, more].concat();
        assert_eq!(
            b.json("/api/projects/line/files/main.st")["text"],
            inverted.as_str(),
            "{what}: the change is saved: {sent:?}"
        );
        let up = later || sheet_up(&h);
        let said = (h.bv().projects.notice.clone(), h.bv().instruct.outcome.clone());
        assert!(
            up,
            "{what}: the sheet opened once main.st was saved: {sent:?} {said:?}"
        );
        assert_eq!(deploys(&sent), 0, "{what}: nothing deployed yet: {sent:?}");
        assert_eq!(b.json("/api/running"), ran, "{what}: the box runs what it ran");
    }
}

/// The change's own save refused by the box (someone else saved main.st
/// since): no sheet opens, nothing is deployed, the other save stands,
/// and the page says the save failed.
#[test]
fn when_the_box_refuses_the_changes_save_no_sheet_opens_and_the_page_says_so() {
    use crate::instruct_tests::LAMP;
    for by_enter in [false, true] {
        let what = if by_enter { "Enter" } else { "a tap" };
        let b = Bench::new();
        let jar = Jar::default();
        let ran = b.json("/api/running");
        let (mut h, _) = held(&b, &jar, ARM + 0.3);
        // Another screen saves main.st first.
        let other = Jar::default();
        let mut o = page(&b, &other, Some(("alice", ALICE)));
        o.projects.open_project("line");
        settle(&b, &other, &mut o.projects);
        o.projects.open_file("main.st");
        settle(&b, &other, &mut o.projects);
        let theirs = format!("(* theirs *)\n{LAMP}");
        o.projects.current_mut().expect("main.st").text = theirs.clone();
        o.projects.save();
        settle(&b, &other, &mut o.projects);
        assert_eq!(
            b.json("/api/projects/line/files/main.st")["text"],
            theirs.as_str()
        );
        let sent = ask_deploy(&b, &jar, &mut h, by_enter);
        let (up, more) = watch_for_sheet(&b, &jar, &mut h, 1.0);
        let sent = [sent, more].concat();
        assert!(puts_of_main(&sent) >= 1, "{what}: the save was asked: {sent:?}");
        assert!(!up, "{what}: a sheet opened after a refused save: {sent:?}");
        assert_eq!(deploys(&sent), 0, "{what}: nothing deployed: {sent:?}");
        assert_eq!(
            b.json("/api/projects/line/files/main.st")["text"],
            theirs.as_str(),
            "{what}: the other save stands"
        );
        assert_eq!(b.json("/api/running"), ran, "{what}: the box runs what it ran");
        let notice = h.bv().projects.notice.clone();
        assert!(
            notice
                .as_ref()
                .is_some_and(|(m, err)| *err && m.contains("main.st")),
            "{what}: the page says the save of main.st failed: {notice:?}"
        );
    }
}

/// On a box with nothing described, no Agent change held or applied, the
/// Describe row's one button is Send: the arrow is for a described change
/// (docs/UI.md, Nick 2026-12-05: "even having 2 to me is tacky"; it
/// replaced "a box cannot tell, so its buttons stay on"), and a deploy of
/// what is open is the Code header's Deploy, whose click opens the sheet.
/// With a change held, the arrow: "Tab to the button, then Enter or
/// Space, follows the same rule" as a click: a new press saves the change
/// and opens the sheet, a key held down (its repeats) does neither.
#[test]
fn with_nothing_described_the_row_shows_send_and_the_code_headers_deploy_opens_the_sheet() {
    use crate::instruct_tests::LAMP;
    // Control: a click.
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = sheet_page(&b, &jar, LAMP);
    h.app.chrome.dock(crate::editor::Pane::Claude, true);
    h.wait(0.2);
    if h.app.chrome.rect("agent instruction").is_none() {
        h.press("tab claude");
    }
    h.wait(ARM + 0.3);
    assert!(h.bv().instruct.pending.is_none(), "nothing described");
    assert!(
        h.has("agent send") && !h.has("agent deploy"),
        "nothing described: Send, no arrow"
    );
    h.press("code deploy");
    let (up, _) = watch_for_sheet(&b, &jar, &mut h, 0.5);
    assert!(up, "a click opens the sheet");

    for key in [egui::Key::Enter, egui::Key::Space] {
        let b = Bench::new();
        let jar = Jar::default();
        let ran = b.json("/api/running");
        let (mut h, inverted) = held(&b, &jar, ARM + 0.3);
        h.ctx
            .memory_mut(|m| m.surrender_focus(m.focused().unwrap_or(egui::Id::NULL)));
        h.frame(vec![]);
        for _ in 0..60 {
            if focused_on(&h, "agent deploy") {
                break;
            }
            h.frame(vec![
                Event::Key {
                    key: egui::Key::Tab,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::SHIFT,
                },
                Event::Key {
                    key: egui::Key::Tab,
                    physical_key: None,
                    pressed: false,
                    repeat: false,
                    modifiers: Modifiers::SHIFT,
                },
            ]);
            h.frame(vec![]);
        }
        assert!(
            focused_on(&h, "agent deploy"),
            "{key:?}: Tab reached agent deploy"
        );
        // Repeats alone, as a key already down when the keyboard came.
        let mut up = false;
        let mut sent = Vec::new();
        for _ in 0..20 {
            h.frame(vec![key_ev(key, true, true)]);
            up |= sheet_up(&h);
            let (ctx, now) = (h.ctx.clone(), h.time);
            sent.extend(h.bv().psent.iter().cloned());
            pump(&b, &jar, h.bv(), &ctx, now);
            h.frame(vec![]);
            up |= sheet_up(&h);
        }
        h.frame(vec![key_ev(key, false, false)]);
        let (later, more) = watch_for_sheet(&b, &jar, &mut h, 0.3);
        sent.extend(more);
        assert!(
            !(up || later),
            "{key:?}: a held key's repeats opened the sheet: {sent:?}"
        );
        assert_eq!(
            puts_of_main(&sent),
            0,
            "{key:?}: repeats saved the change: {sent:?}"
        );
        assert!(h.bv().instruct.pending.is_some(), "{key:?}: still held");
        assert!(
            focused_on(&h, "agent deploy"),
            "{key:?}: the keyboard is still on Deploy"
        );
        // A new press.
        tap(&mut h, key);
        let (up, more) = watch_for_sheet(&b, &jar, &mut h, 0.5);
        sent.extend(more);
        assert!(up, "{key:?}: a new press on Deploy opened the sheet: {sent:?}");
        assert_eq!(
            b.json("/api/projects/line/files/main.st")["text"],
            inverted.as_str(),
            "{key:?}: the press saved the change first"
        );
        assert_eq!(deploys(&sent), 0, "{key:?}: nothing deployed yet: {sent:?}");
        assert_eq!(b.json("/api/running"), ran, "{key:?}: the box runs what it ran");
    }
}

/// docs/help/agent.md: "Once a described change is there to deploy,
/// Enter with nothing typed in the box does what the green button does."
/// With nothing described, Enter in the empty box opens no sheet.
#[test]
fn with_nothing_described_enter_in_the_empty_box_opens_no_sheet() {
    use crate::instruct_tests::LAMP;
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = sheet_page(&b, &jar, LAMP);
    h.app.chrome.dock(crate::editor::Pane::Claude, true);
    h.wait(0.2);
    if h.app.chrome.rect("agent instruction").is_none() {
        h.press("tab claude");
    }
    h.wait(ARM + 0.3);
    assert!(h.bv().instruct.pending.is_none(), "nothing described");
    let at = h.rect("agent instruction").center();
    h.click(at);
    h.frame(vec![]);
    assert!(h.bv().instruct.draft.is_empty(), "the box is empty");
    tap(&mut h, egui::Key::Enter);
    let (up, sent) = watch_for_sheet(&b, &jar, &mut h, 0.6);
    assert!(!up, "Enter with nothing described opened the sheet: {sent:?}");
    assert_eq!(deploys(&sent), 0, "{sent:?}");
}

// ---- A held change can always be applied (docs/UI.md "One button") ----

/// Shift+Tab from nothing focused until the keyboard is on `key` (forward
/// Tab is kept by the page's code editor).
fn shift_tab_onto(h: &mut Harness, key: &str) {
    h.ctx
        .memory_mut(|m| m.surrender_focus(m.focused().unwrap_or(egui::Id::NULL)));
    h.frame(vec![]);
    let shift = |pressed| Event::Key {
        key: egui::Key::Tab,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::SHIFT,
    };
    for _ in 0..60 {
        if focused_on(h, key) {
            break;
        }
        h.frame(vec![shift(true), shift(false)]);
        h.frame(vec![]);
    }
    assert!(focused_on(h, key), "Shift+Tab reached {key}");
}

/// With the box empty the green arrow applies the held change and there is
/// no Apply tick; with any other text in it the button is Send, and the
/// held change shows its Apply tick, which a click, or Tab then Enter or
/// Space, takes: the change is saved to the box and no sheet opens.
#[test]
fn on_a_box_with_other_text_in_the_box_a_held_change_shows_an_apply_tick_that_applies_it() {
    {
        let b = Bench::new();
        let jar = Jar::default();
        let (h, _) = held(&b, &jar, ARM + 0.3);
        assert!(
            h.has("agent deploy") && !h.has("agent apply") && !h.has("agent send"),
            "the box empty: the arrow alone applies"
        );
    }
    for how in ["a click", "Tab, Enter", "Tab, Space"] {
        let b = Bench::new();
        let jar = Jar::default();
        let (mut h, inverted) = held(&b, &jar, ARM + 0.3);
        h.bv().instruct.draft = "and make the horn blow".into();
        h.frame(vec![]);
        h.wait(0.1);
        assert!(h.has("agent send"), "{how}: other text, so Send");
        assert!(
            h.has("agent apply"),
            "{how}: an Apply control shows for the held change"
        );
        match how {
            "a click" => h.press("agent apply"),
            "Tab, Enter" => {
                shift_tab_onto(&mut h, "agent apply");
                tap(&mut h, egui::Key::Enter);
            }
            _ => {
                shift_tab_onto(&mut h, "agent apply");
                tap(&mut h, egui::Key::Space);
            }
        }
        let mut sent = settle_box(&b, &jar, &mut h);
        h.wait(0.3);
        sent.extend(settle_box(&b, &jar, &mut h));
        assert!(h.bv().instruct.pending.is_none(), "{how}: the change was applied");
        assert_eq!(puts_of_main(&sent), 1, "{how}: saved once: {sent:?}");
        assert_eq!(
            b.json("/api/projects/line/files/main.st")["text"],
            inverted.as_str(),
            "{how}: the box has the change"
        );
    }
}
