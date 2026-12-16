//! Names as you type (Nick, 2026-12-13: "Add an autocomplete tab option
//! for the user when they start typing a perfect match to a variable name
//! and show the alternatives in a dropdown that follows the cursor as
//! they type along ... the exact match should be a substring within the
//! string, not necessarily starts with ... as easy as possible for the
//! user to be specific and mention real things").
//!
//! The contract only: the plain-text half (`word_at`, `matching`,
//! `replace`, `names_of_source`, `names_of_files`) against hand-worked
//! cases and a naive version of the same rule, then the two fields it
//! serves, the Describe tab's box and the Code tab's editor, driven
//! through the page with key events and clicks as a person meets them.
//! The expected rows of a page are what `matching` says of the project's
//! own names, so the page and the plain half cannot drift apart unseen.

use eframe::egui::{self, Event, Key, Modifiers, Pos2, Rect, Shape};
use proptest::prelude::*;

use super::enter_deploy::tap_key;
use super::{App, Harness};
use crate::claude::Incoming;
use crate::complete::{self, MAX_ROWS, MIN_CHARS, Name, Word};
use crate::playground_view::PlaygroundView;

/// A project with a lamp-less program: the names a page offers.
const BOILER: &str = "PROGRAM boiler\nVAR_INPUT\n  start_button : BOOL;\nEND_VAR\nVAR_OUTPUT\n  heater : BOOL;\nEND_VAR\nVAR\n  heater_on : BOOL;\n  heat_timer : TON;\n  heat_limit : INT;\n  heater_status_with_an_extremely_long_descriptive_name_for_the_panel : BOOL;\nEND_VAR\nheater := start_button;\nEND_PROGRAM\n";

fn n(name: &str) -> Name {
    Name::new(name, "x")
}

fn names(list: &[&str]) -> Vec<Name> {
    list.iter().map(|s| n(s)).collect()
}

fn rows(word: &str, list: &[&str]) -> Vec<String> {
    complete::matching(word, &names(list))
        .into_iter()
        .map(|m| m.name)
        .collect()
}

// ---- word_at ----

#[test]
fn the_word_is_the_identifier_characters_before_the_caret() {
    let w = |text: &str, at: usize| complete::word_at(text, at);
    assert_eq!(
        w("ab", 2),
        Some(Word {
            start: 0,
            end: 2,
            text: "ab".into()
        })
    );
    assert_eq!(
        w("set he", 6),
        Some(Word {
            start: 4,
            end: 6,
            text: "he".into()
        })
    );
    // Underscores and digits belong to a word that has a letter.
    assert_eq!(w("a_1", 3).map(|x| x.text), Some("a_1".into()));
    assert_eq!(w("_x", 2).map(|x| x.text), Some("_x".into()));
    assert_eq!(w("__", 2).map(|x| x.text), Some("__".into()));
    // Only what is before the caret counts, not what is after it.
    assert_eq!(
        w("heater", 3).map(|x| (x.start, x.end, x.text)),
        Some((0, 3, "hea".into()))
    );
    // The very start and the very end of the text.
    assert_eq!(w("he x", 2).map(|x| x.start), Some(0));
    assert_eq!(w("x he", 4).map(|x| x.end), Some(4));
}

#[test]
fn no_word_when_it_is_short_digits_only_or_not_at_the_caret() {
    assert_eq!(MIN_CHARS, 2);
    assert_eq!(complete::word_at("", 0), None);
    assert_eq!(complete::word_at("a", 1), None, "one character");
    assert_eq!(complete::word_at("12", 2), None, "digits only");
    assert_eq!(complete::word_at("007", 3), None, "digits only");
    assert_eq!(complete::word_at("ab", 0), None, "caret at the start");
    assert_eq!(complete::word_at("ab ", 3), None, "a space before the caret");
    assert_eq!(complete::word_at("ab.", 3), None, "a dot before the caret");
    assert_eq!(complete::word_at("a b", 3), None, "one character after a space");
    assert!(complete::word_at("a1", 2).is_some(), "a letter and a digit");
}

#[test]
fn the_word_is_found_by_character_index_through_unicode() {
    // The emoji is one character, four bytes: the indexes are characters.
    let w = complete::word_at("😀la", 3).expect("a word after the emoji");
    assert_eq!((w.start, w.end, w.text.as_str()), (1, 3, "la"));
    let w = complete::word_at("é la", 4).expect("a word after the accent");
    assert_eq!((w.start, w.end, w.text.as_str()), (2, 4, "la"));
    // A caret inside an accent-laden text never panics, wherever it is.
    for at in 0..12 {
        let _ = complete::word_at("héllo wörld 日本", at);
    }
}

