//! Local accounts: the accounts file, logins with per-account and box-wide
//! lockout, sessions (expiry, idle, logout, revocation), and approvals
//! over real sockets that carry the person into the audit log and the
//! snapshot history. Nothing is mocked; the only test hook is the clock
//! the lockouts and sessions read (so an hour does not take an hour).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use helmsman_iec::{ImageSizes, compile};
use helmsman_io::Value;
use helmsman_plc::api::{
    Api, Approval, Catalog, Config, Devices, Limits, Live, MemAudit, MemProposals, ModuleInfo, Plant,
    Publisher, Shared, swap,
};
use helmsman_plc::manifest::ModuleDir;
use helmsman_plc::policy::account::{self, Accounts, LoginRefused, Logins, SessionLimits, SessionRefused};
use helmsman_plc::policy::pin::{Clock, Gate, Pins};
use helmsman_plc::policy::{FLOOR, Lockout, Role};
use helmsman_plc::record::{RecordConfig, Recorder};
use helmsman_plc::spec::Defaults;
use helmsman_plc::store::{ChangeSet, Meta, ModuleFiles, Store};
use helmsman_plc::{Runtime, SignalTable, Window};
use proptest::prelude::*;
use serde_json::{Value as Json, json};

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const OPERATOR_PIN: &str = "op-246810";
const ENGINEER_PIN: &str = "eng-135797";
const ALICE: &str = "alice-pass-31337";
const BOB: &str = "bob-pass-27182";
const CAROL: &str = "carol-pass-16180";

const MANIFEST: &str = "\
name     conveyor
author   Test <test@example.com>
prompt   Light the lamp while start is held and the speed is up.
scan_ms  2
reads    start
drives   lamp
param    speed real 1.5 min=0 max=10
";

const SOURCE: &str = "
PROGRAM conveyor
VAR_INPUT start : BOOL; speed : REAL; END_VAR
VAR_OUTPUT lamp : BOOL; END_VAR
VAR n : UDINT; END_VAR
  n := n + 1;
  lamp := start AND speed > 1.0;
END_PROGRAM";

/// The same outputs, other logic: a `logic` change (engineer + replay).
const SOURCE_V2: &str = "
PROGRAM conveyor
VAR_INPUT start : BOOL; speed : REAL; END_VAR
VAR_OUTPUT lamp : BOOL; END_VAR
VAR n : UDINT; END_VAR
  n := n + 1;
  lamp := start AND speed > 0.25;
END_PROGRAM";

const MAP: &str = "\
in  start bool box di:0
out lamp  bool box do:0 safe=false
out horn  bool box do:1 safe=false
";

fn tmp(name: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "accounts-{name}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// alice engineer, bob operator, carol integrator; one PBKDF2 iteration
/// keeps the tests quick (the binary refuses fewer than
/// `pin::MIN_ITERATIONS`; tests/bin.rs).
fn accounts() -> Accounts {
    let mut a = Accounts::default();
    a.add("alice", Role::Engineer, ALICE, 1, [1; 16]).unwrap();
    a.add("bob", Role::Operator, BOB, 1, [2; 16]).unwrap();
    a.add("carol", Role::Integrator, CAROL, 1, [3; 16]).unwrap();
    a
}

/// A clock the test moves, in whole seconds from a fixed start.
fn clock() -> (Clock, Arc<AtomicU64>) {
    let t0 = Instant::now();
    let secs = Arc::new(AtomicU64::new(0));
    let s = Arc::clone(&secs);
    (
        Arc::new(move || t0 + Duration::from_secs(s.load(Ordering::SeqCst))),
        secs,
    )
}

fn logins(dir: &Path) -> (Logins, Arc<AtomicU64>) {
    let (c, secs) = clock();
    (Logins::new(dir.to_path_buf(), 1, FLOOR.lockout, c), secs)
}

// ---- the accounts file -----------------------------------------------------

#[test]
fn the_file_round_trips_and_never_holds_a_password() {
    let dir = tmp("file");
    assert_eq!(Accounts::load(&dir, 1).unwrap(), None, "no file: PINs");
    let a = accounts();
    a.save(&dir).unwrap();
    let text = std::fs::read_to_string(dir.join(account::FILE)).unwrap();
    assert!(text.starts_with(account::HEADER), "{text}");
    for p in [ALICE, BOB, CAROL] {
        assert!(!text.contains(p), "{text}");
    }
    assert!(text.contains("alice engineer enabled pbkdf2-sha256 1 "), "{text}");
    assert_eq!(Accounts::load(&dir, 1).unwrap(), Some(a.clone()));
    assert!(!format!("{a:?}").contains("pbkdf2"), "Debug shows no hashes");
    // The iteration floor is the PIN file's.
    let e = Accounts::load(&dir, helmsman_plc::policy::pin::MIN_ITERATIONS).unwrap_err();
    assert!(e.contains("fewer than 100000"), "{e}");
}

#[cfg(unix)]
#[test]
fn an_accounts_file_others_can_read_is_refused_and_so_is_every_credential() {
    use helmsman_plc::policy::account::Mode;
    use std::os::unix::fs::PermissionsExt;
    let dir = tmp("perms");
    accounts().save(&dir).unwrap();
    let mode = std::fs::metadata(dir.join(account::FILE))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600, "written private");
    std::fs::set_permissions(dir.join(account::FILE), std::fs::Permissions::from_mode(0o644)).unwrap();
    let e = Accounts::load(&dir, 1).unwrap_err();
    assert!(e.contains("readable by others"), "{e}");
    let (l, _) = logins(&dir);
    assert!(matches!(l.mode(), Mode::Broken(_)));
    assert!(matches!(
        l.login("alice", ALICE),
        Err(LoginRefused::Unavailable(_))
    ));
    // Over the API: no login, and no PIN either (fail closed).
    let b = Bench::with_accounts(None);
    accounts().save(&b.state).unwrap();
    std::fs::set_permissions(
        b.state.join(account::FILE),
        std::fs::Permissions::from_mode(0o640),
    )
    .unwrap();
    assert_eq!(get(b.addr, "/api/policy").json()["credentials"], "unavailable");
    let r = login(b.addr, "alice", ALICE);
    assert_eq!(r.status, 503, "{r:?}");
    assert!(!r.body.contains(ALICE));
    let id = b.param(0.5);
    let r = b.apply_pin(id, "operator", OPERATOR_PIN);
    assert_eq!(r.status, 503, "{r:?}");
    assert_eq!(b.speed(), json!(1.5), "nothing applied");
}

#[test]
fn malformed_files_are_refused_line_by_line() {
    let a = accounts().render();
    let line = a.lines().nth(1).unwrap().to_string();
    for (bad, want) in [
        (String::new(), ":0:"),
        ("helmsman-accounts 2\n".to_string(), "expected"),
        (format!("{}\n{line}\n{line}\n", account::HEADER), "given twice"),
        (line.replace("alice", "Alice"), "expected"),
        (
            format!("{}\n{}\n", account::HEADER, line.replace("engineer", "root")),
            "expected: USER ROLE",
        ),
        (
            format!("{}\n{}\n", account::HEADER, line.replace("enabled", "maybe")),
            "expected: USER ROLE",
        ),
        (
            format!("{}\n{} extra\n", account::HEADER, line),
            "expected: USER ROLE",
        ),
        (format!("{}\n{}\u{e9}\n", account::HEADER, line), "printable"),
        ("x".repeat(account::MAX_FILE + 1), "larger than"),
    ] {
        let errs = Accounts::parse(&bad, 1).unwrap_err();
        let text = format!("{errs:?}");
        let want = want.trim_start_matches(':').trim_end_matches(':');
        assert!(text.contains(want), "{bad:?}: {text}");
    }
}

#[test]
fn adding_checks_names_and_passwords() {
    let mut a = Accounts::default();
    for bad in ["", "Alice", "a b", ".x", &"a".repeat(account::USER_LEN + 1)] {
        assert!(a.add(bad, Role::Operator, ALICE, 1, [0; 16]).is_err(), "{bad:?}");
    }
    for bad in [
        "short",
        "tab\there-long",
        &"p".repeat(account::PASSWORD_LEN.1 + 1),
    ] {
        assert!(a.add("dave", Role::Operator, bad, 1, [0; 16]).is_err(), "{bad:?}");
    }
    a.add("dave", Role::Operator, ALICE, 1, [0; 16]).unwrap();
    assert!(a.add("dave", Role::Engineer, BOB, 1, [0; 16]).is_err(), "taken");
    assert!(a.passwd("eve", BOB, 1, [0; 16]).is_err());
    assert!(a.set_disabled("eve", true).is_err());
    assert_eq!(a.len(), 1);
}

