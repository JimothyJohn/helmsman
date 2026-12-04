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
    let s = fill_of(&h.shapes, h.rect("agent send"));
    assert!(s.is_some_and(is_yellow), "Send stays yellow: {s:?}");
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