proptest! {
    #[test]
    fn a_word_is_always_a_run_of_identifier_characters_ending_at_the_caret(
        text in "\\PC{0,24}", at in 0usize..40
    ) {
        if let Some(w) = complete::word_at(&text, at) {
            let chars: Vec<char> = text.chars().collect();
            prop_assert!(w.end <= chars.len() && w.start < w.end);
            prop_assert!(w.end <= at, "the word ends at or before the caret");
            prop_assert_eq!(chars[w.start..w.end].iter().collect::<String>(), w.text.clone());
            prop_assert!(w.text.chars().count() >= MIN_CHARS);
            prop_assert!(w.text.chars().any(|c| !c.is_ascii_digit()));
            prop_assert!(w.text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
            if w.start > 0 {
                let before = chars[w.start - 1];
                prop_assert!(!(before.is_ascii_alphanumeric() || before == '_'), "the word starts where its run does");
            }
        }
    }
}

// ---- matching ----

#[test]
fn exact_first_then_prefix_then_inside_shorter_then_alphabetical() {
    let list = ["xheat", "heat_b", "heat_a", "HEAT", "heating", "overheat", "heat"];
    // The word itself in any case (HEAT, heat: one of them, see the
    // duplicate rule), then the starts, then the rest.
    let got = rows("heat", &list);
    assert_eq!(got.len(), 6, "{got:?}: HEAT and heat are one row");
    assert!(got[0].eq_ignore_ascii_case("heat"), "{got:?}");
    assert_eq!(
        &got[1..3],
        ["heat_a", "heat_b"],
        "{got:?}: the prefixes, equal length alphabetically"
    );
    assert_eq!(got[3], "heating", "{got:?}");
    assert_eq!(&got[4..], ["xheat", "overheat"], "{got:?}: inside, shorter first");
}

#[test]
fn a_name_is_found_anywhere_in_it_in_any_case() {
    assert_eq!(rows("LIM", &["heat_limit", "other"]), ["heat_limit"]);
    assert_eq!(rows("mit", &["heat_limit"]), ["heat_limit"]);
    assert_eq!(rows("heat_l", &["heat_limit"]), ["heat_limit"]);
    assert_eq!(
        rows("t_l", &["heat_limit"]),
        ["heat_limit"],
        "across an underscore"
    );
    assert_eq!(
        rows("HEAT_LIMIT", &["heat_limit"]),
        ["heat_limit"],
        "the whole name in another case"
    );
}

#[test]
fn nothing_when_nothing_matches_or_the_only_match_is_what_was_typed() {
    assert_eq!(rows("zz", &["heater", "lamp"]), Vec::<String>::new());
    assert_eq!(rows("zz", &[]), Vec::<String>::new());
    assert!(
        rows("heater", &["heater", "lamp"]).is_empty(),
        "exactly what was typed, same case"
    );
    assert_eq!(
        rows("heater", &["Heater"]),
        ["Heater"],
        "the same name in another case is still worth offering"
    );
    assert_eq!(
        rows("heater", &["heater", "heater_on"]),
        ["heater", "heater_on"],
        "with something else to choose, the exact one is listed"
    );
}

#[test]
fn at_most_eight_rows_and_no_two_names_that_differ_only_by_case() {
    let many: Vec<String> = (0..30).map(|k| format!("name_{k:02}")).collect();
    let refs: Vec<&str> = many.iter().map(String::as_str).collect();
    assert_eq!(MAX_ROWS, 8);
    assert_eq!(rows("name", &refs).len(), 8);
    assert_eq!(rows("la", &["Lamp", "lamp", "LAMP"]).len(), 1);
    assert_eq!(rows("la", &["Lamp", "lamp", "lamp_2"]).len(), 2);
}

/// The rule written the plain way, over lower-case distinct names.
fn naive(word: &str, list: &[String]) -> Vec<String> {
    let w = word.to_lowercase();
    let mut hit: Vec<&String> = list.iter().filter(|s| s.to_lowercase().contains(&w)).collect();
    if hit.len() == 1 && hit[0] == word {
        return Vec::new();
    }
    let rank = |s: &str| {
        if s.to_lowercase() == w {
            0
        } else if s.to_lowercase().starts_with(&w) {
            1
        } else {
            2
        }
    };
    hit.sort_by(|a, b| (rank(a), a.len(), a.as_str()).cmp(&(rank(b), b.len(), b.as_str())));
    hit.into_iter().take(8).cloned().collect()
}

proptest! {
    #[test]
    fn matching_agrees_with_the_rule_done_by_hand(
        word in "[a-z_0-9]{2,4}",
        list in proptest::collection::btree_set("[a-z_0-9]{1,8}", 0..14)
    ) {
        let list: Vec<String> = list.into_iter().collect();
        let got: Vec<String> = complete::matching(&word, &list.iter().map(|s| n(s)).collect::<Vec<_>>())
            .into_iter()
            .map(|m| m.name)
            .collect();
        prop_assert_eq!(got, naive(&word, &list));
    }

    #[test]
    fn matching_never_panics_and_never_exceeds_the_rows(word in "\\PC{0,6}", list in proptest::collection::vec("\\PC{0,8}", 0..12)) {
        let list: Vec<Name> = list.iter().map(|s| n(s)).collect();
        let got = complete::matching(&word, &list);
        prop_assert!(got.len() <= MAX_ROWS);
    }
}

// ---- replace ----

#[test]
fn the_word_is_replaced_and_the_caret_lands_after_the_name() {
    let w = |start, end, text: &str| Word {
        start,
        end,
        text: text.into(),
    };
    assert_eq!(
        complete::replace("set he now", &w(4, 6, "he"), "heater"),
        ("set heater now".into(), 10)
    );
    assert_eq!(
        complete::replace("he", &w(0, 2, "he"), "heater"),
        ("heater".into(), 6),
        "the whole text"
    );
    assert_eq!(
        complete::replace("x he", &w(2, 4, "he"), "heater"),
        ("x heater".into(), 8),
        "at the end"
    );
    assert_eq!(
        complete::replace("he x", &w(0, 2, "he"), "heater"),
        ("heater x".into(), 6),
        "at the start"
    );
    assert_eq!(
        complete::replace("😀he é", &w(1, 3, "he"), "heater"),
        ("😀heater é".into(), 7),
        "characters, not bytes"
    );
}

proptest! {
    #[test]
    fn replace_keeps_everything_but_the_word(
        before in "[a-z ]{0,6}", word in "[a-z]{2,4}", after in "[a-z ]{0,6}", name in "[a-z_]{1,8}"
    ) {
        let text = format!("{before}{word}{after}");
        let start = before.chars().count();
        let w = Word { start, end: start + word.chars().count(), text: word };
        let (out, caret) = complete::replace(&text, &w, &name);
        prop_assert_eq!(&out, &format!("{before}{name}{after}"));
        prop_assert_eq!(caret, start + name.chars().count());
    }
}

// ---- names_of_source, names_of_files ----

fn name_list(src: &str) -> Vec<String> {
    complete::names_of_source(src)
        .expect("it parses")
        .into_iter()
        .map(|m| m.name)
        .collect()
}

#[test]
fn a_program_offers_its_pous_variables_instances_and_types() {
    let got = name_list(BOILER);
    for want in [
        "boiler",
        "start_button",
        "heater",
        "heater_on",
        "heat_timer",
        "heat_limit",
    ] {
        assert!(
            got.iter().any(|g| g.eq_ignore_ascii_case(want)),
            "{want} is offered: {got:?}"
        );
    }
    assert!(
        !got.iter().any(|g| g.eq_ignore_ascii_case("TON")),
        "the standard blocks are not the project's: {got:?}"
    );
    let got =
        name_list("TYPE colour : (red, green); END_TYPE\nPROGRAM p\nVAR c : colour; END_VAR\nEND_PROGRAM\n");
    for want in ["colour", "red", "green", "p", "c"] {
        assert!(
            got.iter().any(|g| g.eq_ignore_ascii_case(want)),
            "{want} is offered: {got:?}"
        );
    }
}

/// Contract: "mention real things". The name offered is the name as the
/// program declares it; a project written in lower case is not answered in
/// capitals. (The contract does not say so in as many words: reported as a
/// question on the spec if the code means to upper-case.)
#[test]
fn a_name_is_offered_in_the_spelling_the_program_declares_it() {
    let got = name_list(BOILER);
    for want in ["boiler", "start_button", "heater", "heat_limit"] {
        assert!(got.iter().any(|g| g == want), "{want} as declared: {got:?}");
    }
}

#[test]
fn a_file_that_does_not_parse_has_no_names_and_does_not_panic() {
    assert!(complete::names_of_source("PROGRAM x VAR a : BOOL; END").is_none());
    assert!(complete::names_of_source("\u{0}\u{1}\u{ffff}😀").is_none());
    assert!(complete::names_of_source(&"(".repeat(5000)).is_none());
}

#[test]
fn a_file_mid_edit_keeps_the_names_it_had_when_it_last_parsed() {
    let ctx = egui::Context::default();
    let has = |names: &[Name], want: &str| names.iter().any(|m| m.name.eq_ignore_ascii_case(want));
    let a = complete::names_of_files(&ctx, [("a.st", BOILER), ("b.st", "PROGRAM other\nEND_PROGRAM\n")]);
    assert!(has(&a, "heater") && has(&a, "other"), "both files: {a:?}");
    // a.st is being typed in and does not parse; b.st is untouched.
    let broken = "PROGRAM boiler\nVAR_INPUT\n  start_button : BO";
    let b = complete::names_of_files(&ctx, [("a.st", broken), ("b.st", "PROGRAM other\nEND_PROGRAM\n")]);
    assert!(
        has(&b, "heater") && has(&b, "other"),
        "the last good names stay: {b:?}"
    );
    // The file that parses again takes over.
    let c = complete::names_of_files(&ctx, [("a.st", "PROGRAM renamed\nEND_PROGRAM\n")]);
    assert!(has(&c, "renamed") && !has(&c, "heater"), "{c:?}");
    // A file that never parsed has nothing to keep.
    let d = complete::names_of_files(&ctx, [("fresh.st", broken)]);
    assert!(d.is_empty(), "{d:?}");
}

// ---- the page ----

/// Project `mine` on [`BOILER`], the local proxy (no question is asked).
fn boiler_view() -> PlaygroundView {
    let mut v = PlaygroundView::with_storage(Box::new(crate::sim_projects::MemStorage::default()));
    v.chat.receive(Incoming::Proxy(true));
    v.proj.create("mine", None);
    v.proj.files.insert("main.st".into(), BOILER.into());
    v.proj.save();
    v.open_project("mine");
    v.proj.open_file("main.st");
    v
}

fn describe_page(v: PlaygroundView, agent_right: bool) -> Harness {
    let mut app = App::sim();
    app.sim = Some(v);
    let mut h = Harness::new(app);
    h.app.chrome.dock(crate::editor::Pane::Claude, agent_right);
    if !h.has("agent instruction") {
        h.press(if agent_right { "tab claude" } else { "pane claude" });
    }
    h.wait(0.3);
    assert!(h.has("agent instruction"), "the Describe tab is up");
    h
}

fn sim(h: &mut Harness) -> &mut PlaygroundView {
    h.app.sim.as_mut().expect("the simulation")
}

fn draft(h: &mut Harness) -> String {
    sim(h).instruct.draft.clone()
}

fn key(k: Key, pressed: bool, modifiers: Modifiers) -> Event {
    Event::Key {
        key: k,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    }
}

fn type_text(h: &mut Harness, text: &str) {
    h.frame(vec![Event::Text(text.into())]);
    h.frame(vec![]);
}

fn focus_describe(h: &mut Harness) {
    let at = h.rect("agent instruction").center();
    h.click(at);
    h.frame(vec![]);
}

/// The field whose list is open, as the page says.
fn open(h: &Harness) -> Option<egui::Id> {
    complete::open_field(&h.ctx)
}

/// Where a row of the list holding `name` is on screen: its text as far
/// as it is shown (what a clip rectangle cuts off is not on the window).
fn row_rect(h: &Harness, name: &str) -> Option<Rect> {
    fn walk(shape: &Shape, name: &str, clip: Rect, out: &mut Vec<Rect>) {
        match shape {
            Shape::Vec(v) => v.iter().for_each(|x| walk(x, name, clip, out)),
            Shape::Text(t)
                if t.galley.job.text.trim() == name
                    || t.galley
                        .job
                        .text
                        .strip_prefix(name)
                        .is_some_and(|r| r.starts_with(char::is_whitespace)) =>
            {
                out.push(t.visual_bounding_rect().intersect(clip));
            }
            _ => {}
        }
    }
    let mut all = Vec::new();
    for c in &h.shapes {
        walk(&c.shape, name, c.clip_rect, &mut all);
    }
    // The field's own text is drawn before (under) a row: the last is the row.
    all.pop()
}

/// The name as the project's names spell it (the plain half's own
/// spelling), found by its letters: the pages are checked against what
/// `names_of_source` says, not against a spelling of ours.
fn real(name: &str) -> String {
    complete::names_of_source(BOILER)
        .expect("parses")
        .into_iter()
        .map(|m| m.name)
        .find(|m| m.eq_ignore_ascii_case(name))
        .unwrap_or_else(|| panic!("{name} is not a name of the project"))
}

fn expected(word: &str) -> Vec<String> {
    let mut list = complete::names_of_source(BOILER).expect("parses");
    // The program's own I/O points are offered too, under the same names.
    list.dedup();
    complete::matching(word, &list)
        .into_iter()
        .map(|m| m.name)
        .collect()
}

#[test]
fn the_list_opens_at_two_characters_and_not_before() {
    let mut h = describe_page(boiler_view(), true);
    focus_describe(&mut h);
    type_text(&mut h, "h");
    assert!(open(&h).is_none(), "one character is too few");
    type_text(&mut h, "e");
    assert!(open(&h).is_some(), "two characters open it");
    assert!(h.drew(&real("heater")), "and the names are drawn");
    type_text(&mut h, "z");
    assert!(open(&h).is_none(), "no name holds `hez`");
}

#[test]
fn no_list_for_digits_a_name_that_is_all_there_or_a_selection() {
    let mut h = describe_page(boiler_view(), true);
    focus_describe(&mut h);
    type_text(&mut h, "12");
    assert!(open(&h).is_none(), "digits only");
    // `heat_limit` is only itself: typed whole, there is nothing to choose.
    type_text(&mut h, &format!(" {}", real("heat_limit")));
    assert!(open(&h).is_none(), "the one match is exactly what was typed");
    type_text(&mut h, " he");
    assert!(open(&h).is_some());
    // Shift+Home selects the line back to its start: no list.
    h.frame(vec![key(Key::Home, true, Modifiers::SHIFT)]);
    h.frame(vec![key(Key::Home, false, Modifiers::SHIFT)]);
    h.frame(vec![]);
    assert!(open(&h).is_none(), "text is selected");
}

#[test]
fn tab_takes_the_highlighted_name_the_caret_after_it_and_the_list_closes() {
    let mut h = describe_page(boiler_view(), true);
    let rows = expected("he");
    assert!(rows.len() >= 4, "{rows:?}");
    focus_describe(&mut h);
    type_text(&mut h, "make he");
    assert!(open(&h).is_some());
    tap_key(&mut h, Key::Tab);
    assert_eq!(draft(&mut h), format!("make {}", rows[0]));
    assert!(open(&h).is_none(), "the list is closed");
    type_text(&mut h, "!");
    assert_eq!(
        draft(&mut h),
        format!("make {}!", rows[0]),
        "the caret is after the name"
    );
    assert!(sim(&mut h).link.sent.is_empty(), "nothing was sent");
}

#[test]
fn down_and_up_move_the_highlight() {
    let mut h = describe_page(boiler_view(), true);
    let rows = expected("he");
    focus_describe(&mut h);
    type_text(&mut h, "he");
    tap_key(&mut h, Key::ArrowDown);
    tap_key(&mut h, Key::ArrowDown);
    tap_key(&mut h, Key::ArrowUp);
    assert!(open(&h).is_some(), "arrows keep it open");
    assert_eq!(draft(&mut h), "he", "and change no text");
    tap_key(&mut h, Key::Tab);
    assert_eq!(draft(&mut h), rows[1], "down, down, up: the second row");
}

#[test]
fn a_name_is_taken_from_the_inside_of_a_word_in_any_case() {
    let mut h = describe_page(boiler_view(), true);
    focus_describe(&mut h);
    type_text(&mut h, "set LIM");
    assert!(h.drew(&real("heat_limit")));
    tap_key(&mut h, Key::Tab);
    assert_eq!(
        draft(&mut h),
        format!("set {}", real("heat_limit")),
        "the typed word is what is replaced"
    );
}

#[test]
fn enter_is_never_the_lists_it_sends_the_draft_as_typed() {
    let mut h = describe_page(boiler_view(), true);
    focus_describe(&mut h);
    type_text(&mut h, "Make the he");
    assert!(open(&h).is_some());
    h.wait(0.6);
    tap_key(&mut h, Key::Enter);
    assert_eq!(sim(&mut h).link.sent.len(), 1, "Enter sent the instruction");
    assert!(
        sim(&mut h).link.sent[0].1.body.contains("Make the he"),
        "as typed, no name put in"
    );
    assert!(open(&h).is_none(), "the list is closed");
}

#[test]
fn enter_on_a_name_already_typed_sends_too() {
    let mut h = describe_page(boiler_view(), true);
    focus_describe(&mut h);
    type_text(&mut h, &format!("Make {}", real("heater")));
    assert!(open(&h).is_some(), "`heater_on` is beside it");
    h.wait(0.6);
    tap_key(&mut h, Key::Enter);
    assert_eq!(sim(&mut h).link.sent.len(), 1);
}

#[test]
fn a_press_on_send_with_the_list_open_sends_and_does_not_hit_the_list() {
    let mut h = describe_page(boiler_view(), true);
    focus_describe(&mut h);
    type_text(&mut h, "Make the he");
    assert!(open(&h).is_some());
    h.press("agent send");
    h.frame(vec![]);
    assert_eq!(sim(&mut h).link.sent.len(), 1, "Send sent");
    assert!(
        sim(&mut h).link.sent[0].1.body.contains("Make the he"),
        "as typed"
    );
}

#[test]
fn escape_closes_the_list_until_the_word_changes() {
    let mut h = describe_page(boiler_view(), true);
    focus_describe(&mut h);
    type_text(&mut h, "he");
    let field = h.ctx.memory(egui::Memory::focused);
    tap_key(&mut h, Key::Escape);
    assert!(open(&h).is_none());
    assert_eq!(
        h.ctx.memory(egui::Memory::focused),
        field,
        "Esc leaves the keyboard in the box"
    );
    assert_eq!(draft(&mut h), "he");
    h.wait(0.3);
    assert!(open(&h).is_none(), "it stays shut while nothing is typed");
    type_text(&mut h, "a");
    assert!(open(&h).is_some(), "a new character opens it again");
}

#[test]
fn a_click_on_a_row_takes_it_and_the_field_keeps_the_keyboard() {
    let mut h = describe_page(boiler_view(), true);
    focus_describe(&mut h);
    type_text(&mut h, "he");
    let lim = real("heat_limit");
    let r = row_rect(&h, &lim).expect("a row for heat_limit");
    h.click(r.center());
    h.frame(vec![]);
    assert_eq!(draft(&mut h), lim);
    assert!(open(&h).is_none());
    type_text(&mut h, "?");
    assert_eq!(
        draft(&mut h),
        format!("{lim}?"),
        "the keyboard is still in the box"
    );
}

#[test]
fn with_no_list_open_tab_is_the_boxs_own_and_takes_no_name() {
    let mut h = describe_page(boiler_view(), true);
    focus_describe(&mut h);
    type_text(&mut h, "Make it so");
    assert!(open(&h).is_none(), "nothing in the project holds `so`");
    tap_key(&mut h, Key::Tab);
    // As on dev: the box takes the Tab as a tab character.
    assert_eq!(draft(&mut h), "Make it so\t", "Tab took no name");
    assert_eq!(sim(&mut h).link.sent.len(), 0);
}

#[test]
fn a_list_goes_when_the_box_loses_the_keyboard_and_the_keys_are_the_pages_again() {
    let mut h = describe_page(boiler_view(), true);
    focus_describe(&mut h);
    type_text(&mut h, "he");
    assert!(open(&h).is_some());
    // The keyboard moves to another control, as Tab then Enter on a
    // button does for a person using no mouse.
    h.ctx
        .memory_mut(|m| m.surrender_focus(m.focused().unwrap_or(egui::Id::NULL)));
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(open(&h).is_none(), "a box with no keyboard has no list");
    tap_key(&mut h, Key::Tab);
    tap_key(&mut h, Key::Enter);
    assert_eq!(
        draft(&mut h),
        "he",
        "the box was not touched by a key that was not its"
    );
}

#[test]
fn with_a_list_open_tab_stays_in_the_box() {
    let mut h = describe_page(boiler_view(), true);
    focus_describe(&mut h);
    type_text(&mut h, "he");
    let field = h
        .ctx
        .memory(egui::Memory::focused)
        .expect("the box has the keyboard");
    tap_key(&mut h, Key::Tab);
    assert_eq!(
        h.ctx.memory(egui::Memory::focused),
        Some(field),
        "the keyboard did not move"
    );
}

/// The side panels' edges: the left pane's right edge and the right
/// panel's left edge, where the page has them.
fn edges(h: &Harness) -> (Option<f32>, Option<f32>) {
    (
        h.app.chrome.rect("left").map(|r| r.right()),
        h.app.chrome.rect("right").map(|r| r.left()),
    )
}

#[test]
fn the_list_never_widens_a_panel_and_stays_inside_the_window() {
    for agent_right in [true, false] {
        let mut h = describe_page(boiler_view(), agent_right);
        let before = edges(&h);
        focus_describe(&mut h);
        // A long name among the rows, at the panel's default width.
        type_text(&mut h, "heater_s");
        assert!(open(&h).is_some());
        h.wait(0.3);
        assert!(open(&h).is_some());
        let near = |a: Option<f32>, b: Option<f32>| match (a, b) {
            (Some(a), Some(b)) => (a - b).abs() <= 0.5,
            (None, None) => true,
            _ => false,
        };
        let after = edges(&h);
        assert!(
            near(before.0, after.0) && near(before.1, after.1),
            "agent_right={agent_right}: edges {before:?} -> {after:?}"
        );
        for word in ["he", "heat", "ea", "heater_s"] {
            let mut w = describe_page(boiler_view(), agent_right);
            let before = edges(&w);
            focus_describe(&mut w);
            type_text(&mut w, word);
            w.wait(0.2);
            let win = Rect::from_min_size(Pos2::ZERO, w.size);
            for name in expected(word) {
                if let Some(r) = row_rect(&w, &name) {
                    assert!(
                        win.contains_rect(r.shrink(0.5)),
                        "agent_right={agent_right} `{word}`: row {name} at {r:?} leaves the window {win:?}"
                    );
                }
            }
            let after = edges(&w);
            assert!(
                near(before.0, after.0) && near(before.1, after.1),
                "agent_right={agent_right} `{word}`: edges {before:?} -> {after:?}"
            );
        }
    }
}

#[test]
fn the_describe_list_opens_above_the_caret_and_moves_along_with_it() {
    let mut h = describe_page(boiler_view(), false);
    focus_describe(&mut h);
    type_text(&mut h, "he");
    let first = row_rect(&h, &real("heater")).expect("a row");
    let field = h.rect("agent instruction");
    assert!(
        first.bottom() <= field.center().y,
        "the list is above the caret line, off Send and Deploy: {first:?} vs {field:?}"
    );
    // The caret moves on along the line and down: the list follows it.
    type_text(&mut h, "x make it warm and hold the temperature he");
    let later = row_rect(&h, &real("heater")).map(|r| (r.left(), r.top()));
    let moved = later.is_some_and(|(x, y)| x > first.left() + 20.0 || y > first.top() + 5.0);
    assert!(moved, "the list moved with the caret: {first:?} then {later:?}");
}

#[test]
fn enter_with_the_list_open_sends_the_draft_and_deploys_no_held_change() {
    use crate::instruct_tests::{LAMP, latches};
    let mut v = crate::instruct_tests::mine();
    let latched = LAMP.replace("lamp := start;", "lamp := start OR lamp;");
    let answer = format!("Why: the lamp latches.\n\n```st\n{latched}```\n\n{}", latches());
    crate::instruct_tests::instruct(&mut v, "Keep the lamp on once start was pressed.", &[&answer]);
    assert!(
        v.instruct.pending.is_some(),
        "a change is held: {:?}",
        v.instruct.outcome
    );
    let mut h = describe_page(v, true);
    h.wait(1.0);
    let sent = sim(&mut h).link.sent.len();
    let files = sim(&mut h).proj.files.clone();
    focus_describe(&mut h);
    type_text(&mut h, "la");
    assert!(open(&h).is_some(), "names of the lamp program are offered");
    tap_key(&mut h, Key::Enter);
    assert_eq!(sim(&mut h).proj.files, files, "the held change was not deployed");
    assert_eq!(
        sim(&mut h).link.sent.len(),
        sent + 1,
        "Enter did what it does on dev: the draft went as typed"
    );
    assert!(
        sim(&mut h).link.sent.last().unwrap().1.body.contains("la"),
        "the request carries the draft"
    );
}

// ---- the Code tab's editor ----

fn editor_page() -> Harness {
    let mut v = PlaygroundView::with_storage(Box::new(crate::sim_projects::MemStorage::default()));
    v.chat.receive(Incoming::Proxy(true));
    v.proj.create("mine", None);
    v.proj.files.insert("main.st".into(), String::new());
    v.proj.add_file("boiler.st", BOILER.into());
    v.proj.save();
    v.open_project("mine");
    v.proj.open_file("main.st");
    let mut app = App::sim();
    app.sim = Some(v);
    let mut h = Harness::new(app);
    h.app.chrome.show(crate::editor::Pane::Code);
    h.wait(0.3);
    let id = h.editor_id();
    h.ctx.memory_mut(|m| m.request_focus(id));
    h.frame(vec![]);
    h
}

fn main_st(h: &mut Harness) -> String {
    sim(h).proj.files["main.st"].clone()
}

#[test]
fn the_editor_lists_the_names_of_the_project_and_tab_takes_one() {
    let mut h = editor_page();
    type_text(&mut h, "x := LIM");
    assert_eq!(open(&h), Some(h.editor_id()), "the list is the editor's");
    let lim = real("heat_limit");
    assert!(h.drew(&lim));
    tap_key(&mut h, Key::Tab);
    assert_eq!(
        main_st(&mut h),
        format!("x := {lim}"),
        "no indent, the word replaced"
    );
    assert!(open(&h).is_none());
    type_text(&mut h, ";");
    assert_eq!(
        main_st(&mut h),
        format!("x := {lim};"),
        "the caret is after the name"
    );
}

#[test]
fn the_editors_enter_is_a_newline_and_closes_the_list_for_that_word() {
    let mut h = editor_page();
    type_text(&mut h, "he");
    assert!(open(&h).is_some());
    tap_key(&mut h, Key::Enter);
    assert_eq!(
        main_st(&mut h).trim_end_matches([' ', '\t']),
        "he\n",
        "a newline, no name"
    );
    assert!(open(&h).is_none());
}

#[test]
fn the_editors_list_opens_below_the_caret_and_moves_along_with_it() {
    let mut h = editor_page();
    type_text(&mut h, "he");
    let top = h.ctx.read_response(h.editor_id()).expect("the editor").rect;
    let first = row_rect(&h, &real("heater")).expect("a row");
    assert!(
        first.top() > top.top() + 5.0,
        "below the caret line: {first:?} in {top:?}"
    );
    type_text(&mut h, " x\n\n\nhe");
    let later = row_rect(&h, &real("heater")).expect("a row");
    assert!(
        later.top() > first.top() + 20.0,
        "the list moved down with the caret: {first:?} then {later:?}"
    );
}

#[test]
fn the_editors_tab_indents_and_enter_breaks_the_line_with_no_list() {
    let mut h = editor_page();
    type_text(&mut h, "x");
    tap_key(&mut h, Key::Tab);
    let after_tab = main_st(&mut h);
    assert!(
        after_tab.starts_with('x') && after_tab.len() > 1 && after_tab.trim_end() == "x",
        "{after_tab:?}"
    );
    tap_key(&mut h, Key::Enter);
    assert!(main_st(&mut h).contains('\n'));
}

#[test]
fn the_editors_escape_up_and_down_and_click_work_as_the_describe_boxs_do() {
    let mut h = editor_page();
    let rows = expected("he");
    type_text(&mut h, "he");
    tap_key(&mut h, Key::ArrowDown);
    tap_key(&mut h, Key::Tab);
    assert_eq!(main_st(&mut h), rows[1], "Down moved to the second row");
    // Esc: the list is gone until the word changes.
    type_text(&mut h, " he");
    assert!(open(&h).is_some());
    tap_key(&mut h, Key::Escape);
    assert!(open(&h).is_none());
    assert_eq!(main_st(&mut h), format!("{} he", rows[1]));
    type_text(&mut h, "a");
    assert!(open(&h).is_some(), "the word changed");
    // A click on a row.
    let lim = real("heat_limit");
    let r = row_rect(&h, &lim).expect("a row");
    h.click(r.center());
    h.frame(vec![]);
    assert_eq!(main_st(&mut h), format!("{} {lim}", rows[1]));
}

#[test]
fn a_file_mid_edit_in_the_editor_keeps_offering_the_names_it_had() {
    let mut h = editor_page();
    // The open file is the one the names come from: put the boiler in it,
    // then break it by typing at its end.
    sim(&mut h).proj.files.insert("main.st".into(), BOILER.into());
    sim(&mut h).proj.files.remove("boiler.st");
    h.frame(vec![]);
    h.frame(vec![]);
    let id = h.editor_id();
    h.ctx.memory_mut(|m| m.request_focus(id));
    h.frame(vec![]);
    // The caret at the end of the file, after a newline: the file stops
    // parsing with the caret after a word.
    caret_to(&h, id, BOILER.chars().count());
    h.frame(vec![]);
    type_text(&mut h, "IF heat_li");
    assert!(main_st(&mut h).contains("IF heat_li"), "{:?}", main_st(&mut h));
    assert!(
        complete::names_of_source(&main_st(&mut h)).is_none(),
        "the file no longer parses"
    );
    assert!(
        open(&h).is_some(),
        "the file does not parse now, and its names are still offered"
    );
    assert!(h.drew(&real("heat_limit")));
}

// ---- round 3: the list opens only while typing, never inside a name, a
// taken name is an edit, read-only editors offer none ----

/// The caret of field `id` put at character `at`, as a click would.
fn caret_to(h: &Harness, id: egui::Id, at: usize) {
    let mut state = egui::TextEdit::load_state(&h.ctx, id).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(
            egui::text::CharIndex(at),
        ))));
    state.store(&h.ctx, id);
}

