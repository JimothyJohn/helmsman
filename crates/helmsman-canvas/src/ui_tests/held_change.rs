//! What Show Changes outlines on the diagram (docs/UI.md "Show Changes"):
//! the blocks outlined as new and the ghosts drawn for what goes are those
//! of the lines the change touches, and no others. Driven through
//! `change_ui::Shown`, the proposal the page draws, and the block marks
//! the viewer hands the canvas (`Viewer::agent_change`).

use crate::instruct::Apply;
use crate::scope::{Files, Scope};

fn apply(file: &str, text: &str) -> Apply {
    Apply {
        project: "p".into(),
        scope: Scope::File(file.into()),
        file: file.into(),
        text: text.into(),
        tests: vec![],
        warnings: vec![],
        record: String::new(),
        status: String::new(),
        why: None,
        instruction: "change it".into(),
    }
}

/// A program whose body is `body`, one statement a line.
fn prog(body: &[&str]) -> String {
    format!(
        "PROGRAM p\nVAR_INPUT start : BOOL; stop : BOOL; enable : BOOL; jog : BOOL; END_VAR\nVAR_OUTPUT motor : BOOL; lamp : BOOL; horn : BOOL; END_VAR\n{}\nEND_PROGRAM\n",
        body.join("\n")
    )
}

/// What the page marks for the change of `old` to `new` (bodies): the
/// source line of each block outlined as new, and of each block drawn as a
/// ghost, each as `(line text, block)`.
struct Marks {
    added: Vec<(String, String)>,
    removed: Vec<(String, String)>,
}