fn arb_account() -> impl Strategy<Value = (String, Role, bool, String)> {
    (
        "[a-z0-9][a-z0-9._-]{0,31}",
        prop_oneof![Just(Role::Operator), Just(Role::Engineer), Just(Role::Integrator)],
        any::<bool>(),
        "[ -~]{8,40}",
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    /// Whatever is written reads back as itself.
    #[test]
    fn rendered_accounts_parse_back(list in prop::collection::vec(arb_account(), 0..12)) {
        let mut a = Accounts::default();
        for (n, (user, role, disabled, pass)) in list.iter().enumerate() {
            let salt = [u8::try_from(n % 256).unwrap(); 16];
            if a.add(user, *role, pass, 1, salt).is_ok() {
                a.set_disabled(user, *disabled).unwrap();
            }
        }
        let back = Accounts::parse(&a.render(), 1).unwrap();
        prop_assert_eq!(back, a);
    }

    /// Any text: refused, or accepted as something that renders and reads
    /// back the same; never a panic.
    #[test]
    fn any_text_parses_or_is_refused(src in "(helmsman-accounts 1\n)?([ -~\t]{0,90}\n){0,8}") {
        if let Ok(a) = Accounts::parse(&src, 1) {
            prop_assert_eq!(Accounts::parse(&a.render(), 1).unwrap(), a);
        }
    }

    /// Mangling one byte of a good line never yields an account with a
    /// higher role than the line had.
    #[test]
    fn a_mangled_line_never_gains_a_role(k in 0usize..200, b in 0x20u8..0x7f) {
        let a = accounts();
        let mut text = a.render().into_bytes();
        let k = k % text.len();
        text[k] = b;
        let text = String::from_utf8(text).unwrap();
        if let Ok(m) = Accounts::parse(&text, 1) {
            for acc in m.iter() {
                if let Some(orig) = a.get(&acc.user) {
                    prop_assert!(acc.role <= orig.role, "{acc:?}");
                }
            }
        }
    }
}

// ---- logins and lockouts ----------------------------------------------------

#[test]
fn wrong_passwords_lock_that_account_only_and_back_off() {
    let dir = tmp("lock");
    accounts().save(&dir).unwrap();
    let (l, secs) = logins(&dir);
    let n = FLOOR.lockout.attempts;
    for k in 0..n {
        assert_eq!(
            l.login("alice", &format!("guess-{k}-xxxx")).unwrap_err(),
            LoginRefused::Wrong
        );
    }
    // Locked now: even the right password is not checked.
    assert_eq!(
        l.login("alice", ALICE).unwrap_err(),
        LoginRefused::Locked(FLOOR.lockout.first)
    );
    // Others are not.
    assert!(l.login("bob", BOB).is_ok());
    secs.fetch_add(FLOOR.lockout.first.as_secs(), Ordering::SeqCst);
    // One more wrong one doubles the wait.
    assert_eq!(
        l.login("alice", "guess-again-xx").unwrap_err(),
        LoginRefused::Wrong
    );
    assert_eq!(
        l.login("alice", ALICE).unwrap_err(),
        LoginRefused::Locked(FLOOR.lockout.first * 2)
    );
    secs.fetch_add(FLOOR.lockout.first.as_secs() * 2, Ordering::SeqCst);
    let ok = l.login("alice", ALICE).unwrap();
    assert_eq!((ok.who.user.as_str(), ok.who.role), ("alice", Role::Engineer));
    // A right password clears the count.
    for k in 0..n - 1 {
        assert_eq!(
            l.login("alice", &format!("guess-{k}-yyyy")).unwrap_err(),
            LoginRefused::Wrong
        );
    }
    assert!(l.login("alice", ALICE).is_ok());
}

#[test]
fn guesses_spread_over_accounts_lock_every_login() {
    let dir = tmp("global");
    accounts().save(&dir).unwrap();
    let (l, secs) = logins(&dir);
    let allowance = FLOOR.lockout.attempts * account::GLOBAL_FACTOR;
    // Fewer than the per-account allowance each, over known and unknown
    // names alike.
    let names = ["alice", "bob", "carol", "dave", "eve", "mallory", "trent"];
    for k in 0..allowance {
        let user = names[usize::try_from(k).unwrap() % names.len()];
        assert_eq!(
            l.login(user, "wrong-password").unwrap_err(),
            LoginRefused::Wrong,
            "{k}"
        );
    }
    for (user, pass) in [("alice", ALICE), ("bob", BOB), ("carol", CAROL)] {
        assert!(
            matches!(l.login(user, pass), Err(LoginRefused::Locked(_))),
            "{user}: every login locked"
        );
    }
    secs.fetch_add(FLOOR.lockout.first.as_secs(), Ordering::SeqCst);
    // The window still holds them: one more wrong one locks longer.
    assert_eq!(
        l.login("dave", "wrong-password").unwrap_err(),
        LoginRefused::Wrong
    );
    assert_eq!(
        l.login("carol", CAROL).unwrap_err(),
        LoginRefused::Locked(FLOOR.lockout.first * 2)
    );
    // Past the window everything is forgotten.
    secs.fetch_add(account::GLOBAL_WINDOW.as_secs(), Ordering::SeqCst);
    assert!(l.login("carol", CAROL).is_ok());
}

#[test]
fn concurrent_guesses_are_counted_exactly() {
    let dir = tmp("concurrent");
    accounts().save(&dir).unwrap();
    let (l, _) = logins(&dir);
    let l = Arc::new(l);
    let outcomes: Vec<Result<(), LoginRefused>> = (0..16)
        .map(|k| {
            let l = Arc::clone(&l);
            thread::spawn(move || l.login("alice", &format!("parallel-guess-{k}")).map(drop))
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|h| h.join().unwrap())
        .collect();
    let wrong = outcomes
        .iter()
        .filter(|o| **o == Err(LoginRefused::Wrong))
        .count();
    let locked = outcomes
        .iter()
        .filter(|o| matches!(o, Err(LoginRefused::Locked(_))))
        .count();
    assert_eq!(
        wrong,
        usize::try_from(FLOOR.lockout.attempts).unwrap(),
        "{outcomes:?}"
    );
    assert_eq!(wrong + locked, 16);
}

#[test]
fn concurrent_logins_each_get_their_own_session() {
    let dir = tmp("logins");
    accounts().save(&dir).unwrap();
    let (l, _) = logins(&dir);
    let l = Arc::new(l);
    let tokens: Vec<String> = (0..account::SESSIONS_PER_USER)
        .map(|_| {
            let l = Arc::clone(&l);
            thread::spawn(move || l.login("bob", BOB).unwrap().token)
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|h| h.join().unwrap())
        .collect();
    let mut unique = tokens.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), tokens.len(), "distinct tokens");
    for t in &tokens {
        assert_eq!(t.len(), 64);
        assert!(t.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(l.session(t).unwrap().user, "bob");
    }
    // One more login ends bob's oldest; nobody else's.
    let alice = l.login("alice", ALICE).unwrap().token;
    let _ = l.login("bob", BOB).unwrap();
    let live = tokens.iter().filter(|t| l.session(t).is_ok()).count();
    assert_eq!(live, account::SESSIONS_PER_USER - 1);
    assert!(l.session(&alice).is_ok());
}

#[test]
fn the_session_table_is_bounded() {
    let dir = tmp("bounded");
    accounts().save(&dir).unwrap();
    let (c, _) = clock();
    let l = Logins::new(dir, 1, FLOOR.lockout, c).with_limits(SessionLimits {
        max: 2,
        ..SessionLimits::default()
    });
    l.login("alice", ALICE).unwrap();
    l.login("bob", BOB).unwrap();
    assert_eq!(l.login("carol", CAROL).unwrap_err(), LoginRefused::Full);
    assert_eq!(l.sessions(), 2);
}

#[test]
fn unknown_users_cost_as_much_as_known_ones() {
    // Enough iterations that the PBKDF2 dominates.
    let dir = tmp("timing");
    let mut a = Accounts::default();
    a.add("alice", Role::Engineer, ALICE, 20_000, [1; 16]).unwrap();
    a.save(&dir).unwrap();
    let (c, _) = clock();
    let l = Logins::new(
        dir,
        1,
        Lockout {
            attempts: 1000,
            first: Duration::from_secs(30),
        },
        c,
    );
    // Load only ever adds time to a run of fixed work, so the fastest of
    // many runs is the cost of the work itself. The three paths are
    // interleaved so a busy spell hits all of them, and a pause in one
    // run cannot move the minimum.
    let once = |user: &str, password: &str| {
        let t = Instant::now();
        let _ = l.login(user, password);
        t.elapsed()
    };
    let big = "x".repeat(1 << 20);
    let (mut known, mut unknown, mut long) = (Duration::MAX, Duration::MAX, Duration::MAX);
    for _ in 0..15 {
        known = known.min(once("alice", "not-the-password"));
        unknown = unknown.min(once("nobody", "not-the-password"));
        long = long.min(once("alice", &big));
    }
    // An unknown user that skipped the hash would cost microseconds
    // against milliseconds, far outside this band.
    let ratio = unknown.as_secs_f64() / known.as_secs_f64();
    assert!(
        (0.5..2.0).contains(&ratio),
        "known {known:?}, unknown {unknown:?}"
    );
    assert!(
        long < known * 4,
        "a 1 MiB password costs one ordinary PBKDF2, not one per byte: {long:?} vs {known:?}"
    );
}

// ---- sessions ---------------------------------------------------------------

#[test]
fn sessions_end_when_idle_when_old_and_on_logout() {
    let dir = tmp("sessions");
    accounts().save(&dir).unwrap();
    let idle = account::SESSION_IDLE.as_secs();
    // The idle limit (12 h since 2026-11-29) is as long as the TTL, so it
    // is watched on a box whose TTL outlasts it.
    let (c, secs) = clock();
    let l = Logins::new(dir.clone(), 1, FLOOR.lockout, c).with_limits(SessionLimits {
        ttl: Duration::from_secs(idle * 4),
        ..SessionLimits::default()
    });
    let s = l.login("alice", ALICE).unwrap();
    assert_eq!(l.session(&s.token).unwrap().role, Role::Engineer);
    secs.fetch_add(idle - 1, Ordering::SeqCst);
    assert!(l.session(&s.token).is_ok(), "used just in time");
    secs.fetch_add(idle - 1, Ordering::SeqCst);
    assert!(l.session(&s.token).is_ok(), "using it restarts the idle time");
    secs.fetch_add(idle, Ordering::SeqCst);
    assert_eq!(l.session(&s.token).unwrap_err(), SessionRefused::Expired);
    assert_eq!(
        l.session(&s.token).unwrap_err(),
        SessionRefused::Unknown,
        "and gone"
    );
    // However busy, a session ends at its TTL.
    let (l, secs) = logins(&dir);
    let s = l.login("alice", ALICE).unwrap();
    let ttl = account::SESSION_TTL.as_secs();
    let step = idle.min(ttl) / 2;
    let mut used = 0;
    while used + step < ttl {
        secs.fetch_add(step, Ordering::SeqCst);
        used += step;
        assert!(l.session(&s.token).is_ok());
    }
    secs.fetch_add(ttl - used, Ordering::SeqCst);
    assert_eq!(l.session(&s.token).unwrap_err(), SessionRefused::Expired);
    // Logout.
    let s = l.login("alice", ALICE).unwrap();
    assert_eq!(l.logout(&s.token).unwrap().user, "alice");
    assert_eq!(l.session(&s.token).unwrap_err(), SessionRefused::Unknown);
    assert_eq!(l.logout(&s.token), None);
}

// ---- a 12-hour account session (Nick, 2026-11-29) -----------------------------
//
// A person signed in at the bench is not asked again while working: an
// account's session lasts 12 hours from its login (`expires_in_s` and the
// cookie's Max-Age) and idles out after 12 hours unused, by default. PIN
// sessions keep 15 min idle and 1 h (a_pin_login_sets_an_httponly_cookie_
// the_page_never_sees), the lockouts are as they were, and a limit set on
// the box still wins over the default.

const TWELVE_HOURS: u64 = 12 * 3600;

#[test]
fn an_accounts_session_lasts_12_hours_and_idles_out_after_12_hours_by_default() {
    let dir = tmp("idle12");
    accounts().save(&dir).unwrap();
    // The default limits: 12 h to live, 12 h idle.
    let (l, secs) = logins(&dir);
    let s = l.login("alice", ALICE).unwrap();
    assert_eq!(s.idle, Duration::from_secs(TWELVE_HOURS), "{s:?}");
    assert_eq!(s.ttl, Duration::from_secs(TWELVE_HOURS), "{s:?}");
    // Idle past the old 15 minutes, then past the old hour: still in.
    secs.fetch_add(901, Ordering::SeqCst);
    assert!(l.session(&s.token).is_ok(), "15 min and 1 s unused");
    secs.fetch_add(3600, Ordering::SeqCst);
    assert!(
        l.session(&s.token).is_ok(),
        "1 h 15 min 1 s from the login, 1 h unused"
    );
    // Unused for another 10 h 45 min: still in, to the last second of its 12 h.
    secs.fetch_add(TWELVE_HOURS - 1 - 901 - 3600, Ordering::SeqCst);
    assert!(l.session(&s.token).is_ok(), "11 h 59 min 59 s from the login");
    secs.fetch_add(1, Ordering::SeqCst);
    assert_eq!(
        l.session(&s.token).unwrap_err(),
        SessionRefused::Expired,
        "12 h from the login is the end however recent the use"
    );
    // Left unused for 12 h: refused, and a replay of it stays refused.
    let s = l.login("alice", ALICE).unwrap();
    secs.fetch_add(TWELVE_HOURS, Ordering::SeqCst);
    assert_eq!(l.session(&s.token).unwrap_err(), SessionRefused::Expired);
    assert_eq!(l.session(&s.token).unwrap_err(), SessionRefused::Unknown);
    // The idle limit itself, on a box whose TTL outlasts it.
    let (c, secs) = clock();
    let l = Logins::new(dir, 1, FLOOR.lockout, c).with_limits(SessionLimits {
        ttl: Duration::from_secs(TWELVE_HOURS * 4),
        ..SessionLimits::default()
    });
    assert_eq!(l.limits().idle, Duration::from_secs(TWELVE_HOURS));
    let s = l.login("bob", BOB).unwrap();
    secs.fetch_add(TWELVE_HOURS - 1, Ordering::SeqCst);
    assert!(l.session(&s.token).is_ok(), "used 1 s inside 12 h");
    secs.fetch_add(TWELVE_HOURS - 1, Ordering::SeqCst);
    assert!(l.session(&s.token).is_ok(), "the use restarted the 12 h");
    secs.fetch_add(TWELVE_HOURS, Ordering::SeqCst);
    assert_eq!(
        l.session(&s.token).unwrap_err(),
        SessionRefused::Expired,
        "12 h unused"
    );
    for _ in 0..3 {
        assert_eq!(
            l.session(&s.token).unwrap_err(),
            SessionRefused::Unknown,
            "a token replayed after it expired is never taken again"
        );
    }
    assert!(l.login("bob", BOB).is_ok(), "and a new login works");
}

#[test]
fn an_idle_limit_set_on_the_box_still_wins_over_the_default() {
    for limit in [1, 60, 900, 86_400] {
        let dir = tmp("idle-set");
        accounts().save(&dir).unwrap();
        let (c, secs) = clock();
        let l = Logins::new(dir, 1, FLOOR.lockout, c).with_limits(SessionLimits {
            idle: Duration::from_secs(limit),
            ttl: Duration::from_secs(limit * 4),
            ..SessionLimits::default()
        });
        assert_eq!(l.limits().idle, Duration::from_secs(limit));
        let s = l.login("alice", ALICE).unwrap();
        assert_eq!(s.idle, Duration::from_secs(limit), "{limit} s: {s:?}");
        secs.fetch_add(limit - 1, Ordering::SeqCst);
        assert!(l.session(&s.token).is_ok(), "{limit} s: used 1 s inside it");
        secs.fetch_add(limit, Ordering::SeqCst);
        assert_eq!(
            l.session(&s.token).unwrap_err(),
            SessionRefused::Expired,
            "{limit} s: idle past the box's own limit"
        );
    }
}

/// `idle_s` is a whole, positive number of seconds.
fn idle_s(body: &Json) -> u64 {
    let n = body["idle_s"]
        .as_u64()
        .unwrap_or_else(|| panic!("idle_s is not a whole number of seconds: {body}"));
    assert!(n > 0, "idle_s is never 0: {body}");
    n
}

#[test]
fn an_account_login_and_its_session_report_12_hours_to_live_and_idle() {
    let b = Bench::with_accounts(Some(accounts()));
    // A machine's login: the token in the body.
    let r = login(b.addr, "alice", ALICE);
    assert_eq!(r.status, 200, "{r:?}");
    let body = r.json();
    assert_eq!(idle_s(&body), TWELVE_HOURS, "{body}");
    assert_eq!(body["expires_in_s"], TWELVE_HOURS, "{body}");
    let token = body["token"].as_str().unwrap().to_string();
    let me = request(b.addr, "GET", "/api/session", Some(&token), "");
    assert_eq!(me.status, 200, "{me:?}");
    assert_eq!(idle_s(&me.json()), TWELVE_HOURS, "{me:?}");
    // The page's login: the session in a cookie.
    let r = raw(
        b.addr,
        "POST",
        "/api/login",
        &PAGE,
        &json!({ "user": "bob", "password": BOB }).to_string(),
    );
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(idle_s(&r.json()), TWELVE_HOURS, "{r:?}");
    assert_eq!(r.json()["expires_in_s"], TWELVE_HOURS, "{r:?}");
    let s = r.session();
    assert_eq!(
        r.set_cookies(),
        [account_cookie_for(&s).as_str()],
        "the cookie lives as long as the session"
    );
    let me = page(b.addr, "GET", "/api/session", &s, "");
    assert_eq!(me.status, 200, "{me:?}");
    assert_eq!(idle_s(&me.json()), TWELVE_HOURS, "{me:?}");
}

#[test]
fn a_pin_login_never_reports_an_idle_limit_of_0() {
    let b = Bench::with_accounts(None);
    let r = pin_login(b.addr, "operator", OPERATOR_PIN);
    assert_eq!(r.status, 200, "{r:?}");
    idle_s(&r.json());
    let me = page(b.addr, "GET", "/api/session", &r.session(), "");
    assert_eq!(me.status, 200, "{me:?}");
    idle_s(&me.json());
}

#[test]
fn an_account_session_used_now_and_then_works_for_12_hours_and_not_a_second_more() {
    let b = Bench::with_accounts(Some(accounts()));
    let bob = token_of(&login(b.addr, "bob", BOB));
    let r = raw(
        b.addr,
        "POST",
        "/api/login",
        &PAGE,
        &json!({ "user": "alice", "password": ALICE }).to_string(),
    );
    assert_eq!(r.status, 200, "{r:?}");
    let alice = r.session();
    // 15 min 1 s unused: both still in, by bearer and by cookie.
    b.clock.fetch_add(901, Ordering::SeqCst);
    let r = request(b.addr, "GET", "/api/session", Some(&bob), "");
    assert_eq!(
        r.status, 200,
        "bob's bearer session after 15 min 1 s unused: {r:?}"
    );
    let r = page(b.addr, "GET", "/api/session", &alice, "");
    assert_eq!(r.status, 200, "alice's cookie after 15 min 1 s unused: {r:?}");
    assert!(!r.cleared(), "{r:?}");
    // 45 min unused (59 min 1 s from the login): still in.
    b.clock.fetch_add(45 * 60, Ordering::SeqCst);
    let r = request(b.addr, "GET", "/api/modules", Some(&bob), "");
    assert_eq!(
        r.status, 200,
        "a read on bob's session after 45 min unused: {r:?}"
    );
    let r = page(b.addr, "GET", "/api/session", &alice, "");
    assert_eq!(r.status, 200, "alice's cookie after 45 min unused: {r:?}");
    // Past the old hour, then every 3 h to the last second of the 12 h.
    let mut t = 901 + 45 * 60;
    for gap in [
        3 * 3600,
        3 * 3600,
        3 * 3600,
        TWELVE_HOURS - 1 - (901 + 45 * 60 + 9 * 3600),
    ] {
        b.clock.fetch_add(gap, Ordering::SeqCst);
        t += gap;
        let r = request(b.addr, "GET", "/api/session", Some(&bob), "");
        assert_eq!(r.status, 200, "bob's bearer session {t} s from the login: {r:?}");
        let r = page(b.addr, "GET", "/api/session", &alice, "");
        assert_eq!(r.status, 200, "alice's cookie {t} s from the login: {r:?}");
    }
    assert_eq!(t, TWELVE_HOURS - 1);
    // 12 h from the login is the end.
    b.clock.fetch_add(1, Ordering::SeqCst);
    let r = request(b.addr, "GET", "/api/session", Some(&bob), "");
    assert_eq!(r.status, 401, "12 h from the login: {r:?}");
    let r = page(b.addr, "GET", "/api/session", &alice, "");
    assert_eq!(r.status, 401, "12 h from the login: {r:?}");
    assert!(r.cleared(), "{r:?}");
}

#[test]
fn an_expired_account_session_replayed_is_refused_every_time() {
    let b = Bench::with_accounts(Some(accounts()));
    let id = b.param(0.5);
    let bob = token_of(&login(b.addr, "bob", BOB));
    b.clock.fetch_add(TWELVE_HOURS + 1, Ordering::SeqCst);
    let r = request(b.addr, "GET", "/api/session", Some(&bob), "");
    assert_eq!(r.status, 401, "12 h unused: {r:?}");
    assert_eq!(r.error(), "session expired; log in again", "{r:?}");
    for k in 0..(FLOOR.lockout.attempts * 2) {
        let r = request(b.addr, "GET", "/api/session", Some(&bob), "");
        assert_eq!(r.status, 401, "replay {k}: {r:?}");
        let r = b.apply_session(id, &bob, None);
        assert_eq!(r.status, 401, "replay {k} on a write: {r:?}");
    }
    assert_eq!(b.speed(), json!(1.5), "nothing was applied");
    // The replays count toward no lockout: bob signs in again at once.
    let r = login(b.addr, "bob", BOB);
    assert_eq!(r.status, 200, "{r:?}");
    let again = token_of(&r);
    assert_ne!(again, bob);
    assert_eq!(
        request(b.addr, "GET", "/api/session", Some(&again), "").status,
        200
    );
}

#[test]
fn disabling_an_account_or_changing_it_ends_its_sessions() {
    let dir = tmp("revoke");
    let mut a = accounts();
    a.save(&dir).unwrap();
    let (l, _) = logins(&dir);
    let s = l.login("alice", ALICE).unwrap();
    let other = l.login("bob", BOB).unwrap();
    a.set_disabled("alice", true).unwrap();
    a.save(&dir).unwrap();
    assert_eq!(l.session(&s.token).unwrap_err(), SessionRefused::Revoked);
    assert_eq!(
        l.login("alice", ALICE).unwrap_err(),
        LoginRefused::Wrong,
        "a disabled account looks like a wrong password"
    );
    assert!(l.session(&other.token).is_ok(), "others keep theirs");
    a.set_disabled("alice", false).unwrap();
    a.save(&dir).unwrap();
    let s = l.login("alice", ALICE).unwrap();
    a.passwd("alice", "a-new-password-1", 1, [9; 16]).unwrap();
    a.save(&dir).unwrap();
    assert_eq!(l.session(&s.token).unwrap_err(), SessionRefused::Revoked);
    assert_eq!(l.login("alice", ALICE).unwrap_err(), LoginRefused::Wrong);
    assert!(l.login("alice", "a-new-password-1").is_ok());
    // Removing the file ends every session (the box is back on PINs).
    std::fs::remove_file(dir.join(account::FILE)).unwrap();
    assert_eq!(l.session(&other.token).unwrap_err(), SessionRefused::Revoked);
    assert_eq!(l.login("bob", BOB).unwrap_err(), LoginRefused::NoAccounts);
}

// ---- over the API -----------------------------------------------------------

#[test]
fn pins_work_until_accounts_exist_then_only_sessions_do() {
    let b = Bench::with_accounts(None);
    assert_eq!(get(b.addr, "/api/policy").json()["credentials"], "pins");
    let r = login(b.addr, "alice", ALICE);
    assert_eq!(r.status, 409, "no accounts yet: {r:?}");
    let id = b.param(0.5);
    let r = b.apply_pin(id, "operator", OPERATOR_PIN);
    assert_eq!(r.status, 200, "PINs as before: {r:?}");
    assert_eq!(r.json()["user"], Json::Null);
    assert_eq!(b.approver().as_deref(), Some("operator (PIN)"));

    accounts().save(&b.state).unwrap();
    assert_eq!(get(b.addr, "/api/policy").json()["credentials"], "accounts");
    let id = b.param(0.75);
    for (role, pin) in [("operator", OPERATOR_PIN), ("engineer", ENGINEER_PIN)] {
        let r = b.apply_pin(id, role, pin);
        assert_eq!(r.status, 403, "{r:?}");
        assert!(r.error().contains("role PINs are off"), "{r:?}");
    }
    assert_eq!(b.speed(), json!(0.5), "nothing applied by PIN");
    let bob = login(b.addr, "bob", BOB);
    assert_eq!(bob.status, 200, "{bob:?}");
    assert!(bob.head.contains("Cache-Control: no-store"), "{}", bob.head);
    let j = bob.json();
    assert_eq!(
        (j["user"].as_str(), j["role"].as_str()),
        (Some("bob"), Some("operator"))
    );
    let token = j["token"].as_str().unwrap().to_string();
    let r = b.apply_session(id, &token, None);
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(r.json()["user"], "bob");
    assert_eq!(b.speed(), json!(0.75));
    assert_eq!(b.approver().as_deref(), Some("bob (operator)"));
    let p = get(b.addr, &format!("/api/proposals/{id}")).json();
    assert_eq!(p["approved_by"], "bob");
    // The undo, by the same person.
    let prev = r.json()["previous"].as_str().unwrap().to_string();
    let r = request(
        b.addr,
        "POST",
        &format!("/api/snapshots/{prev}/rollback"),
        Some(&token),
        "{}",
    );
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(b.speed(), json!(0.5));
    // Every apply and rollback the session made names bob in the audit.
    let log = audit(b.addr);
    let acts: Vec<&Json> = log
        .iter()
        .filter(|e| e["user"] == "bob" && e["path"].as_str().unwrap().contains("/api/"))
        .collect();
    assert!(
        acts.iter()
            .any(|e| e["path"].as_str().unwrap().ends_with("/apply") && e["status"] == 200)
    );
    assert!(
        acts.iter()
            .any(|e| e["path"].as_str().unwrap().ends_with("/rollback") && e["status"] == 200)
    );
    for e in &acts {
        assert_eq!(e["role"], "operator", "{e}");
    }
    assert!(
        log.iter()
            .any(|e| e["path"] == "/api/login" && e["user"] == "bob" && e["status"] == 200)
    );
    // The PIN refusals are audited too, without a person.
    assert!(
        log.iter()
            .any(|e| e["status"] == 403 && e["detail"].as_str().unwrap().contains("role PINs are off"))
    );
    assert_secrets_kept(&b, &[&token]);
}

#[test]
fn a_session_cannot_escalate_its_role() {
    let b = Bench::with_accounts(Some(accounts()));
    let bob = login(b.addr, "bob", BOB).json()["token"]
        .as_str()
        .unwrap()
        .to_string();
    // A logic change needs an engineer: an operator session is refused
    // before anything else, whatever the body claims.
    let (id, _) = b.propose(&json!({ "kind": "module", "manifest": MANIFEST, "source": SOURCE_V2 }));
    let replay = {
        let r = request(
            b.addr,
            "POST",
            &format!("/api/proposals/{id}/replay"),
            Some(&bob),
            "{}",
        );
        assert_eq!(r.status, 201, "a session can replay: {r:?}");
        r.json()["replay"].as_u64().unwrap()
    };
    let r = b.apply_session(id, &bob, Some(replay));
    assert_eq!(r.status, 403, "{r:?}");
    assert!(r.error().contains("engineer role"), "{r:?}");
    for body in [
        json!({ "role": "engineer", "pin": ENGINEER_PIN, "replay": replay }),
        json!({ "role": "integrator", "replay": replay }),
        json!({ "pin": "x", "replay": replay }),
    ] {
        let r = request(
            b.addr,
            "POST",
            &format!("/api/proposals/{id}/apply"),
            Some(&bob),
            &body.to_string(),
        );
        assert_eq!(r.status, 400, "{body}: {r:?}");
        assert!(
            r.error().contains("approves as its account (bob, operator)"),
            "{r:?}"
        );
    }
    // A made-up token, or one a letter off, is no session.
    let mut forged = bob.clone().into_bytes();
    forged[0] = if forged[0] == b'a' { b'b' } else { b'a' };
    for t in [String::from_utf8(forged).unwrap(), "f".repeat(64), String::new()] {
        let r = b.apply_session(id, &t, Some(replay));
        assert_eq!(r.status, 401, "{r:?}");
    }
    assert_eq!(b.source(), SOURCE, "nothing applied");
    // The engineer applies it, as herself.
    let alice = login(b.addr, "alice", ALICE).json()["token"]
        .as_str()
        .unwrap()
        .to_string();
    let r = b.apply_session(id, &alice, Some(replay));
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(b.approver().as_deref(), Some("alice (engineer)"));
    let log = audit(b.addr);
    let refused: Vec<&Json> = log
        .iter()
        .filter(|e| {
            e["path"].as_str().unwrap().ends_with("/apply") && e["status"] != 200 && e["status"] != 202
        })
        .collect();
    assert!(
        !refused.iter().all(|e| e["user"] != "bob"),
        "bob's refusals name him"
    );
    for e in refused.iter().filter(|e| e["status"] == 403) {
        assert_eq!(
            (e["user"].as_str(), e["role"].as_str()),
            (Some("bob"), Some("operator")),
            "{e}"
        );
    }
    assert_secrets_kept(&b, &[&bob, &alice]);
}

#[test]
fn api_logins_lock_out_and_logged_out_or_expired_sessions_are_refused() {
    let b = Bench::with_accounts(Some(accounts()));
    for k in 0..FLOOR.lockout.attempts {
        let r = login(b.addr, "alice", &format!("guess-{k}-zzzz"));
        assert_eq!(r.status, 403, "{r:?}");
        assert_eq!(r.error(), "wrong user or password");
    }
    let r = login(b.addr, "alice", ALICE);
    assert_eq!(r.status, 429, "{r:?}");
    assert!(r.head.contains("Retry-After: 30"), "{}", r.head);
    assert!(!r.body.contains("token"), "{r:?}");
    let bob = login(b.addr, "bob", BOB).json()["token"]
        .as_str()
        .unwrap()
        .to_string();
    let id = b.param(0.5);
    // Logout ends it.
    let r = request(b.addr, "POST", "/api/logout", Some(&bob), "");
    assert_eq!(r.status, 200, "{r:?}");
    let r = b.apply_session(id, &bob, None);
    assert_eq!(r.status, 401, "{r:?}");
    let r = request(b.addr, "POST", "/api/logout", Some(&bob), "");
    assert_eq!(r.status, 401, "{r:?}");
    let r = request(b.addr, "POST", "/api/logout", Some(TOKEN), "");
    assert_eq!(r.status, 400, "the box token is no session: {r:?}");
    // Idle past the limit: refused, and told why.
    let bob = login(b.addr, "bob", BOB).json()["token"]
        .as_str()
        .unwrap()
        .to_string();
    b.clock
        .fetch_add(account::SESSION_IDLE.as_secs(), Ordering::SeqCst);
    let r = b.apply_session(id, &bob, None);
    assert_eq!(r.status, 401, "{r:?}");
    assert_eq!(r.error(), "session expired; log in again");
    // Disabled while logged in.
    let bob = login(b.addr, "bob", BOB).json()["token"]
        .as_str()
        .unwrap()
        .to_string();
    let mut a = accounts();
    a.set_disabled("bob", true).unwrap();
    a.save(&b.state).unwrap();
    let r = b.apply_session(id, &bob, None);
    assert_eq!(r.status, 401, "{r:?}");
    assert!(r.error().contains("disabled or changed"), "{r:?}");
    assert_eq!(login(b.addr, "bob", BOB).status, 403);
    assert_eq!(b.speed(), json!(1.5), "nothing applied");
    // Locked-out refusals are logged, not audited (an unauthenticated
    // flood cannot fill the audit log); wrong passwords are audited.
    let log = audit(b.addr);
    let wrong = log
        .iter()
        .filter(|e| e["path"] == "/api/login" && e["status"] == 403)
        .count();
    assert!(wrong >= usize::try_from(FLOOR.lockout.attempts).unwrap());
    assert!(
        !log.iter()
            .any(|e| e["path"] == "/api/login" && e["status"] == 429)
    );
    assert!(b.logs().iter().any(|l| l.contains("logins locked")));
}

#[test]
fn secrets_never_reach_logs_audit_or_errors() {
    let b = Bench::with_accounts(Some(accounts()));
    let mut answers = Vec::new();
    // A password typed into the user field, a malformed body quoting the
    // password, extra fields, a password in the URL.
    answers.push(login(b.addr, ALICE, ALICE));
    answers.push(request(
        b.addr,
        "POST",
        "/api/login",
        None,
        &format!("{{\"user\": \"alice\", \"password\": \"{ALICE}\""),
    ));
    answers.push(request(
        b.addr,
        "POST",
        "/api/login",
        None,
        &json!({ "user": "alice", "password": ALICE, "role": "integrator" }).to_string(),
    ));
    answers.push(request(
        b.addr,
        "POST",
        &format!("/api/login?password={ALICE}"),
        None,
        "{}",
    ));
    for a in &answers {
        assert!([400, 403].contains(&a.status), "{a:?}");
        assert!(!a.body.contains(ALICE), "{a:?}");
    }
    let ok = login(b.addr, "alice", ALICE);
    let token = ok.json()["token"].as_str().unwrap().to_string();
    let id = b.param(0.5);
    assert_eq!(b.apply_session(id, &token, None).status, 200);
    assert_secrets_kept(&b, &[&token]);
}

#[test]
fn the_box_token_alone_never_approves_once_accounts_exist() {
    let b = Bench::with_accounts(Some(accounts()));
    // The box token alone still drafts; it never approves with accounts.
    let id = b.param(0.5);
    let r = request(
        b.addr,
        "POST",
        &format!("/api/proposals/{id}/apply"),
        Some(TOKEN),
        "{}",
    );
    assert_eq!(r.status, 403, "{r:?}");
    // MCP takes the box token only: a person's session is refused there.
    let alice = login(b.addr, "alice", ALICE).json()["token"]
        .as_str()
        .unwrap()
        .to_string();
    let r = request(
        b.addr,
        "POST",
        "/mcp",
        Some(&alice),
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string(),
    );
    assert_eq!(r.status, 401, "{r:?}");
    let r = request(b.addr, "POST", "/api/login", None, "not json");
    assert_eq!(r.status, 400);
    assert_eq!(
        r.error(),
        "expected JSON {\"user\": ..., \"password\": ...} or {\"role\": ..., \"pin\": ...}"
    );
}

// ---- browser sessions: role-PIN logins, the cookie, CSRF -------------------------

/// What the canvas's `fetch` sends on the box's own page: the custom
/// header and the page's origin (the bench's requests say `Host: box`).
const PAGE: [(&str, &str); 2] = [("X-Helmsman-Request", "1"), ("Origin", "http://box")];

/// The exact cookie a browser login sets for `token`.
fn cookie_for(token: &str) -> String {
    format!("helmsman_session={token}; HttpOnly; SameSite=Strict; Path=/api; Max-Age=3600")
}

/// The exact cookie a browser login to an account sets for `token`: its
/// session lives 12 h (Nick, 2026-11-29), a PIN's still 1 h.
fn account_cookie_for(token: &str) -> String {
    format!("helmsman_session={token}; HttpOnly; SameSite=Strict; Path=/api; Max-Age=43200")
}

/// A request with these headers (beside `Host: box` and a JSON
/// `Content-Type` unless one is given).
fn raw(addr: SocketAddr, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Resp {
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: box\r\n");
    for (k, v) in headers {
        let _ = write!(head, "{k}: {v}\r\n");
    }
    if !headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("content-type"))
    {
        head.push_str("Content-Type: application/json\r\n");
    }
    let raw = format!("{head}Content-Length: {}\r\n\r\n{body}", body.len());
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    s.write_all(raw.as_bytes()).unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    Resp {
        status: head.get(9..12).and_then(|s| s.parse().ok()).unwrap_or(0),
        head: head.into(),
        body: body.into(),
    }
}

/// The page's request with its session cookie.
fn page(addr: SocketAddr, method: &str, path: &str, session: &str, body: &str) -> Resp {
    let cookie = format!("helmsman_session={session}");
    let mut h = PAGE.to_vec();
    h.push(("Cookie", &cookie));
    raw(addr, method, path, &h, body)
}

impl Resp {
    /// The `Set-Cookie` lines, as sent.
    fn set_cookies(&self) -> Vec<&str> {
        self.head
            .lines()
            .filter_map(|l| l.strip_prefix("Set-Cookie: "))
            .collect()
    }

    /// The session a browser login set.
    fn session(&self) -> String {
        let c = self.set_cookies();
        assert_eq!(c.len(), 1, "{self:?}");
        c[0].strip_prefix("helmsman_session=")
            .and_then(|r| r.split(';').next())
            .unwrap()
            .to_string()
    }

    fn cleared(&self) -> bool {
        self.set_cookies() == ["helmsman_session=; HttpOnly; SameSite=Strict; Path=/api; Max-Age=0"]
    }
}

fn pin_login(addr: SocketAddr, role: &str, pin: &str) -> Resp {
    raw(
        addr,
        "POST",
        "/api/login",
        &PAGE,
        &json!({ "role": role, "pin": pin }).to_string(),
    )
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

#[test]
fn a_pin_login_sets_an_httponly_cookie_the_page_never_sees() {
    let b = Bench::with_accounts(None);
    let r = pin_login(b.addr, "operator", OPERATOR_PIN);
    assert_eq!(r.status, 200, "{r:?}");
    let s = r.session();
    assert!(is_hex64(&s), "{s}");
    assert_eq!(r.set_cookies(), [cookie_for(&s).as_str()], "the flags, exactly");
    assert!(
        !r.head.to_ascii_lowercase().contains("secure"),
        "plain http: {}",
        r.head
    );
    assert!(r.head.contains("Cache-Control: no-store"), "{}", r.head);
    assert!(!r.body.contains(&s), "the token is never in the body: {r:?}");
    let body = r.json();
    assert_eq!(body.get("token"), None, "{body}");
    assert_eq!(
        (
            body["user"].clone(),
            body["role"].as_str(),
            body["credential"].as_str()
        ),
        (Json::Null, Some("operator"), Some("pin"))
    );
    assert_eq!(body["expires_in_s"], 3600);
    assert_eq!(body["idle_s"], 900);

    // Who is this? The page asks after a reload.
    let who = page(b.addr, "GET", "/api/session", &s, "");
    assert_eq!(who.status, 200, "{who:?}");
    let me = who.json();
    assert_eq!(
        (me["role"].as_str(), me["credential"].as_str(), me["via"].as_str()),
        (Some("operator"), Some("pin"), Some("cookie"))
    );
    assert_eq!(get(b.addr, "/api/session").status, 401, "no cookie: nobody");

    // The cookie session approves as its role, with no PIN in the body.
    let id = b.param(0.5);
    let r = page(b.addr, "POST", &format!("/api/proposals/{id}/apply"), &s, "{}");
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(
        (r.json()["role"].as_str(), r.json()["user"].clone()),
        (Some("operator"), Json::Null)
    );
    assert_eq!(b.speed(), json!(0.5));
    assert_eq!(b.approver().as_deref(), Some("operator (PIN)"));
    // As wide as the token: it drafts and replays too.
    let r = page(
        b.addr,
        "POST",
        "/api/proposals",
        &s,
        &json!({ "kind": "param", "module": "conveyor", "param": "speed", "value": 0.6 }).to_string(),
    );
    assert_eq!(r.status, 201, "{r:?}");
    let log = audit(b.addr);
    let login = log.iter().find(|e| e["path"] == "/api/login").unwrap();
    assert_eq!(
        (login["status"].as_u64(), login["role"].as_str()),
        (Some(200), Some("operator"))
    );
    assert_eq!(login["user"], Json::Null, "a PIN names a role, not a person");
    assert!(log.iter().any(|e| e["path"].as_str().unwrap().ends_with("/apply")
        && e["status"] == 200
        && e["role"] == "operator"));

    // A machine logging in with a PIN (no browser header) gets a bearer
    // token in the body and no cookie, as account logins always did.
    let machine = raw(
        b.addr,
        "POST",
        "/api/login",
        &[],
        &json!({ "role": "engineer", "pin": ENGINEER_PIN }).to_string(),
    );
    assert_eq!(machine.status, 200, "{machine:?}");
    assert_eq!(machine.set_cookies(), Vec::<&str>::new());
    let bearer_tok = machine.json()["token"].as_str().unwrap().to_string();
    assert!(is_hex64(&bearer_tok));
    let me = request(b.addr, "GET", "/api/session", Some(&bearer_tok), "");
    assert_eq!(
        (me.json()["role"].as_str(), me.json()["via"].as_str()),
        (Some("engineer"), Some("bearer"))
    );
    assert_secrets_kept(&b, &[&s, &bearer_tok]);
}

/// Card read-lock: a read takes the page's cookie alone, with no
/// same-origin proof (a read changes nothing, the cookie is
/// `SameSite=Strict`, and the canvas's `EventSource` cannot send a
/// header); a cookie the box did not issue is 401 and cleared; and a
/// write on the cookie still needs the proof.
#[test]
fn a_cookie_alone_reads_but_still_cannot_write() {
    let b = Bench::with_accounts(None);
    let s = pin_login(b.addr, "operator", OPERATOR_PIN).session();
    let cookie = format!("helmsman_session={s}");
    for path in ["/api/modules", "/api/signals", "/api/session", "/api/projects"] {
        let r = raw(b.addr, "GET", path, &[("Cookie", &cookie)], "");
        assert!(
            r.status == 200 || r.status == 404,
            "GET {path} on the cookie alone: {r:?}"
        );
        assert!(
            r.set_cookies().is_empty(),
            "a read neither sets nor clears the cookie: {r:?}"
        );
    }
    // The values stream, as an EventSource opens it: the cookie, nothing
    // else. Only the head is read: the stream stays open for minutes.
    let mut stream = TcpStream::connect(b.addr).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(
        stream,
        "GET /api/events HTTP/1.1\r\nHost: box\r\nAccept: text/event-stream\r\nCookie: {cookie}\r\n\r\n"
    )
    .unwrap();
    let mut head = [0u8; 15];
    stream.read_exact(&mut head).unwrap();
    assert_eq!(&head, b"HTTP/1.1 200 OK", "the stream opens on the cookie alone");
    drop(stream);
    // Not the box's cookie: 401, and the browser is told to drop it.
    let fake = format!("helmsman_session={}", "a".repeat(64));
    let r = raw(b.addr, "GET", "/api/modules", &[("Cookie", &fake)], "");
    assert_eq!(r.status, 401, "{r:?}");
    assert!(r.cleared(), "{r:?}");
    // Without any credential: 401, and nothing to clear.
    let r = raw(b.addr, "GET", "/api/modules", &[], "");
    assert_eq!(r.status, 401, "{r:?}");
    assert!(r.set_cookies().is_empty(), "{r:?}");
    // A write on the cookie alone is still 403: the proof is for writes.
    let id = b.param(0.5);
    let r = raw(
        b.addr,
        "POST",
        &format!("/api/proposals/{id}/apply"),
        &[("Cookie", &cookie)],
        "{}",
    );
    assert_eq!(r.status, 403, "{r:?}");
}

#[test]
#[allow(clippy::too_many_lines)]
fn a_cookie_without_a_same_origin_proof_is_refused() {
    let b = Bench::with_accounts(None);
    let s = pin_login(b.addr, "operator", OPERATOR_PIN).session();
    let id = b.param(0.5);
    let apply = format!("/api/proposals/{id}/apply");
    let cookie = format!("helmsman_session={s}");
    let c = cookie.as_str();
    let forged: Vec<(&str, Vec<(&str, &str)>)> = vec![
        ("no custom header", vec![("Origin", "http://box"), ("Cookie", c)]),
        (
            "custom header not 1",
            vec![
                ("X-Helmsman-Request", "0"),
                ("Origin", "http://box"),
                ("Cookie", c),
            ],
        ),
        (
            "custom header twice",
            vec![
                ("X-Helmsman-Request", "1"),
                ("X-Helmsman-Request", "1"),
                ("Origin", "http://box"),
                ("Cookie", c),
            ],
        ),
        (
            "another site",
            vec![
                ("X-Helmsman-Request", "1"),
                ("Origin", "http://evil.example"),
                ("Cookie", c),
            ],
        ),
        (
            "another port",
            vec![
                ("X-Helmsman-Request", "1"),
                ("Origin", "http://box:8081"),
                ("Cookie", c),
            ],
        ),
        (
            "https is another origin",
            vec![
                ("X-Helmsman-Request", "1"),
                ("Origin", "https://box"),
                ("Cookie", c),
            ],
        ),
        (
            "an opaque origin",
            vec![("X-Helmsman-Request", "1"), ("Origin", "null"), ("Cookie", c)],
        ),
        (
            "two origins",
            vec![
                ("X-Helmsman-Request", "1"),
                ("Origin", "http://box"),
                ("Origin", "http://evil.example"),
                ("Cookie", c),
            ],
        ),
        (
            "cross-site referer",
            vec![
                ("X-Helmsman-Request", "1"),
                ("Referer", "http://evil.example/x"),
                ("Cookie", c),
            ],
        ),
        (
            "a referer that only starts like the box",
            vec![
                ("X-Helmsman-Request", "1"),
                ("Referer", "http://box.evil.example/"),
                ("Cookie", c),
            ],
        ),
        (
            "neither origin nor referer",
            vec![("X-Helmsman-Request", "1"), ("Cookie", c)],
        ),
        (
            "a form post",
            vec![
                ("Content-Type", "application/x-www-form-urlencoded"),
                ("Origin", "http://evil.example"),
                ("Cookie", c),
            ],
        ),
    ];
    for (what, headers) in &forged {
        let r = raw(b.addr, "POST", &apply, headers, "{}");
        assert_eq!(r.status, 403, "{what}: {r:?}");
        assert_eq!(
            r.set_cookies(),
            Vec::<&str>::new(),
            "a forgery cannot clear it: {what}"
        );
        let r = raw(b.addr, "POST", "/api/logout", headers, "");
        assert_eq!(r.status, 403, "logout CSRF, {what}: {r:?}");
    }
    let r = raw(b.addr, "POST", &apply, &forged[11].1, "role=operator&pin=x");
    assert_eq!(r.status, 403, "{r:?}");
    assert_eq!(b.speed(), json!(1.5), "nothing applied");
    // A forged login is refused too (login CSRF), and a form cannot log in.
    let r = raw(
        b.addr,
        "POST",
        "/api/login",
        &[("X-Helmsman-Request", "1"), ("Origin", "http://evil.example")],
        &json!({ "role": "operator", "pin": OPERATOR_PIN }).to_string(),
    );
    assert_eq!((r.status, r.set_cookies().len()), (403, 0), "{r:?}");
    let r = raw(
        b.addr,
        "POST",
        "/api/login",
        &[("Content-Type", "text/plain")],
        &json!({ "role": "operator", "pin": OPERATOR_PIN }).to_string(),
    );
    assert_eq!(r.status, 415, "{r:?}");
    // None of that ended the session: the real page still works, by Origin
    // or (no Origin) by a Referer on the box.
    let r = raw(
        b.addr,
        "POST",
        &apply,
        &[
            ("X-Helmsman-Request", "1"),
            ("Referer", "http://box/?review"),
            ("Cookie", c),
        ],
        "{}",
    );
    assert_eq!(r.status, 200, "{r:?}");
    // CSRF refusals are logged, not audited: no flood can fill the log.
    assert!(
        !audit(b.addr).iter().any(|e| e["status"] == 403),
        "{:?}",
        audit(b.addr)
    );
    assert!(b.logs().iter().any(|l| l.contains("another site")));
    assert_secrets_kept(&b, &[&s]);
}

#[test]
fn an_authorization_header_wins_over_the_cookie() {
    let b = Bench::with_accounts(None);
    let engineer = pin_login(b.addr, "engineer", ENGINEER_PIN).session();
    let cookie = format!("helmsman_session={engineer}");
    let c = cookie.as_str();
    let id = b.param(0.5);
    let apply = format!("/api/proposals/{id}/apply");
    // A wrong token is not rescued by a good cookie.
    let r = raw(
        b.addr,
        "POST",
        &apply,
        &[PAGE[0], PAGE[1], ("Cookie", c), ("Authorization", "Bearer nope")],
        "{}",
    );
    assert_eq!((r.status, r.error().as_str()), (401, "wrong token"), "{r:?}");
    // The box token with a cookie beside it: the token's call, with no
    // same-origin proof needed (no other site can send the header) and no
    // person; the cookie's role is not used.
    let bearer = format!("Bearer {TOKEN}");
    let r = raw(
        b.addr,
        "POST",
        &apply,
        &[("Cookie", c), ("Authorization", &bearer)],
        "{}",
    );
    assert_eq!(
        r.status, 400,
        "the token approves only with a role and PIN: {r:?}"
    );
    // A bearer session and a cookie session: the bearer's.
    let machine = raw(
        b.addr,
        "POST",
        "/api/login",
        &[],
        &json!({ "role": "operator", "pin": OPERATOR_PIN }).to_string(),
    );
    let op = machine.json()["token"].as_str().unwrap().to_string();
    let bearer = format!("Bearer {op}");
    let me = raw(
        b.addr,
        "GET",
        "/api/session",
        &[("Cookie", c), ("Authorization", &bearer)],
        "",
    );
    assert_eq!(
        (me.json()["role"].as_str(), me.json()["via"].as_str()),
        (Some("operator"), Some("bearer"))
    );
    // MCP never takes a cookie, even from the box's own page.
    let r = raw(
        b.addr,
        "POST",
        "/mcp",
        &[PAGE[0], PAGE[1], ("Cookie", c)],
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string(),
    );
    assert_eq!(r.status, 401, "{r:?}");
    // A GET is a read: the cookie is neither needed nor checked.
    assert_eq!(get(b.addr, "/api/proposals").status, 200);
    assert_secrets_kept(&b, &[&engineer, &op]);
}

#[test]
fn a_cookie_the_box_did_not_issue_is_refused_and_a_login_rotates_it() {
    let b = Bench::with_accounts(None);
    let s = pin_login(b.addr, "operator", OPERATOR_PIN).session();
    let id = b.param(0.5);
    let apply = format!("/api/proposals/{id}/apply");
    let mut off = s.clone().into_bytes();
    off[63] = if off[63] == b'a' { b'b' } else { b'a' };
    let off = String::from_utf8(off).unwrap();
    for forged in [
        "f".repeat(64),
        TOKEN.to_string(),
        String::new(),
        off,
        s.to_uppercase(),
    ] {
        let r = page(b.addr, "POST", &apply, &forged, "{}");
        assert_eq!(r.status, 401, "{forged}: {r:?}");
        assert!(r.cleared(), "the browser is told to drop it: {r:?}");
    }
    // Two session cookies (one of them good): refused, never guessed at.
    let two = format!("helmsman_session=ffff; helmsman_session={s}");
    let r = raw(
        b.addr,
        "POST",
        &apply,
        &[PAGE[0], PAGE[1], ("Cookie", &two)],
        "{}",
    );
    assert_eq!(r.status, 401, "{r:?}");
    let r = raw(
        b.addr,
        "POST",
        &apply,
        &[
            PAGE[0],
            PAGE[1],
            ("Cookie", &format!("helmsman_session={s}")),
            ("Cookie", "helmsman_session=ffff"),
        ],
        "{}",
    );
    assert_eq!(r.status, 401, "{r:?}");
    // Other cookies beside it are ignored.
    let mixed = format!("theme=dark; helmsman_session={s}; x=1");
    let r = raw(b.addr, "GET", "/api/session", &[("Cookie", &mixed)], "");
    assert_eq!(r.status, 200, "{r:?}");
    // A login over a live cookie ends the old session and sets a new one.
    let cookie = format!("helmsman_session={s}");
    let again = raw(
        b.addr,
        "POST",
        "/api/login",
        &[PAGE[0], PAGE[1], ("Cookie", &cookie)],
        &json!({ "role": "operator", "pin": OPERATOR_PIN }).to_string(),
    );
    assert_eq!(again.status, 200, "{again:?}");
    let fresh = again.session();
    assert_ne!(fresh, s);
    assert_eq!(
        page(b.addr, "GET", "/api/session", &s, "").status,
        401,
        "the old one is gone"
    );
    assert_eq!(page(b.addr, "POST", &apply, &fresh, "{}").status, 200);
    assert_eq!(b.speed(), json!(0.5));
    assert_secrets_kept(&b, &[&s, &fresh]);
}

#[test]
fn pin_logins_share_the_pin_lockout() {
    let b = Bench::with_accounts(None);
    for k in 0..FLOOR.lockout.attempts {
        let r = pin_login(b.addr, "engineer", &format!("guess-{k}"));
        assert_eq!((r.status, r.error().as_str()), (403, "wrong PIN"), "{r:?}");
        assert_eq!(r.set_cookies(), Vec::<&str>::new());
    }
    // Locked: the right PIN is not even checked, here or at an apply.
    let r = pin_login(b.addr, "engineer", ENGINEER_PIN);
    assert_eq!(r.status, 429, "{r:?}");
    assert!(r.head.contains("Retry-After: 30"), "{}", r.head);
    assert_eq!(r.set_cookies(), Vec::<&str>::new());
    let id = b.param(0.5);
    assert_eq!(b.apply_pin(id, "operator", OPERATOR_PIN).status, 429, "one gate");
    b.clock.fetch_add(31, Ordering::SeqCst);
    // A PIN past 1 KiB is wrong (and counts), however it starts.
    let too_long = format!("{ENGINEER_PIN}{}", "0".repeat(2000));
    assert_eq!(pin_login(b.addr, "engineer", &too_long).status, 403);
    assert_eq!(
        pin_login(b.addr, "engineer", ENGINEER_PIN).status,
        429,
        "backed off further"
    );
    b.clock.fetch_add(61, Ordering::SeqCst);
    let ok = pin_login(b.addr, "engineer", ENGINEER_PIN);
    assert_eq!(ok.status, 200, "{ok:?}");
    // A role with no PIN set, a made-up role, mixed or partial bodies.
    assert_eq!(pin_login(b.addr, "integrator", "anything-at-all").status, 403);
    assert_eq!(pin_login(b.addr, "root", ENGINEER_PIN).status, 400);
    for body in [
        json!({ "role": "engineer" }),
        json!({ "pin": ENGINEER_PIN }),
        json!({ "role": "engineer", "pin": ENGINEER_PIN, "user": "x" }),
        json!({ "user": "x", "password": "y", "pin": ENGINEER_PIN }),
        json!({ "role": "engineer", "pin": ENGINEER_PIN, "session": "x" }),
    ] {
        let r = raw(b.addr, "POST", "/api/login", &PAGE, &body.to_string());
        assert_eq!(r.status, 400, "{body}: {r:?}");
        assert!(!r.body.contains(ENGINEER_PIN));
    }
    // Wrong PINs are audited with the role; locked refusals only logged.
    let log = audit(b.addr);
    let wrong = log
        .iter()
        .filter(|e| e["path"] == "/api/login" && e["status"] == 403)
        .count();
    assert!(
        wrong >= usize::try_from(FLOOR.lockout.attempts).unwrap(),
        "{log:?}"
    );
    assert!(
        !log.iter()
            .any(|e| e["path"] == "/api/login" && e["status"] == 429)
    );
    assert_secrets_kept(&b, &[&ok.session(), &too_long]);
}

#[test]
fn logout_ends_the_cookie_session_on_the_box() {
    let b = Bench::with_accounts(None);
    let s = pin_login(b.addr, "operator", OPERATOR_PIN).session();
    let r = page(b.addr, "POST", "/api/logout", &s, "");
    assert_eq!(r.status, 200, "{r:?}");
    assert!(r.cleared(), "{r:?}");
    let id = b.param(0.5);
    let r = page(b.addr, "POST", &format!("/api/proposals/{id}/apply"), &s, "{}");
    assert_eq!(r.status, 401, "{r:?}");
    assert_eq!(page(b.addr, "POST", "/api/logout", &s, "").status, 401);
    assert_eq!(page(b.addr, "GET", "/api/session", &s, "").status, 401);
    assert!(
        audit(b.addr)
            .iter()
            .any(|e| e["path"] == "/api/logout" && e["detail"] == "logout: operator (PIN)")
    );
}

#[test]
fn cookie_sessions_expire_idle_and_old_and_are_cleared() {
    let b = Bench::with_accounts(None);
    let id = b.param(0.5);
    let apply = format!("/api/proposals/{id}/apply");
    // A PIN session's own limits: 15 min idle, 1 h to live, as before
    // 2026-11-29 (an account's are 12 h).
    assert_eq!(account::PIN_SESSION_IDLE, Duration::from_mins(15));
    assert_eq!(account::PIN_SESSION_TTL, Duration::from_hours(1));
    let idle = account::PIN_SESSION_IDLE.as_secs();
    // Unused 1 s inside its idle limit: still in, and that use restarts it.
    let s = pin_login(b.addr, "operator", OPERATOR_PIN).session();
    b.clock.fetch_add(idle - 1, Ordering::SeqCst);
    assert_eq!(page(b.addr, "GET", "/api/session", &s, "").status, 200);
    // Unused for its idle limit, well inside the hour: refused and cleared.
    b.clock.fetch_add(idle, Ordering::SeqCst);
    let r = page(b.addr, "POST", &apply, &s, "{}");
    assert_eq!(
        (r.status, r.error().as_str()),
        (401, "session expired; log in again"),
        "unused {idle} s, {} s from the login: {r:?}",
        2 * idle - 1
    );
    assert!(r.cleared());
    assert_eq!(
        page(b.addr, "GET", "/api/session", &s, "").status,
        401,
        "and a replay of it is refused"
    );
    // Used every 14 minutes it stays, until the hour is up.
    let s = pin_login(b.addr, "operator", OPERATOR_PIN).session();
    for _ in 0..4 {
        b.clock.fetch_add(14 * 60, Ordering::SeqCst);
        assert_eq!(page(b.addr, "GET", "/api/session", &s, "").status, 200);
    }
    b.clock.fetch_add(5 * 60, Ordering::SeqCst);
    let r = page(b.addr, "POST", &apply, &s, "{}");
    assert_eq!(r.status, 401, "past the hour: {r:?}");
    assert_eq!(b.speed(), json!(1.5));
}

#[test]
fn a_cookie_session_never_takes_a_role_from_the_body() {
    let b = Bench::with_accounts(None);
    let s = pin_login(b.addr, "operator", OPERATOR_PIN).session();
    let (id, _) = b.propose(&json!({ "kind": "module", "manifest": MANIFEST, "source": SOURCE_V2 }));
    let r = page(b.addr, "POST", &format!("/api/proposals/{id}/replay"), &s, "{}");
    assert_eq!(r.status, 201, "{r:?}");
    let replay = r.json()["replay"].as_u64().unwrap();
    let apply = format!("/api/proposals/{id}/apply");
    for body in [
        json!({ "role": "engineer", "pin": ENGINEER_PIN, "replay": replay }),
        json!({ "role": "integrator", "replay": replay }),
        json!({ "pin": ENGINEER_PIN, "replay": replay }),
    ] {
        let r = page(b.addr, "POST", &apply, &s, &body.to_string());
        assert_eq!(r.status, 400, "{body}: {r:?}");
        assert!(r.error().contains("the role its PIN opened (operator)"), "{r:?}");
    }
    let r = page(
        b.addr,
        "POST",
        &apply,
        &s,
        &json!({ "replay": replay }).to_string(),
    );
    assert_eq!(
        r.status, 403,
        "an operator session is below a logic change: {r:?}"
    );
    assert_eq!(b.source(), SOURCE);
    let e = pin_login(b.addr, "engineer", ENGINEER_PIN).session();
    let r = page(
        b.addr,
        "POST",
        &apply,
        &e,
        &json!({ "replay": replay }).to_string(),
    );
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(b.approver().as_deref(), Some("engineer (PIN)"));
    assert_secrets_kept(&b, &[&s, &e]);
}

#[test]
fn accounts_end_role_pin_sessions_and_log_in_by_cookie_themselves() {
    let b = Bench::with_accounts(None);
    let s = pin_login(b.addr, "engineer", ENGINEER_PIN).session();
    accounts().save(&b.state).unwrap();
    let r = page(b.addr, "GET", "/api/session", &s, "");
    assert_eq!(
        r.status, 401,
        "the PIN session ended with the accounts file: {r:?}"
    );
    for _ in 0..(FLOOR.lockout.attempts * 2) {
        let r = pin_login(b.addr, "engineer", ENGINEER_PIN);
        assert_eq!(r.status, 403, "{r:?}");
        assert!(r.error().contains("role PINs are off"), "{r:?}");
    }
    let r = raw(
        b.addr,
        "POST",
        "/api/login",
        &PAGE,
        &json!({ "user": "alice", "password": ALICE }).to_string(),
    );
    assert_eq!(r.status, 200, "refused PIN logins counted toward nothing: {r:?}");
    let alice_s = r.session();
    assert_eq!(r.set_cookies(), [account_cookie_for(&alice_s).as_str()]);
    let body = r.json();
    assert_eq!(
        (
            body["user"].as_str(),
            body["credential"].as_str(),
            body.get("token")
        ),
        (Some("alice"), Some("account"), None)
    );
    let id = b.param(0.5);
    let r = page(
        b.addr,
        "POST",
        &format!("/api/proposals/{id}/apply"),
        &alice_s,
        "{}",
    );
    assert_eq!(
        (r.status, r.json()["user"].as_str()),
        (200, Some("alice")),
        "{r:?}"
    );
    assert_eq!(b.approver().as_deref(), Some("alice (engineer)"));
    assert_secrets_kept(&b, &[&s, &alice_s]);
}

/// No password, PIN or session token in any audit entry or log line.
fn assert_secrets_kept(b: &Bench, tokens: &[&str]) {
    let all = format!("{:?}{:?}", audit(b.addr), b.logs());
    for s in [ALICE, BOB, CAROL, OPERATOR_PIN, ENGINEER_PIN]
        .into_iter()
        .chain(tokens.iter().copied())
    {
        assert!(!all.contains(s), "{s} leaked: {all}");
    }
}

// ---- the desk on the box (card desk-on-box) -----------------------------------

fn token_of(r: &Resp) -> String {
    r.json()["token"].as_str().unwrap().to_string()
}

fn desk_of(addr: SocketAddr, session: &str) -> Resp {
    request(addr, "GET", "/api/desk", Some(session), "")
}

/// A desk is the session's own: no route names another person's, and
/// neither a query nor a path reaches it (IDOR); signed out there is none
/// to read, and the box token is no one.
#[test]
fn a_persons_desk_is_never_anyone_elses() {
    let b = Bench::with_accounts(Some(accounts()));
    let alice = token_of(&login(b.addr, "alice", ALICE));
    let bob = token_of(&login(b.addr, "bob", BOB));
    let desk = json!({
        "saved_at": 10,
        "project": "line",
        "file": "main.st",
        "drafts": { "line": { "main.st": { "text": "(* alice's secret edit *)", "version": "v1" } } },
        "agent": "alice's half-typed instruction",
    });
    let r = request(b.addr, "PUT", "/api/desk", Some(&alice), &desk.to_string());
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(r.json()["owner"], "user:alice");
    let mine = desk_of(b.addr, &alice).json();
    assert_eq!(mine["owner"], "user:alice");
    assert_eq!(mine["desk"]["agent"], "alice's half-typed instruction");
    // Bob, however he asks, gets his own (none yet).
    for path in [
        "/api/desk",
        "/api/desk?owner=user:alice",
        "/api/desk?user=alice",
        "/api/desk?owner=user%3Aalice",
    ] {
        let r = request(b.addr, "GET", path, Some(&bob), "");
        assert_eq!(r.status, 200, "{path}: {r:?}");
        let j = r.json();
        assert_eq!(
            (j["owner"].as_str(), &j["desk"]),
            (Some("user:bob"), &Json::Null),
            "{path}"
        );
        assert!(!r.body.contains("secret"), "{path}: {r:?}");
    }
    for path in [
        "/api/desk/user:alice",
        "/api/desk/alice",
        "/api/desk/user%3Aalice",
        "/api/desk/..%2Fuser:alice",
    ] {
        let r = request(b.addr, "GET", path, Some(&bob), "");
        assert_eq!(r.status, 404, "{path}: {r:?}");
        assert!(!r.body.contains("secret"), "{path}: {r:?}");
    }
    // Bob's PUT never touches alice's, even naming her.
    let hers = json!({ "saved_at": 99, "owner": "user:alice", "user": "alice", "agent": "bob was here" });
    let r = request(b.addr, "PUT", "/api/desk", Some(&bob), &hers.to_string());
    assert_eq!(
        (r.status, r.json()["owner"].as_str()),
        (200, Some("user:bob")),
        "{r:?}"
    );
    assert_eq!(
        desk_of(b.addr, &alice).json()["desk"]["agent"],
        "alice's half-typed instruction"
    );
    let r = request(
        b.addr,
        "PUT",
        "/api/desk/user:alice",
        Some(&bob),
        &hers.to_string(),
    );
    assert!(matches!(r.status, 404 | 405), "{r:?}");
    // Signed out: nothing to read or write; the token is no one.
    let r = get(b.addr, "/api/desk");
    assert_eq!(r.status, 401, "{r:?}");
    assert!(!r.body.contains("secret"));
    let r = request(b.addr, "GET", "/api/desk", Some("not-a-session"), "");
    assert_eq!(r.status, 401, "{r:?}");
    let r = request(b.addr, "PUT", "/api/desk", None, &desk.to_string());
    assert_eq!(r.status, 401, "{r:?}");
    let r = request(b.addr, "PUT", "/api/desk", Some(TOKEN), &desk.to_string());
    assert_eq!(r.status, 400, "{r:?}");
    // Logged out, the session reads nothing.
    let r = request(b.addr, "POST", "/api/logout", Some(&alice), "");
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(desk_of(b.addr, &alice).status, 401);
    // Each write is audited, naming the person.
    let log = audit(b.addr);
    let puts: Vec<&Json> = log.iter().filter(|e| e["path"] == "/api/desk").collect();
    assert!(
        puts.iter().any(|e| e["user"] == "alice" && e["status"] == 200),
        "{puts:?}"
    );
    assert!(puts.iter().any(|e| e["status"] == 400), "{puts:?}");
    assert_secrets_kept(&b, &[&alice, &bob]);
}

fn pane_layout(name: &str) -> Json {
    json!({
        "name": name,
        "left": ["devices", "files", "claude", "code", "history"],
        "right": ["io"],
        "hidden": [],
        "left_shows": "devices",
        "right_shows": "io",
        "left_open": true,
        "right_open": true,
        "bottom_open": true,
        "bottom_shows": "trend",
        "right_width": 300.0,
    })
}

fn pane_layout_names(addr: SocketAddr) -> Vec<String> {
    let r = get(addr, "/api/pane-layouts");
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(r.json()["format"], "helmsman-pane-layouts 1");
    r.json()["layouts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["name"].as_str().unwrap().to_string())
        .collect()
}

/// The box's pane layouts are one list anyone signed in reads and only an
/// engineer changes: an operator, the box token and a signed-out caller
/// are refused, a body that breaks a rule is refused whole, and every
/// change and refusal is audited with the person.
// One story from the first layout to the audit log: split, each half
// would rebuild the other's state.
#[allow(clippy::too_many_lines)]
#[test]
fn pane_layouts_are_read_by_anyone_and_changed_by_an_engineer_only() {
    use helmsman_plc::api::pane_layouts::{MAX_BODY, MAX_LAYOUTS};
    let b = Bench::with_accounts(Some(accounts()));
    let alice = token_of(&login(b.addr, "alice", ALICE));
    let bob = token_of(&login(b.addr, "bob", BOB));
    assert_eq!(pane_layout_names(b.addr), Vec::<String>::new());

    let put = |who: Option<&str>, body: &str| request(b.addr, "PUT", "/api/pane-layouts", who, body);
    let r = put(Some(&alice), &pane_layout("Line 3 start-up").to_string());
    assert_eq!(
        (r.status, &r.json()["name"]),
        (200, &json!("Line 3 start-up")),
        "{r:?}"
    );
    // The operator reads it, as it was sent, and cannot change it.
    let r = request(b.addr, "GET", "/api/pane-layouts", Some(&bob), "");
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(r.json()["layouts"][0], pane_layout("Line 3 start-up"));
    for who in [Some(bob.as_str()), Some(TOKEN)] {
        let r = put(who, &pane_layout("Mine").to_string());
        assert_eq!(r.status, 403, "{who:?}: {r:?}");
        let r = request(b.addr, "DELETE", "/api/pane-layouts/Line%203%20start-up", who, "");
        assert_eq!(r.status, 403, "{who:?}: {r:?}");
    }
    for who in [None, Some("not-a-session")] {
        assert_eq!(put(who, &pane_layout("Mine").to_string()).status, 401, "{who:?}");
        let r = request(b.addr, "DELETE", "/api/pane-layouts/Line%203%20start-up", who, "");
        assert_eq!(r.status, 401, "{who:?}");
    }
    assert_eq!(pane_layout_names(b.addr), ["Line 3 start-up"]);

    // Hostile bodies from an engineer: refused whole, nothing changes.
    let mut secret = pane_layout("With extras");
    secret["password"] = json!(ALICE);
    let big = json!({ "name": "Big", "bottom_shows": "trend", "pad": "x".repeat(MAX_BODY) }).to_string();
    assert_eq!(put(Some(&alice), &big).status, 413);
    let mut odd_tab = pane_layout("Odd");
    odd_tab["left"] = json!(["../../etc/passwd"]);
    let mut twice = pane_layout("Twice");
    twice["hidden"] = json!(["io"]);
    let mut wide = pane_layout("Wide");
    wide["right_width"] = json!(1e30);
    for bad in [
        String::new(),
        "{".into(),
        "[]".into(),
        "null".into(),
        r#"{"name":7}"#.into(),
        pane_layout("").to_string(),
        pane_layout(" padded ").to_string(),
        pane_layout("line\nbreak").to_string().replace("\\n", "\n"),
        pane_layout(&"x".repeat(41)).to_string(),
        odd_tab.to_string(),
        twice.to_string(),
        wide.to_string(),
    ] {
        let r = put(Some(&alice), &bad);
        assert_eq!(r.status, 400, "{bad:?}: {r:?}");
    }
    assert_eq!(pane_layout_names(b.addr), ["Line 3 start-up"]);
    // Only a layout's fields are kept: nothing else comes back.
    assert_eq!(put(Some(&alice), &secret.to_string()).status, 200);
    let back = get(b.addr, "/api/pane-layouts");
    assert!(
        !back.body.contains("password") && !back.body.contains(ALICE),
        "{back:?}"
    );

    // The same name in another case replaces; the list is bounded.
    let mut again = pane_layout("LINE 3 START-UP");
    again["bottom_open"] = json!(false);
    assert_eq!(put(Some(&alice), &again.to_string()).status, 200);
    assert_eq!(pane_layout_names(b.addr), ["LINE 3 START-UP", "With extras"]);
    for k in 2..MAX_LAYOUTS {
        assert_eq!(
            put(Some(&alice), &pane_layout(&format!("n{k}")).to_string()).status,
            200
        );
    }
    let r = put(Some(&alice), &pane_layout("one too many").to_string());
    assert_eq!(r.status, 507, "{r:?}");
    assert_eq!(pane_layout_names(b.addr).len(), MAX_LAYOUTS);

    // Delete by name (percent-encoded in the path), once.
    let del = |path: &str| request(b.addr, "DELETE", path, Some(&alice), "");
    assert_eq!(del("/api/pane-layouts/line%203%20start-up").status, 200);
    assert_eq!(del("/api/pane-layouts/line%203%20start-up").status, 404);
    for path in [
        "/api/pane-layouts/..%2F..%2Fetc%2Fpasswd",
        "/api/pane-layouts/%00",
        "/api/pane-layouts/nobody",
    ] {
        assert_eq!(del(path).status, 404, "{path}");
    }
    assert!(matches!(del("/api/pane-layouts").status, 404 | 405));
    let r = request(b.addr, "POST", "/api/pane-layouts", Some(&alice), "{}");
    assert_eq!(r.status, 405, "{r:?}");
    assert_eq!(pane_layout_names(b.addr).len(), MAX_LAYOUTS - 1);

    // Each change and refusal is in the audit log, with the person.
    let log = audit(b.addr);
    let mine: Vec<&Json> = log
        .iter()
        .filter(|e| {
            e["path"]
                .as_str()
                .is_some_and(|p| p.starts_with("/api/pane-layouts"))
        })
        .collect();
    assert!(
        mine.iter()
            .any(|e| e["user"] == "alice" && e["method"] == "PUT" && e["status"] == 200)
    );
    assert!(
        mine.iter()
            .any(|e| e["user"] == "alice" && e["method"] == "DELETE" && e["status"] == 200)
    );
    assert!(
        mine.iter().any(|e| e["user"] == "bob" && e["status"] == 403),
        "{mine:?}"
    );
    assert!(mine.iter().any(|e| e["status"] == 400) && mine.iter().any(|e| e["status"] == 507));
    assert_secrets_kept(&b, &[&alice, &bob]);
}

/// The box keeps the desk's fields and nothing else: a password or PIN in
/// the body is dropped, never stored or answered back. Oversized and
/// malformed bodies are refused and audited; an older desk does not write
/// over a newer one.
#[test]
fn a_desk_keeps_no_password_or_pin_and_refuses_oversized_bodies() {
    use helmsman_plc::api::desk::MAX_DESK;
    let b = Bench::with_accounts(Some(accounts()));
    let alice = token_of(&login(b.addr, "alice", ALICE));
    let body = json!({
        "saved_at": 5,
        "user": "alice",
        "password": ALICE,
        "pin": ENGINEER_PIN,
        "credentials": { "password": ALICE },
        "agent": "blink",
    });
    let r = request(b.addr, "PUT", "/api/desk", Some(&alice), &body.to_string());
    assert_eq!(r.status, 200, "{r:?}");
    let back = desk_of(b.addr, &alice);
    assert_eq!(back.json()["desk"]["agent"], "blink");
    assert_eq!(back.json()["desk"]["user"], "alice");
    for secret in [ALICE, ENGINEER_PIN, "password", "\"pin\""] {
        assert!(!back.body.contains(secret), "{secret}: {back:?}");
    }
    // Oversized: refused whole, the desk before it stands.
    let big = json!({ "saved_at": 6, "agent": "x".repeat(MAX_DESK) }).to_string();
    let r = request(b.addr, "PUT", "/api/desk", Some(&alice), &big);
    assert_eq!(r.status, 413, "{r:?}");
    assert_eq!(desk_of(b.addr, &alice).json()["desk"]["agent"], "blink");
    // Malformed, or not an object, or a wrong type: refused.
    for bad in [
        "",
        "{",
        "[]",
        "null",
        "7",
        r#"{"agent":7}"#,
        r#"{"drafts":{"p":{"f":3}}}"#,
    ] {
        let r = request(b.addr, "PUT", "/api/desk", Some(&alice), bad);
        assert_eq!(r.status, 400, "{bad:?}: {r:?}");
    }
    // Older than what the box holds: refused, and told which it holds.
    let old = json!({ "saved_at": 4, "agent": "older" }).to_string();
    let r = request(b.addr, "PUT", "/api/desk", Some(&alice), &old);
    assert_eq!((r.status, r.json()["saved_at"].as_u64()), (409, Some(5)), "{r:?}");
    assert_eq!(desk_of(b.addr, &alice).json()["desk"]["agent"], "blink");
    let log = audit(b.addr);
    for status in [200, 400, 409, 413] {
        assert!(
            log.iter()
                .any(|e| e["path"] == "/api/desk" && e["status"] == status),
            "{status} audited: {log:?}"
        );
    }
    assert_secrets_kept(&b, &[&alice]);
}

/// Without accounts, a role-PIN session's desk is the role's: the
/// operator's and the engineer's are apart, and a second engineer session
/// reads the first's.
#[test]
fn a_pin_sessions_desk_is_its_roles() {
    let b = Bench::with_accounts(None);
    let eng = pin_login(b.addr, "engineer", ENGINEER_PIN).session();
    let op = pin_login(b.addr, "operator", OPERATOR_PIN).session();
    let r = page(
        b.addr,
        "PUT",
        "/api/desk",
        &eng,
        &json!({ "saved_at": 1, "agent": "engineer's" }).to_string(),
    );
    assert_eq!(
        (r.status, r.json()["owner"].as_str()),
        (200, Some("role:engineer")),
        "{r:?}"
    );
    let r = page(b.addr, "GET", "/api/desk", &op, "");
    assert_eq!(
        (r.json()["owner"].as_str(), &r.json()["desk"]),
        (Some("role:operator"), &Json::Null)
    );
    let again = pin_login(b.addr, "engineer", ENGINEER_PIN).session();
    let r = page(b.addr, "GET", "/api/desk", &again, "");
    assert_eq!(r.json()["desk"]["agent"], "engineer's", "{r:?}");
    assert_secrets_kept(&b, &[&eng, &op, &again]);
}
// ---- the bench ----------------------------------------------------------------

fn defaults() -> Defaults {
    Defaults {
        period: Duration::from_millis(2),
        i: Window::new(0, 0),
        q: Window::new(0, 0),
        m: 16,
    }
}

fn running() -> ChangeSet {
    ChangeSet {
        modules: BTreeMap::from([(
            "conveyor".to_string(),
            ModuleFiles {
                manifest: MANIFEST.into(),
                code: SOURCE.into(),
            },
        )]),
        io_map: Some(MAP.into()),
        calendar: None,
    }
}

/// The box as `helmsman-plc --store --state-dir --api` runs it, with role
/// PINs and (if given) an accounts file in its state directory.
struct Bench {
    api: Option<Api>,
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    scan: Option<JoinHandle<()>>,
    store: PathBuf,
    state: PathBuf,
    clock: Arc<AtomicU64>,
    logs: Arc<Mutex<Vec<String>>>,
}

impl Bench {
    #[allow(clippy::too_many_lines, clippy::needless_pass_by_value)]
    fn with_accounts(accounts: Option<Accounts>) -> Self {
        let d = defaults();
        let md = ModuleDir::from_text(Path::new("conveyor"), MANIFEST, SOURCE.into(), &d).unwrap();
        let sizes = ImageSizes {
            i: md.spec.i.len,
            q: md.spec.q.len,
            m: md.spec.m,
        };
        let module = md.module(compile(SOURCE, sizes).unwrap()).unwrap();
        let parsed = helmsman_io::text::parse(MAP).unwrap();
        let table = SignalTable::new(&parsed.map, &parsed.safe).unwrap();
        let mut rt = Runtime::with_signals(32, 32, vec![module], &table).unwrap();
        let start = table.index("start").unwrap();
        let modules = vec![
            ModuleInfo::of(
                &rt,
                "conveyor",
                "conveyor".into(),
                SOURCE.into(),
                Some(md.manifest.clone()),
            )
            .unwrap(),
        ];
        let catalog = Catalog {
            signals: Catalog::signals(&table, Some(&parsed.map), &modules),
            modules,
        };
        let store = tmp("store");
        Store::open(&store)
            .unwrap()
            .commit(
                &running(),
                &Meta {
                    author: "Test".into(),
                    prompt: String::new(),
                    approver: None,
                    time_ms: 1,
                },
            )
            .unwrap();
        let state = tmp("state");
        if let Some(a) = &accounts {
            a.save(&state).unwrap();
        }
        let mut pins = Pins::default();
        pins.set(Role::Operator, OPERATOR_PIN, 1, [1; 16]).unwrap();
        pins.set(Role::Engineer, ENGINEER_PIN, 1, [2; 16]).unwrap();
        let mut recorder = Recorder::new(&table, RecordConfig::default(), None);
        let (handle, swapper) = swap::channel(Duration::from_secs(5));
        let t0 = Instant::now();
        let (c, clock) = clock();
        let approval = Approval {
            policy: FLOOR,
            gate: Gate::new(pins, FLOOR.lockout, Arc::clone(&c)).with_logins(Logins::new(
                state.clone(),
                1,
                FLOOR.lockout,
                c,
            )),
            plant: Plant {
                table: table.clone(),
                i_len: 32,
                q_len: 32,
                defaults: d,
                record: Some(recorder.tap()),
            },
            swap: handle,
        };
        let table = Arc::new(Mutex::new(table));
        let live = Arc::new(Live::default());
        let logs = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&logs);
        let cfg = Config {
            bind: "127.0.0.1:0".parse().unwrap(),
            token: TOKEN.into(),
            limits: Limits {
                deadline: Duration::from_secs(5),
                ..Limits::default()
            },
            stream_every: Duration::from_millis(20),
            memory: 16,
            log: Arc::new(move |l: &str| sink.lock().unwrap_or_else(PoisonError::into_inner).push(l.into())),
        };
        let shared = Shared {
            catalog,
            live: Arc::clone(&live),
            devices: Arc::new(Devices::new(["box".to_string()])),
            audit: Box::new(MemAudit::new(10_000)),
            proposals: Box::new(MemProposals::new(1000)),
            running: Some(running()),
            snapshots: Some(Mutex::new(Store::open(&store).unwrap())),
            approval: Some(approval),
            chat: None,
        };
        let api = Api::start(cfg, shared).unwrap();
        let addr = api.addr();
        let stop = Arc::new(AtomicBool::new(false));
        let ticks = Arc::new(AtomicU64::new(0));
        let scan = {
            let (stop, table, ticks) = (Arc::clone(&stop), Arc::clone(&table), Arc::clone(&ticks));
            let mut publisher = Publisher::new(live, Duration::from_millis(5));
            thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let mut t = table.lock().unwrap_or_else(PoisonError::into_inner);
                    t.set_input(start, Some(Value::Bool(true)));
                    swapper.serve(&mut rt, &mut t);
                    let now = t0.elapsed();
                    recorder.observe(now, &t);
                    rt.tick_with(now, &[], &mut t);
                    publisher.publish(now, &rt, &t);
                    ticks.fetch_add(1, Ordering::Relaxed);
                    drop(t);
                    thread::sleep(Duration::from_millis(1));
                }
            })
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        while ticks.load(Ordering::Relaxed) < 50 {
            assert!(Instant::now() < deadline, "the scan never ran");
            thread::sleep(Duration::from_millis(5));
        }
        Self {
            api: Some(api),
            addr,
            stop,
            scan: Some(scan),
            store,
            state,
            clock,
            logs,
        }
    }

    fn logs(&self) -> Vec<String> {
        self.logs.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn propose(&self, body: &Json) -> (u64, Json) {
        let r = request(
            self.addr,
            "POST",
            "/api/proposals",
            Some(TOKEN),
            &body.to_string(),
        );
        assert_eq!(r.status, 201, "{r:?}");
        let j = r.json();
        (j["id"].as_u64().unwrap(), j)
    }

    fn param(&self, value: f64) -> u64 {
        self.propose(&json!({ "kind": "param", "module": "conveyor", "param": "speed", "value": value }))
            .0
    }

    fn apply_pin(&self, id: u64, role: &str, pin: &str) -> Resp {
        request(
            self.addr,
            "POST",
            &format!("/api/proposals/{id}/apply"),
            Some(TOKEN),
            &json!({ "role": role, "pin": pin }).to_string(),
        )
    }

    fn apply_session(&self, id: u64, session: &str, replay: Option<u64>) -> Resp {
        let body = replay.map_or_else(|| json!({}), |n| json!({ "replay": n }));
        request(
            self.addr,
            "POST",
            &format!("/api/proposals/{id}/apply"),
            Some(session),
            &body.to_string(),
        )
    }

    fn speed(&self) -> Json {
        get(self.addr, "/api/modules/conveyor").json()["manifest"]["params"][0]["value"].clone()
    }

    fn source(&self) -> String {
        get(self.addr, "/api/modules/conveyor").json()["source"]
            .as_str()
            .unwrap()
            .to_string()
    }

    /// Who the store says approved what runs.
    fn approver(&self) -> Option<String> {
        Store::open(&self.store).unwrap().head().unwrap()?.meta.approver
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        self.api.take();
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.scan.take() {
            let _ = t.join();
        }
        let _ = std::fs::remove_dir_all(&self.store);
        let _ = std::fs::remove_dir_all(&self.state);
    }
}

#[derive(Debug)]
struct Resp {
    status: u16,
    head: String,
    body: String,
}

impl Resp {
    fn json(&self) -> Json {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("not JSON ({e}): {self:?}"))
    }

    fn error(&self) -> String {
        self.json()["error"].as_str().unwrap_or_default().to_string()
    }
}

fn request(addr: SocketAddr, method: &str, path: &str, bearer: Option<&str>, body: &str) -> Resp {
    let auth = bearer.map_or_else(String::new, |t| format!("Authorization: Bearer {t}\r\n"));
    let raw = format!(
        "{method} {path} HTTP/1.1\r\nHost: box\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    s.write_all(raw.as_bytes()).unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    Resp {
        status: head.get(9..12).and_then(|s| s.parse().ok()).unwrap_or(0),
        head: head.into(),
        body: body.into(),
    }
}

/// A read with the box token (every read needs a session: card read-lock).
fn get(addr: SocketAddr, path: &str) -> Resp {
    request(addr, "GET", path, Some(TOKEN), "")
}

fn login(addr: SocketAddr, user: &str, password: &str) -> Resp {
    request(
        addr,
        "POST",
        "/api/login",
        None,
        &json!({ "user": user, "password": password }).to_string(),
    )
}

fn audit(addr: SocketAddr) -> Vec<Json> {
    get(addr, "/api/audit?limit=1000")
        .json()
        .as_array()
        .cloned()
        .unwrap()
}