/// The list of field `id` is up: the page's flag names this very field (a
/// slot for the whole page, so the checks here name the field they mean,
/// and each test that asserts a list is not up has typed one up first, in
/// the same field, so the flag is known to follow it).
fn listed(h: &Harness, id: egui::Id, _word: &str) -> bool {
    open(h) == Some(id)
}

/// The list of field `id` is not up (another field's list would not do).
fn unlisted(h: &Harness, id: egui::Id, _word: &str) -> bool {
    open(h) != Some(id)
}

fn field_id(h: &Harness) -> egui::Id {
    h.ctx
        .memory(egui::Memory::focused)
        .expect("a field has the keyboard")
}

#[test]
fn the_editors_list_opens_only_while_typing_not_when_the_caret_moves() {
    let mut h = editor_page();
    let id = h.editor_id();
    // Line 1 ends in a word that names things; line 2 is longer.
    sim(&mut h)
        .proj
        .files
        .insert("main.st".into(), "PROGRAM he\nxxxxxxxxxxxxxxxx\n".into());
    h.frame(vec![]);
    h.ctx.memory_mut(|m| m.request_focus(id));
    h.frame(vec![]);
    caret_to(&h, id, "PROGRAM he\nxxxxxxxxxx".chars().count());
    h.frame(vec![]);
    tap_key(&mut h, Key::ArrowUp);
    // The caret now sits after `he` (the line's end); nothing was typed.
    h.wait(0.2);
    assert!(
        unlisted(&h, id, "he"),
        "Up moved the caret next to a word: no list (flag {:?})",
        open(&h)
    );
    // Tab is the editor's own: it indents.
    let before = main_st(&mut h);
    tap_key(&mut h, Key::Tab);
    let after = main_st(&mut h);
    assert!(
        after != before && after.starts_with("PROGRAM he"),
        "Tab indented: {after:?}"
    );
    assert!(
        !after.to_lowercase().contains("heat"),
        "and put no name in: {after:?}"
    );
    // Down and Up keep moving the caret, still no list.
    tap_key(&mut h, Key::ArrowDown);
    tap_key(&mut h, Key::ArrowUp);
    assert!(unlisted(&h, id, "he"));
    // Typing again opens it.
    caret_to(&h, id, "PROGRAM he".chars().count());
    h.frame(vec![]);
    type_text(&mut h, "a");
    assert!(listed(&h, id, "hea"), "typing opens it: flag {:?}", open(&h));
}