fn marks(old: &[&str], new: &[&str]) -> Marks {
    let (old_src, new_src) = (prog(old), prog(new));
    let files: Files = std::iter::once(("main.st".to_string(), old_src.clone())).collect();
    let mut shown =
        crate::change_ui::Shown::build(&files, &apply("main.st", &new_src), crate::playground::SIZES)
            .expect("the proposal draws");
    let (added, removed) = shown.viewer.agent_change();
    let now = shown.viewer.diagram().clone();
    let before = shown
        .viewer
        .baseline
        .as_ref()
        .expect("the diagram it is marked against")
        .pous[0]
        .diagram
        .clone();
    let line_of = |src: &str, at: u32| {
        src.lines()
            .nth(at as usize - 1)
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let block = |d: &helmsman_diagram::model::Diagram, id| format!("{:?}", d.node(id).kind);
    Marks {
        added: added
            .into_iter()
            .map(|id| (line_of(&new_src, now.node(id).pos.line), block(&now, id)))
            .collect(),
        removed: removed
            .into_iter()
            .map(|id| (line_of(&old_src, before.node(id).pos.line), block(&before, id)))
            .collect(),
    }
}

/// The marks lie on the lines the change touches: a block outlined as new
/// is on a line the old file did not have, a ghost is on a line the new
/// file does not have. The lines of both bodies are all different.
fn lie_on_changed_lines(old: &[&str], new: &[&str]) -> Vec<String> {
    let m = marks(old, new);
    let mut wrong = Vec::new();
    for (line, block) in &m.added {
        if old.iter().any(|l| l.trim() == line) {
            wrong.push(format!(
                "{block} outlined as new on `{line}`, a line of the old file"
            ));
        }
    }
    for (line, block) in &m.removed {
        if new.iter().any(|l| l.trim() == line) {
            wrong.push(format!(
                "{block} drawn as removed from `{line}`, a line the new file keeps"
            ));
        }
    }
    wrong
}

/// A change to LAMP, with the MOTOR row under it unchanged: lamp ran on
/// `enable`, and now follows `start`. Only the lamp's blocks are marked:
/// the new `start` read is outlined on the lamp's line, and what is drawn
/// as gone is the lamp's `enable` read. The `enable` read of the motor's
/// line, which the change does not touch, is neither (card
/// `show-changes-wrong-rows`, 2026-11-29).
#[test]
fn a_change_to_the_lamp_marks_the_lamps_blocks_and_not_the_motors_enable() {
    let old = ["lamp := enable;", "motor := start AND enable;"];
    let new = ["lamp := start;", "motor := start AND enable;"];
    let m = marks(&old, &new);
    let lamp = "lamp := start;";
    assert!(
        m.added.iter().any(|(l, b)| l == lamp && b.contains("START")),
        "the lamp's new read of start is outlined: {:?}",
        m.added
    );
    let wrong: Vec<_> = m.added.iter().filter(|(l, _)| l != lamp).collect();
    assert!(
        wrong.is_empty(),
        "outlined as new on a line the change does not touch: {wrong:?}"
    );
    assert!(
        m.removed
            .iter()
            .any(|(l, b)| l == "lamp := enable;" && b.contains("ENABLE")),
        "the lamp's old read of enable is the ghost: {:?}",
        m.removed
    );
    let wrong: Vec<_> = m.removed.iter().filter(|(l, _)| l != "lamp := enable;").collect();
    assert!(
        wrong.is_empty(),
        "drawn as removed from a line the change keeps: {wrong:?}"
    );
}

/// A statement put in front of one that reads the same variable: the new
/// statement's blocks are the new ones, the old statement's are not.
#[test]
fn a_statement_put_before_one_that_reads_the_same_inputs_is_the_only_one_outlined() {
    let old = ["motor := start AND enable;", "lamp := start;"];
    let new = ["lamp := enable;", "motor := start AND enable;", "lamp := start;"];
    let m = marks(&old, &new);
    assert!(!m.added.is_empty(), "the new statement is outlined");
    let lines: std::collections::BTreeSet<&str> = m.added.iter().map(|(l, _)| l.as_str()).collect();
    assert_eq!(
        lines,
        ["lamp := enable;"].into(),
        "only the new line has blocks outlined: {:?}",
        m.added
    );
    assert_eq!(m.removed, [], "nothing went");
}

/// Two statements that both read `start`, a third put in front: the
/// outline is on the new statement's read, whichever of the identical
/// reads the old file had first.
#[test]
fn a_new_statement_in_front_of_two_that_read_start_outlines_only_its_own_read() {
    let old = ["lamp := start;", "horn := start AND jog;"];
    let new = ["motor := start;", "lamp := start;", "horn := start AND jog;"];
    let wrong = lie_on_changed_lines(&old, &new);
    assert!(wrong.is_empty(), "{wrong:#?}");
    let m = marks(&old, &new);
    assert!(
        m.added.iter().any(|(l, _)| l == "motor := start;"),
        "the new statement is outlined: {:?}",
        m.added
    );
}

/// Every single edit of a two-statement program drawn from nine statements
/// that read and write the same few variables (a statement put first or
/// last, the first replaced, the two swapped): the blocks outlined as new
/// are on lines the old file did not have, the ghosts on lines the new file
/// does not have. A moved or kept statement is no change. Statements are
/// told apart by their text, so each program uses a statement once.
#[test]
fn whatever_one_edit_moves_only_the_lines_it_changes_are_marked() {
    let pool = [
        "motor := start AND enable;",
        "lamp := start;",
        "horn := jog;",
        "lamp := start AND enable;",
        "motor := start AND NOT stop;",
        "lamp := enable;",
        "horn := enable OR jog;",
        "lamp := NOT start;",
        "motor := enable;",
    ];
    let unique = |v: &[&str]| {
        let mut w = v.to_vec();
        w.sort_unstable();
        w.dedup();
        w.len() == v.len()
    };
    let (mut cases, mut wrong) = (0, Vec::new());
    for a in pool {
        for b in pool {
            for c in pool {
                let old = [a, b];
                let edits: [(&str, Vec<&str>); 4] = [
                    ("put first", vec![c, a, b]),
                    ("put last", vec![a, b, c]),
                    ("first replaced", vec![c, b]),
                    ("swapped", vec![b, a]),
                ];
                for (how, new) in edits {
                    if old[..] == new[..] || !unique(&old) || !unique(&new) {
                        continue;
                    }
                    cases += 1;
                    for w in lie_on_changed_lines(&old, &new) {
                        wrong.push(format!("{how}: {old:?} to {new:?}: {w}"));
                    }
                }
            }
        }
    }
    assert!(cases > 100, "the sweep ran: {cases}");
    assert!(
        wrong.is_empty(),
        "{} of {cases} edits mark a line they did not change; the first: {:#?}",
        wrong.len(),
        &wrong[..wrong.len().min(6)]
    );
}

// ---- the marks inside IF, ELSE, CASE and loop bodies ----

/// The lines (1 based) of the new file that hold blocks outlined as new,
/// and of the old file that hold the ghosts, for the change of the whole
/// programs `old` to `new`.
fn lines_marked(old: &str, new: &str) -> (Vec<u32>, Vec<u32>) {
    let files: Files = std::iter::once(("main.st".to_string(), old.to_string())).collect();
    let mut shown = crate::change_ui::Shown::build(&files, &apply("main.st", new), crate::playground::SIZES)
        .expect("the proposal draws");
    let (added, removed) = shown.viewer.agent_change();
    let now = shown.viewer.diagram().clone();
    let before = shown
        .viewer
        .baseline
        .as_ref()
        .expect("the diagram it is marked against")
        .pous[0]
        .diagram
        .clone();
    let mut a: Vec<u32> = added.into_iter().map(|id| now.node(id).pos.line).collect();
    let mut r: Vec<u32> = removed.into_iter().map(|id| before.node(id).pos.line).collect();
    a.sort_unstable();
    a.dedup();
    r.sort_unstable();
    r.dedup();
    (a, r)
}

/// How the statements `body` sit: in the THEN arm, the ELSE arm, a CASE
/// arm, a FOR body, or two IFs deep. Each has a statement before and after
/// it that no body has, and one more statement inside the construct.
const PLACES: [&str; 5] = ["then", "else", "case", "for", "nested"];

fn in_place(place: &str, body: &[&str]) -> String {
    let at = |pad: &str| {
        body.iter()
            .map(|s| format!("{pad}{s}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let construct = match place {
        "then" => format!("IF a THEN\n{}\nELSE\n  x := a OR b;\nEND_IF;", at("  ")),
        "else" => format!("IF a THEN\n  x := a OR b;\nELSE\n{}\nEND_IF;", at("  ")),
        "case" => format!(
            "CASE n OF\n  1:\n{}\n  2:\n    x := a OR b;\nEND_CASE;",
            at("    ")
        ),
        "for" => format!("FOR i := 1 TO 3 DO\n{}\nEND_FOR;", at("  ")),
        _ => format!("IF a THEN\n  IF b THEN\n{}\n  END_IF;\nEND_IF;", at("    ")),
    };
    format!(
        "PROGRAM p\nVAR_INPUT a : BOOL; b : BOOL; n : INT; END_VAR\nVAR_OUTPUT x : BOOL; y : BOOL; z : BOOL; w : BOOL; END_VAR\nVAR i : INT; END_VAR\nx := a;\n{construct}\nx := NOT b;\nEND_PROGRAM\n"
    )
}

/// The lines (1 based) of `src` holding exactly `stmt`, in order.
fn lines_of(src: &str, stmt: &str) -> Vec<u32> {
    src.lines()
        .enumerate()
        .filter(|(_, l)| l.trim() == stmt)
        .map(|(k, _)| u32::try_from(k).unwrap() + 1)
        .collect()
}

/// Two programs that differ in one statement of a body: only that
/// statement's line carries marks, wherever the body is.
#[test]
fn a_change_inside_a_branch_or_loop_body_marks_only_its_own_line() {
    let old_body = ["y := b;", "z := a;", "w := a AND b;"];
    let new_body = ["y := b;", "z := b;", "w := a AND b;"];
    for place in PLACES {
        let (old, new) = (in_place(place, &old_body), in_place(place, &new_body));
        let (added, removed) = lines_marked(&old, &new);
        let line = lines_of(&new, "z := b;")[0];
        assert!(!added.is_empty(), "{place}: the changed statement is outlined");
        assert_eq!(added, [line], "{place}: only the changed line is outlined as new");
        assert!(
            removed.iter().all(|r| *r == lines_of(&old, "z := a;")[0]),
            "{place}: ghosts only of the changed statement: {removed:?}"
        );
    }
}

/// Three identical statements in a body, the middle one changed: the mark
/// is on the middle line, not on the first or last, which are the same
/// text as the changed one was.
#[test]
fn repeated_identical_statements_in_a_body_mark_the_one_that_changed() {
    let old_body = ["y := b;", "y := b;", "y := b;"];
    let new_body = ["y := b;", "y := a;", "y := b;"];
    for place in PLACES {
        let (old, new) = (in_place(place, &old_body), in_place(place, &new_body));
        let (added, removed) = lines_marked(&old, &new);
        let middle = lines_of(&new, "y := a;")[0];
        assert_eq!(added, [middle], "{place}: only the middle statement is outlined");
        assert!(
            removed.iter().all(|r| *r == middle),
            "{place}: ghosts only of the middle statement: {removed:?}"
        );
    }
}

/// Statements that move inside a body, with one changed beside them: the
/// marks are on the changed statement, not on those that only moved.
#[test]
fn a_statement_that_moves_in_a_body_is_not_marked_with_the_one_that_changed() {
    let old_body = ["y := b;", "z := a;", "w := b;", "y := a AND b;"];
    // The first goes to the end, and the last one changes.
    let new_body = ["z := a;", "w := b;", "y := b;", "y := a OR b;"];
    for place in PLACES {
        let (old, new) = (in_place(place, &old_body), in_place(place, &new_body));
        let (added, removed) = lines_marked(&old, &new);
        let changed = lines_of(&new, "y := a OR b;")[0];
        assert!(!added.is_empty(), "{place}: the changed statement is outlined");
        assert!(
            added.iter().all(|l| *l == changed),
            "{place}: outlined lines {added:?}, only {changed} changed"
        );
        let gone = lines_of(&old, "y := a AND b;")[0];
        assert!(
            removed.iter().all(|l| *l == gone),
            "{place}: ghosts on {removed:?}, only {gone} went"
        );
    }
}

/// Every single edit of a body of two statements (one put first or last, the
/// first replaced, the two swapped), in each place: no block outlined as new
/// is on a line the old file had, no ghost on a line the new file keeps.
#[test]
fn whatever_one_edit_moves_inside_a_body_only_the_lines_it_changes_are_marked() {
    let pool = [
        "y := b;",
        "z := a;",
        "y := a AND b;",
        "z := NOT a;",
        "w := b;",
        "w := a OR b;",
    ];
    let unique = |v: &[&str]| {
        let mut w = v.to_vec();
        w.sort_unstable();
        w.dedup();
        w.len() == v.len()
    };
    let (mut cases, mut wrong) = (0, Vec::new());
    for place in PLACES {
        for a in pool {
            for b in pool {
                for c in pool {
                    let old = [a, b];
                    let edits: [(&str, Vec<&str>); 4] = [
                        ("put first", vec![c, a, b]),
                        ("put last", vec![a, b, c]),
                        ("first replaced", vec![c, b]),
                        ("swapped", vec![b, a]),
                    ];
                    for (how, new) in edits {
                        if old[..] == new[..] || !unique(&old) || !unique(&new) {
                            continue;
                        }
                        cases += 1;
                        let (os, ns) = (in_place(place, &old), in_place(place, &new));
                        let (added, removed) = lines_marked(&os, &ns);
                        let (ol, nl): (Vec<&str>, Vec<&str>) = (os.lines().collect(), ns.lines().collect());
                        for l in added {
                            let t = nl[l as usize - 1].trim();
                            if ol.iter().any(|x| x.trim() == t) {
                                wrong.push(format!(
                                    "{place} {how}: {old:?} to {new:?}: new mark on kept `{t}`"
                                ));
                            }
                        }
                        for l in removed {
                            let t = ol[l as usize - 1].trim();
                            if nl.iter().any(|x| x.trim() == t) {
                                wrong.push(format!("{place} {how}: {old:?} to {new:?}: ghost of kept `{t}`"));
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(cases > 200, "the sweep ran: {cases}");
    assert!(
        wrong.is_empty(),
        "{} of {cases} edits mark a line they did not change; the first: {:#?}",
        wrong.len(),
        &wrong[..wrong.len().min(6)]
    );
}

/// The statement ids a program is lowered with follow the source: each
/// statement, nested ones included, has a larger id than the one before it
/// in the text, in the program as it was and after an edit that inserts,
/// deletes and moves statements (the ids are those of the new compile, not
/// kept from the old).
#[test]
fn statement_ids_follow_the_source_order_nested_statements_included() {
    let body = ["y := b;", "z := a;", "w := b;"];
    let edits: [(&str, Vec<&str>); 4] = [
        ("as it was", body.to_vec()),
        (
            "one put first",
            vec!["w := a OR b;", "y := b;", "z := a;", "w := b;"],
        ),
        ("one deleted", vec!["y := b;", "w := b;"]),
        ("moved", vec!["w := b;", "y := b;", "z := a;"]),
    ];
    for place in PLACES {
        for (how, b) in &edits {
            let src = in_place(place, b);
            let m = crate::review::lower_source(&src, crate::playground::SIZES).expect("lowers");
            let d = &m.pous[0].diagram;
            let mut at: Vec<(u32, u32, u32)> =
                d.stmts.iter().map(|s| (s.pos.line, s.pos.col, s.id.0)).collect();
            at.sort_unstable();
            assert!(
                at.windows(2).all(|w| w[0].2 < w[1].2),
                "{place}, {how}: ids by position are not rising: {at:?}"
            );
        }
    }
}
