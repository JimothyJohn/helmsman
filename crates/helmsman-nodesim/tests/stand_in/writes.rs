//! The write log's routes (docs/EDGE.md, "The write log"): `GET /writes`
//! and `GET /api/writes` are open reads. The stand-in serves no Modbus, so
//! it lists only the writes that came over its API (`share_writes.rs`), and
//! before any it answers both with an empty list, as the doc says of it.

use serde_json::json;

use crate::fixtures::{MAP, PRESS};
use crate::harness::{Start, TOKEN};

#[test]
fn the_write_log_is_an_open_read_and_empty_on_the_stand_in() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    for token in [None, Some("wrong"), Some(TOKEN)] {
        let r = sim.ask("GET", "/api/writes", token, None, "");
        let j = r.expect(200);
        assert_eq!(j["writes"], json!([]), "{token:?}: {j}");
        assert_eq!(
            (&j["kept"], &j["dropped"]),
            (&json!(64), &json!(0)),
            "{token:?}: {j}"
        );
        assert_eq!(j["kept_refused"], json!(32), "{token:?}: {j}");
        assert!(j["uptime_ms"].is_u64(), "{token:?}: {j}");

        let p = sim.ask("GET", "/writes", token, None, "");
        assert_eq!(p.status, 200, "{token:?}: {}", p.text());
        assert_eq!(p.header("content-type"), Some("text/html; charset=utf-8"));
        let text = p.text();
        assert!(
            text.contains("Nothing has tried to change a shared value"),
            "{token:?}: {text}"
        );
        assert!(!text.contains(TOKEN), "{text}");
    }
}

/// A read route takes no writes, signed in or not.
#[test]
fn the_write_log_cannot_be_written_or_cleared() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    for method in ["PUT", "POST", "DELETE"] {
        for path in ["/api/writes", "/writes"] {
            let r = sim.ask(
                method,
                path,
                Some(TOKEN),
                Some("application/json"),
                "{\"writes\":[]}",
            );
            assert!(
                (400..500).contains(&r.status),
                "{method} {path}: {} {}",
                r.status,
                r.text()
            );
        }
    }
    assert_eq!(sim.get("/api/writes")["writes"], json!([]));
}

/// The `/api` 404 lists what there is, `writes` among it.
#[test]
fn the_api_404_names_the_write_log() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    let r = sim.ask("GET", "/api/nothing", None, None, "");
    assert_eq!(r.status, 404);
    assert!(r.text().contains("writes"), "{}", r.text());
}