#[test]
fn a_caret_moved_into_the_middle_of_a_name_opens_nothing_and_arrows_still_move_it() {
    let mut h = editor_page();
    let id = h.editor_id();
    sim(&mut h)
        .proj
        .files
        .insert("main.st".into(), "heat_limit\nheat_limit\n".into());
    h.frame(vec![]);
    h.ctx.memory_mut(|m| m.request_focus(id));
    h.frame(vec![]);
    caret_to(&h, id, 4); // heat|_limit
    h.frame(vec![]);
    tap_key(&mut h, Key::ArrowDown); // line 2, col 4
    h.wait(0.2);
    assert!(unlisted(&h, id, "heat"), "no list from moving the caret");
    tap_key(&mut h, Key::ArrowDown);
    tap_key(&mut h, Key::ArrowUp);
    assert_eq!(
        main_st(&mut h),
        "heat_limit\nheat_limit\n",
        "arrows changed no text"
    );
    assert!(unlisted(&h, id, "heat"));
}

#[test]
fn the_describe_list_opens_only_while_typing_too() {
    let mut h = describe_page(boiler_view(), true);
    focus_describe(&mut h);
    type_text(&mut h, "make he x");
    let id = field_id(&h);
    assert!(unlisted(&h, id, "he"), "the caret is after the x");
    tap_key(&mut h, Key::ArrowLeft);
    tap_key(&mut h, Key::ArrowLeft);
    h.wait(0.2);
    // The caret is after `he` now, next character a space.
    assert!(
        unlisted(&h, id, "he"),
        "arrows moved the caret by a word: no list"
    );
    assert_eq!(draft(&mut h), "make he x");
    type_text(&mut h, "a");
    assert!(listed(&h, id, "hea"), "typing opens it");
}

