//! The rule for a device-list save (card `skipper-list-save-stateless-rule`,
//! Nick 2026-12-13): a save is taken only when flash holds the loaded
//! program (same name and source) on the list this boot runs on; or flash
//! holds no program and only has to keep that list; or nothing is stored
//! and nothing is loaded. Anything else is refused.

use helmsman_nodecore::program::{Stored, list_save_allowed, list_save_ok};
use helmsman_nodecore::settings::Slot;
use proptest::prelude::*;

const LIST: &str = "device rio modbus-tcp 192.168.3.60\n";
const OTHER_LIST: &str = "device rio modbus-tcp 192.168.3.61\n";
const SRC: &str = "PROGRAM p\nEND_PROGRAM\n";

fn stored(name: &str, source: &str, map: &str) -> Stored {
    Stored {
        slot: Slot::A,
        seq: 7,
        name: name.into(),
        source: source.into(),
        map: map.into(),
        stopped: false,
    }
}

#[test]
fn nothing_stored_and_nothing_loaded_on_the_factory_list_is_allowed() {
    assert!(list_save_allowed(None, None, ""));
}

#[test]
fn nothing_stored_but_something_loaded_is_refused() {
    // A deploy that did not fit leaves a program running with nothing on flash.
    assert!(!list_save_allowed(None, Some(("p", SRC)), ""));
}

#[test]
fn nothing_stored_but_the_node_booted_on_a_list_is_refused() {
    assert!(!list_save_allowed(None, None, LIST));
}

#[test]
fn the_loaded_program_stored_on_the_boot_list_is_allowed() {
    let s = stored("p", SRC, LIST);
    assert!(list_save_allowed(Some(&s), Some(("p", SRC)), LIST));
}

#[test]
fn a_stored_program_that_is_not_the_loaded_one_is_refused() {
    let s = stored("p", SRC, LIST);
    // A different name, a different source (one byte), nothing loaded.
    assert!(!list_save_allowed(Some(&s), Some(("q", SRC)), LIST));
    assert!(!list_save_allowed(
        Some(&s),
        Some(("p", "PROGRAM p\nEND_PROGRAM")),
        LIST
    ));
    assert!(!list_save_allowed(Some(&s), None, LIST));
}

#[test]
fn a_stored_list_that_is_not_the_boot_list_is_refused() {
    let s = stored("p", SRC, OTHER_LIST);
    assert!(!list_save_allowed(Some(&s), Some(("p", SRC)), LIST));
    // Also when it holds no program.
    let s = stored("", "", OTHER_LIST);
    assert!(!list_save_allowed(Some(&s), None, LIST));
}

#[test]
fn a_record_with_no_program_only_has_to_hold_the_boot_list() {
    for empty in ["", "  \n\t"] {
        let s = stored("", empty, LIST);
        assert!(list_save_allowed(Some(&s), None, LIST), "{empty:?}");
        // Whatever is loaded: a record with no program is a list alone.
        assert!(list_save_allowed(Some(&s), Some(("p", SRC)), LIST), "{empty:?}");
    }
}

fn text() -> impl Strategy<Value = String> {
    prop::sample::select(vec![
        String::new(),
        LIST.to_string(),
        OTHER_LIST.to_string(),
        SRC.to_string(),
        "PROGRAM q\nEND_PROGRAM\n".to_string(),
        " \n".to_string(),
    ])
}

proptest! {
    /// Allowed exactly when the rule says so, over every pairing.
    #[test]
    fn allowed_iff_flash_holds_what_runs_on_the_list_it_booted_with(
        has_stored in any::<bool>(),
        name in prop::sample::select(vec!["", "p", "q"]),
        source in text(),
        map in text(),
        has_loaded in any::<bool>(),
        lname in prop::sample::select(vec!["", "p", "q"]),
        lsource in text(),
        boot in text(),
    ) {
        let s = has_stored.then(|| stored(name, &source, &map));
        let loaded = has_loaded.then_some((lname, lsource.as_str()));
        let want = match &s {
            None => loaded.is_none() && boot.is_empty(),
            Some(s) => {
                s.map == boot
                    && (s.source.trim().is_empty()
                        || loaded.is_some_and(|(n, src)| n == s.name && src == s.source))
            }
        };
        prop_assert_eq!(list_save_allowed(s.as_ref(), loaded, &boot), want);
    }

    /// A program that is stored whole and loaded as it is may always have
    /// its list saved, and the same program stored on any other list may not.
    #[test]
    fn the_loaded_program_on_the_boot_list_is_always_allowed(
        name in "[a-z]{1,8}",
        source in "[A-Z ]{1,40}[A-Z]",
        boot in text(),
        other in text(),
    ) {
        let s = stored(&name, &source, &boot);
        prop_assert!(list_save_allowed(Some(&s), Some((&name, &source)), &boot));
        prop_assume!(other != boot);
        let s = stored(&name, &source, &other);
        prop_assert!(!list_save_allowed(Some(&s), Some((&name, &source)), &boot));
    }
}

// ---- list_save_ok: the rule, and the one repair it lets through ----

#[test]
fn a_list_that_does_not_read_may_be_replaced_when_nothing_is_loaded() {
    // Stored program beside the unreadable boot list, nothing loaded: refused
    // by the plain rule, let through as the repair.
    let s = stored("p", SRC, "nonsense\n");
    assert!(!list_save_allowed(Some(&s), None, "nonsense\n"));
    assert!(list_save_ok(Some(&s), None, "nonsense\n", true));
    // Nothing stored at all.
    assert!(list_save_ok(None, None, "nonsense\n", true));
}

#[test]
fn the_repair_is_not_a_way_round_the_rule() {
    let s = stored("p", SRC, "nonsense\n");
    // Not flagged unreadable: the plain rule alone.
    assert!(!list_save_ok(Some(&s), None, "nonsense\n", false));
    // Something is loaded: no repair.
    assert!(!list_save_ok(Some(&s), Some(("q", SRC)), "nonsense\n", true));
    // Flash holds a list other than the one the node booted with.
    let s = stored("p", SRC, OTHER_LIST);
    assert!(!list_save_ok(Some(&s), None, "nonsense\n", true));
}

proptest! {
    /// Without the unreadable flag `list_save_ok` is exactly the rule; with
    /// it, it only ever adds the case of nothing loaded.
    #[test]
    fn list_save_ok_only_adds_the_nothing_loaded_repair(
        has_stored in any::<bool>(),
        name in prop::sample::select(vec!["", "p"]),
        source in text(),
        map in text(),
        has_loaded in any::<bool>(),
        boot in text(),
        unreadable in any::<bool>(),
    ) {
        let s = has_stored.then(|| stored(name, &source, &map));
        let loaded = has_loaded.then_some(("p", SRC));
        let rule = list_save_allowed(s.as_ref(), loaded, &boot);
        let ok = list_save_ok(s.as_ref(), loaded, &boot, unreadable);
        if !unreadable { prop_assert_eq!(ok, rule); }
        if ok && !rule { prop_assert!(unreadable && loaded.is_none()); }
        if rule { prop_assert!(ok); }
    }
}
