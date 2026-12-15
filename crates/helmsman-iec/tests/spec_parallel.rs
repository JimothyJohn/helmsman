//! `spec::run_all_with` runs a plan's tests side by side on a target with
//! threads. Whatever runs them, the verdicts are the ones each test gets
//! run alone, in the file order of the plan, every time.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use helmsman_iec::spec::{self, Machine, Outcome, Plan, Scanned, Settings, Verdict, plan};
use helmsman_iec::{ImageSizes, Port, Value};
use proptest::prelude::*;

const MAIN: &str = "\
PROGRAM main
VAR_INPUT start : BOOL; END_VAR
VAR_OUTPUT lamp : BOOL; END_VAR
  lamp := start;
END_PROGRAM
";

const PASS: &str = "\
(* The lamp is on within 50 ms of start. *)
PROGRAM NAME
VAR_INPUT lamp : BOOL; END_VAR
VAR_OUTPUT start : BOOL; done : BOOL; END_VAR
VAR t : TON; follows : ASSERT; END_VAR
  start := TRUE;
  t(IN := TRUE, PT := T#50ms);
  IF t.Q THEN
    follows(COND := lamp);
    done := TRUE;
  END_IF;
END_PROGRAM
";

const FAIL: &str = "\
(* The lamp stays off while start is held. *)
PROGRAM NAME
VAR_INPUT lamp : BOOL; END_VAR
VAR_OUTPUT start : BOOL; done : BOOL; END_VAR
VAR t : TON; stays_off : ASSERT; END_VAR
  start := TRUE;
  t(IN := TRUE, PT := T#50ms);
  IF t.Q THEN
    stays_off(COND := NOT lamp);
    done := TRUE;
  END_IF;
END_PROGRAM
";

const UNTESTED: &str = "(* The horn sounds on a fault. *)\nPROGRAM NAME\nEND_PROGRAM\n";

const BROKEN: &str = "(* Does not compile. *)\nPROGRAM NAME\n  x := ;\nEND_PROGRAM\n";

const NEVER_DONE: &str = "\
(* Never ends. *)
PROGRAM NAME
VAR_INPUT lamp : BOOL; END_VAR
VAR_OUTPUT start : BOOL; done : BOOL; END_VAR
VAR a : ASSERT; END_VAR
  start := TRUE;
  a(COND := TRUE);
END_PROGRAM
";

const NO_ASSERT: &str = "\
(* Checks nothing. *)
PROGRAM NAME
VAR_INPUT lamp : BOOL; END_VAR
VAR_OUTPUT start : BOOL; done : BOOL; END_VAR
  start := TRUE;
  done := TRUE;
END_PROGRAM
";

const KINDS: [&str; 6] = [PASS, FAIL, UNTESTED, BROKEN, NEVER_DONE, NO_ASSERT];

fn settings() -> Settings {
    Settings::new(ImageSizes { i: 8, q: 8, m: 16 }).period(Duration::from_millis(5))
}

fn files(kinds: &[usize]) -> Vec<(String, String)> {
    kinds
        .iter()
        .enumerate()
        .map(|(i, k)| {
            let name = format!("test_{i:03}");
            (format!("{name}.st"), KINDS[*k].replace("NAME", &name))
        })
        .collect()
}

fn plan_of(main: &str, tests: &[(String, String)]) -> Plan {
    let mut all: Vec<(&str, &str)> = vec![("main.st", main)];
    all.extend(tests.iter().map(|(n, t)| (n.as_str(), t.as_str())));
    plan(all)
}

fn alone(p: &Plan) -> Vec<Verdict> {
    p.tests
        .iter()
        .map(|t| spec::run(&p.main, t, settings()))
        .collect()
}

fn none() -> Option<Box<dyn Machine>> {
    None
}

#[test]
fn many_mixed_tests_give_the_verdicts_each_gets_alone_in_plan_order() {
    let kinds: Vec<usize> = (0..60).map(|i| (i * 7 + i / 6) % KINDS.len()).collect();
    let tests = files(&kinds);
    let p = plan_of(MAIN, &tests);
    assert_eq!(p.tests.len(), 60);
    let want = alone(&p);
    for _ in 0..5 {
        let got = spec::run_all_with(&p, settings(), &none);
        assert_eq!(got, want);
        assert_eq!(spec::run_all(&p, settings()), want);
    }
    let files: Vec<&str> = want.iter().map(|v| v.file.as_str()).collect();
    let listed: Vec<&str> = tests.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(files, listed, "plan order");
    // Every outcome the plan was built to hold is in it.
    let has = |f: &dyn Fn(&Outcome) -> bool| want.iter().any(|v| f(&v.outcome));
    assert!(has(&|o| matches!(o, Outcome::Passed)));
    assert!(has(&|o| matches!(o, Outcome::Failed { .. })));
    assert!(has(&|o| matches!(o, Outcome::Untested)));
    assert!(has(&|o| matches!(o, Outcome::TestDoesNotCompile(_))));
    assert!(has(&|o| matches!(o, Outcome::NeverDone | Outcome::Failed { .. })));
    assert!(has(&|o| matches!(o, Outcome::NoAssert | Outcome::Untested)));
    // Red lines: those of the red verdicts, in order.
    let red = spec::red(&want);
    let reds: Vec<&Verdict> = want.iter().filter(|v| v.red()).collect();
    assert_eq!(red.len(), reds.len());
    for (line, v) in red.iter().zip(reds) {
        assert!(
            line.starts_with(&format!("{}: ", v.file.trim_end_matches(".st"))),
            "{line}"
        );
    }
}

#[test]
fn a_plan_of_no_test_and_of_one_test_is_what_it_was() {
    let empty = plan_of(MAIN, &[]);
    assert_eq!(
        spec::run_all_with(&empty, settings(), &none),
        Vec::<Verdict>::new()
    );
    assert_eq!(spec::run_all(&empty, settings()), Vec::<Verdict>::new());
    for k in 0..KINDS.len() {
        let p = plan_of(MAIN, &files(&[k]));
        let got = spec::run_all_with(&p, settings(), &none);
        assert_eq!(got.len(), 1);
        assert_eq!(got, alone(&p), "kind {k}");
    }
}

#[test]
fn a_program_that_does_not_build_fails_every_test_in_order() {
    let tests = files(&[0, 1, 2, 3, 4, 5, 0, 1]);
    let p = plan_of("PROGRAM main\n  x := ;\nEND_PROGRAM\n", &tests);
    let got = spec::run_all_with(&p, settings(), &none);
    assert_eq!(got, alone(&p));
    let order: Vec<&str> = got.iter().map(|v| v.file.as_str()).collect();
    let want: Vec<&str> = tests.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(order, want);
    assert!(
        got.iter()
            .any(|v| matches!(v.outcome, Outcome::ProgramDoesNotCompile(_)))
    );
}

/// A machine with a scan count of its own, back to zero at each start.
struct Late(u32);

impl Machine for Late {
    fn start(&mut self, _: &[Port]) {
        self.0 = 0;
    }
    fn scan(
        &mut self,
        _dt: Duration,
        _test: &dyn Fn(&str) -> Option<Value>,
        _program: &dyn Fn(&str) -> Option<Value>,
    ) -> Scanned {
        self.0 += 1;
        Scanned::default()
    }
}

#[test]
fn a_machine_is_made_once_for_each_test_and_never_shared() {
    let tests = files(&[0; 23]);
    let p = plan_of(MAIN, &tests);
    let made = AtomicUsize::new(0);
    let factory = || -> Option<Box<dyn Machine>> {
        made.fetch_add(1, Ordering::SeqCst);
        Some(Box::new(Late(0)))
    };
    let got = spec::run_all_with(&p, settings(), &factory);
    assert_eq!(made.load(Ordering::SeqCst), tests.len());
    // The same machine factory used one test at a time gives the same verdicts.
    let seq: Vec<Verdict> = p
        .tests
        .iter()
        .map(|t| {
            let mut m = Late(0);
            spec::run_with(&p.main, t, settings(), Some(&mut m))
        })
        .collect();
    assert_eq!(got, seq);
    assert!(got.iter().all(Verdict::passed), "{got:?}");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn any_plan_runs_to_the_verdicts_of_its_tests_one_by_one(kinds in proptest::collection::vec(0usize..6, 0..14)) {
        let tests = files(&kinds);
        let p = plan_of(MAIN, &tests);
        let got = spec::run_all_with(&p, settings(), &none);
        prop_assert_eq!(got.len(), kinds.len());
        let want: Vec<&str> = tests.iter().map(|(n, _)| n.as_str()).collect();
        let order: Vec<&str> = got.iter().map(|v| v.file.as_str()).collect();
        prop_assert_eq!(order, want);
        prop_assert_eq!(got, alone(&p));
    }
}

#[test]
fn runs_at_the_same_time_share_the_cores_and_still_say_the_same() {
    let kinds: Vec<usize> = (0..40).map(|i| (i * 5 + i / 4) % KINDS.len()).collect();
    let p = plan_of(MAIN, &files(&kinds));
    let want = alone(&p);
    let got: Vec<Vec<Verdict>> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..12)
            .map(|_| s.spawn(|| spec::run_all_with(&p, settings(), &none)))
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    for (i, g) in got.iter().enumerate() {
        assert_eq!(*g, want, "concurrent run {i}");
    }
}