#[test]
fn no_list_with_the_caret_inside_a_name_and_no_half_word_is_made() {
    // The editor: `_limit` is there, `heat` is typed in front of it.
    let mut h = editor_page();
    let id = h.editor_id();
    sim(&mut h).proj.files.insert("main.st".into(), "_limit\n".into());
    h.frame(vec![]);
    h.ctx.memory_mut(|m| m.request_focus(id));
    h.frame(vec![]);
    tap_key(&mut h, Key::Home);
    type_text(&mut h, "heat");
    assert_eq!(main_st(&mut h), "heat_limit\n");
    assert!(
        unlisted(&h, id, "heat"),
        "the character after the caret is part of a name: no list (flag {:?})",
        open(&h)
    );
    tap_key(&mut h, Key::Tab);
    let t = main_st(&mut h);
    assert!(
        !t.to_lowercase().contains("heater_limit") && t.contains("heat") && t.contains("_limit"),
        "Tab took nothing: {t:?}"
    );
    // Control: typing a word at a clear spot does open this field's list.
    caret_to(&h, id, t.chars().count());
    h.frame(vec![]);
    type_text(&mut h, " he");
    assert!(listed(&h, id, "he"), "typing opens it");
    // The Describe box, the same.
    let mut d = describe_page(boiler_view(), true);
    sim(&mut d).instruct.draft = "_limit".into();
    d.frame(vec![]);
    focus_describe(&mut d);
    tap_key(&mut d, Key::Home);
    type_text(&mut d, "heat");
    assert_eq!(draft(&mut d), "heat_limit");
    let fid = field_id(&d);
    assert!(
        unlisted(&d, fid, "heat"),
        "no list inside a name (flag {:?})",
        open(&d)
    );
    tap_key(&mut d, Key::Tab);
    assert!(
        !draft(&mut d).to_lowercase().contains("heater_limit"),
        "no half word: {:?}",
        draft(&mut d)
    );
    tap_key(&mut d, Key::End);
    type_text(&mut d, " he");
    assert!(listed(&d, fid, "he"), "typing opens it (flag {:?})", open(&d));
}

/// A one-file project the editor shows, to take names in.
fn program_with_a_gap() -> Harness {
    let mut h = editor_page();
    // One PROGRAM in the project: the one typed here.
    sim(&mut h).proj.files.remove("boiler.st");
    h.frame(vec![]);
    let id = h.editor_id();
    type_text(
        &mut h,
        "PROGRAM q\nVAR_INPUT\n  start_button : BOOL;\nEND_VAR\nVAR_OUTPUT\n  o : BOOL;\nEND_VAR\no := ;\nEND_PROGRAM\n",
    );
    h.wait(2.0);
    let t = main_st(&mut h);
    let at = t.chars().count() - "\nEND_PROGRAM\n".chars().count() - 1;
    caret_to(&h, id, at);
    h.frame(vec![]);
    type_text(&mut h, "st");
    assert!(listed(&h, id, "st"), "the list is up: flag {:?}", open(&h));
    h
}

fn src_of(h: &mut Harness) -> String {
    sim(h).session.src.clone()
}

#[test]
fn a_name_taken_by_tab_is_an_edit_the_program_checks_and_describe_sends() {
    let mut h = program_with_a_gap();
    assert!(!src_of(&mut h).contains("o := start_button;"), "not yet");
    tap_key(&mut h, Key::Tab);
    assert!(
        main_st(&mut h).contains("o := start_button;"),
        "{:?}",
        main_st(&mut h)
    );
    // At once: the program the checks run on is the new text.
    assert!(
        src_of(&mut h).contains("o := start_button;"),
        "the program's source did not follow the taken name: {:?}",
        src_of(&mut h)
    );
    // The old fragment's red mark goes after the usual pause.
    h.wait(2.0);
    assert!(
        sim(&mut h).diags().is_empty(),
        "no problem is left on the old fragment: {:?}",
        sim(&mut h).diags()
    );
    // A Send right after carries the new text.
    sim(&mut h).instruct.draft = "Keep it on".into();
    let n = sim(&mut h).link.sent.len();
    let ctx = h.ctx.clone();
    sim(&mut h).send_instruction(&ctx);
    assert_eq!(sim(&mut h).link.sent.len(), n + 1);
    assert!(
        sim(&mut h).link.sent[n].1.body.contains("o := start_button;"),
        "the request carries the old text"
    );
}

#[test]
fn a_name_taken_by_a_click_is_an_edit_too() {
    let mut h = program_with_a_gap();
    let row = expected("st")
        .into_iter()
        .find(|n| n.eq_ignore_ascii_case("start_button"))
        .expect("start_button is offered");
    let r = row_rect(&h, &row).expect("its row");
    h.click(r.center());
    h.frame(vec![]);
    assert!(
        main_st(&mut h).contains("o := start_button;"),
        "{:?}",
        main_st(&mut h)
    );
    assert!(
        src_of(&mut h).contains("o := start_button;"),
        "the program's source did not follow the clicked name: {:?}",
        src_of(&mut h)
    );
    h.wait(2.0);
    assert!(sim(&mut h).diags().is_empty(), "{:?}", sim(&mut h).diags());
}

/// Where the editor drew a line that holds `needle`, for a click.
fn drawn_at(h: &Harness, needle: &str) -> Option<Rect> {
    fn walk(s: &Shape, needle: &str, out: &mut Option<Rect>) {
        match s {
            Shape::Vec(v) => v.iter().for_each(|x| walk(x, needle, out)),
            Shape::Text(t)
                if t.galley.job.text.contains(needle) && t.galley.job.text.len() > needle.len() =>
            {
                *out = Some(t.visual_bounding_rect());
            }
            _ => {}
        }
    }
    let mut out = None;
    for c in &h.shapes {
        walk(&c.shape, needle, &mut out);
    }
    out
}

#[test]
fn a_read_only_editor_offers_no_list() {
    // An old version on show: two saved versions of the lamp.
    let mut h = Harness::new(App::sim());
    {
        let v = h.app.sim.as_mut().unwrap();
        v.chat.receive(Incoming::Proxy(true));
        v.proj.create("mine", None);
        v.proj
            .files
            .insert("main.st".into(), crate::instruct_tests::LAMP.into());
        v.proj
            .add_file("test_lamp.st", crate::instruct_tests::FOLLOWS.into());
        v.proj.save_as("first", None);
        v.proj.files.insert(
            "main.st".into(),
            crate::instruct_tests::LAMP.replace("start;", "NOT start;"),
        );
        v.proj.save_as("second", None);
        v.open_project("mine");
    }
    h.app.chrome.show_code();
    h.wait(0.3);
    let first = sim(&mut h).proj.revisions()[0].n;
    sim(&mut h).show_revision(first);
    h.wait(0.3);
    let r = drawn_at(&h, "PROGRAM lamp").expect("the old version's text is drawn");
    h.click(Pos2::new(r.left() + 6.0, r.top() + 6.0));
    h.frame(vec![]);
    tap_key(&mut h, Key::End);
    // Something typed at a caret after a name: a read-only text takes none.
    type_text(&mut h, "m");
    h.wait(0.2);
    let id = h.ctx.memory(egui::Memory::focused);
    assert!(
        sim(&mut h).history_at.is_some(),
        "the old version is still on show"
    );
    assert!(
        id.is_none_or(|i| open(&h) != Some(i)),
        "a read-only editor offered a list (focus {id:?}, flag {:?})",
        open(&h)
    );
    // Control: the editable file, shown again, does open the list the same
    // way (the flag follows an editor's own typing).
    sim(&mut h).history_at = None;
    h.wait(0.3);
    let ed = h.editor_id();
    h.ctx.memory_mut(|m| m.request_focus(ed));
    h.frame(vec![]);
    let end = sim(&mut h).proj.files["main.st"].chars().count();
    caret_to(&h, ed, end);
    h.frame(vec![]);
    type_text(&mut h, "la");
    assert!(
        listed(&h, ed, "la"),
        "typing in the editable file opens it (flag {:?})",
        open(&h)
    );
}
