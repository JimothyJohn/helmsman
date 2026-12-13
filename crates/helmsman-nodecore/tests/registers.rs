//! The register list (docs/EDGE.md, "Guarding what an HMI may change, and
//! the register list", 2026-12-13): `GET /registers` (a page),
//! `GET /api/registers` (JSON, with `modbus_port`) and
//! `GET /api/registers.csv` (a header row, then one row a shared value).
//! `address` is 0-based, `number` the address plus one; `access` is
//! `read`, `read/write` (a coil or hr the running program takes as input)
//! or `locked`. All three are open reads.

use helmsman_nodecore::api::{self, ModuleView, NodeView, ShareView, State};
use helmsman_nodecore::http::{self, Read, Request, Response};
use helmsman_nodecore::iomap;
use helmsman_nodecore::router::{Outcome, handle};
use helmsman_nodecore::settings::Settings;
use serde_json::Value as Json;

const HEADER: [&str; 14] = [
    "name", "table", "address", "number", "count", "type", "format", "unit", "min", "max", "decimals",
    "access", "read_fc", "write_fc",
];

const MAP: &str = "\
device rio modbus-tcp 192.168.3.60
in estop bool rio di:0
share fill_weight real hr:20:f32 unit=g min=50 max=500 decimals=1
share run_cmd     bool coil:0
share recipe      int  hr:30 locked
share level       real ir:4:f32 unit=mm min=0 max=1200 warn=..1000 alarm=..1150
share at_home     bool di:3
share pos         int  hr:10:i32sw min=-5 max=5
share spare       int  hr:40
share edge        int  hr:65535
share last        bool coil:65535 locked
";

/// The running program's inputs; the rest are its outputs or unbound.
const INPUTS: [&str; 5] = ["fill_weight", "run_cmd", "recipe", "pos", "last"];
const UNBOUND: [&str; 1] = ["spare"];

fn share_views(text: &str, inputs: &[&str], unbound: &[&str]) -> Vec<ShareView> {
    let Ok(m) = iomap::parse(text) else {
        return Vec::new();
    };
    m.shares
        .iter()
        .map(|s| ShareView {
            name: s.name.clone(),
            ty: s.ty.word(),
            address: s.token(),
            writable: inputs.contains(&s.name.as_str()) && s.writable_table(),
            bound: !unbound.contains(&s.name.as_str()),
            value: None,
        })
        .collect()
}

fn view(text: &str, inputs: &[&str], unbound: &[&str]) -> NodeView {
    NodeView {
        module: Some(ModuleView {
            name: "press".into(),
            scan_ms: 10.0,
            state: State::Running,
            scans: 1,
            overruns: 0,
            last_overrun_ms_ago: None,
            timing: None,
            source: "PROGRAM press\nEND_PROGRAM\n".into(),
        }),
        signals: Vec::new(),
        devices: Vec::new(),
        seq: 3,
        at_ms: 95_000,
        uptime_ms: 100_000,
        clock_offset_ms: None,
        heap_used: 0,
        heap_peak: 0,
        heap_size: 0,
        heap_external: None,
        mac: [0x02, 0, 0, 0, 0, 1],
        ip: Some([192, 168, 33, 56]),
        link_up: true,
        version: "test",
        board: "test",
        io_map: text.into(),
        shares: share_views(text, inputs, unbound),
        one_block: false,
        check: None,
        firmware: None,
        keeps_stop: true,
        stopped: None,
        map_error: None,
    }
}

fn full() -> NodeView {
    view(MAP, &INPUTS, &UNBOUND)
}

fn node() -> Settings {
    Settings {
        token: "secret".into(),
        ..Settings::default()
    }
}

fn req(method: &str, path: &str, auth: &str) -> Request {
    let text = format!("{method} {path} HTTP/1.1\r\n{auth}Content-Length: 0\r\n\r\n");
    match http::parse(text.as_bytes()) {
        Ok(Read::Done(r, _)) => r,
        other => panic!("{path}: {other:?}"),
    }
}

fn reply(method: &str, path: &str, auth: &str, v: &NodeView) -> Response {
    match handle(&req(method, path, auth), v, &node()) {
        Outcome::Reply(r) => r,
        other => panic!("{method} {path}: {other:?}"),
    }
}

fn body(r: &Response) -> String {
    String::from_utf8(r.body.clone()).unwrap()
}

/// A CSV reader by RFC 4180's rules: CRLF records, fields quoted when they
/// hold a comma, a quote or a line end, a quote doubled inside quotes.
fn csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    let mut at_start = true;
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' if at_start => {
                quoted = true;
                at_start = false;
            }
            '"' => panic!("a bare quote inside an unquoted field: {text:?}"),
            ',' => {
                row.push(std::mem::take(&mut field));
                at_start = true;
            }
            '\r' => {
                assert_eq!(chars.next(), Some('\n'), "a CR without its LF: {text:?}");
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
                at_start = true;
            }
            '\n' => panic!("a bare LF line end: {text:?}"),
            c => {
                field.push(c);
                at_start = false;
            }
        }
    }
    assert!(!quoted, "an unclosed quote: {text:?}");
    assert!(
        field.is_empty() && row.is_empty(),
        "the last line has no CRLF: {text:?}"
    );
    rows
}

/// The function codes in `x`, as a JSON string ("5, 15") or array.
fn fcs(x: &Json) -> Vec<u8> {
    match x {
        Json::Array(a) => a.iter().flat_map(fcs).collect(),
        Json::Number(n) => vec![u8::try_from(n.as_u64().unwrap()).unwrap()],
        Json::String(s) => fcs_text(s),
        Json::Null => Vec::new(),
        other => panic!("function codes {other}"),
    }
}

fn fcs_text(s: &str) -> Vec<u8> {
    s.split(|c: char| !c.is_ascii_digit())
        .filter(|t| !t.is_empty())
        .map(|t| t.parse().unwrap())
        .collect()
}

fn json_list(v: &NodeView) -> Json {
    let r = reply("GET", "/api/registers", "", v);
    assert_eq!(r.status, 200, "{}", body(&r));
    serde_json::from_slice(&r.body).unwrap()
}

/// (name, table, address, number, count, type, format, access, read FCs, write FCs)
type Row = (
    &'static str,
    &'static str,
    u64,
    u64,
    u64,
    &'static str,
    &'static str,
    &'static str,
    Vec<u8>,
    Vec<u8>,
);

fn expected() -> Vec<Row> {
    vec![
        (
            "fill_weight",
            "hr",
            20,
            21,
            2,
            "real",
            "f32",
            "read/write",
            vec![3],
            vec![16],
        ),
        (
            "run_cmd",
            "coil",
            0,
            1,
            1,
            "bool",
            "bit",
            "read/write",
            vec![1],
            vec![5, 15],
        ),
        ("recipe", "hr", 30, 31, 1, "int", "u16", "locked", vec![3], vec![]),
        ("level", "ir", 4, 5, 2, "real", "f32", "read", vec![4], vec![]),
        ("at_home", "di", 3, 4, 1, "bool", "bit", "read", vec![2], vec![]),
        (
            "pos",
            "hr",
            10,
            11,
            2,
            "int",
            "i32sw",
            "read/write",
            vec![3],
            vec![16],
        ),
        ("spare", "hr", 40, 41, 1, "int", "u16", "read", vec![3], vec![]),
        (
            "edge",
            "hr",
            65535,
            65536,
            1,
            "int",
            "u16",
            "read",
            vec![3],
            vec![],
        ),
        (
            "last",
            "coil",
            65535,
            65536,
            1,
            "bool",
            "bit",
            "locked",
            vec![1],
            vec![],
        ),
    ]
}

#[test]
fn the_json_list_is_the_maps_shares_in_order_with_what_the_program_makes_of_them() {
    let j = json_list(&full());
    assert_eq!(j["modbus_port"], 502, "{j}");
    let rows = j["registers"].as_array().unwrap_or_else(|| panic!("{j}"));
    assert_eq!(rows.len(), expected().len(), "{j}");
    for (r, (name, table, address, number, count, ty, format, access, read, write)) in
        rows.iter().zip(expected())
    {
        for key in HEADER {
            assert!(r.get(key).is_some(), "{name}: no {key} in {r}");
        }
        assert_eq!(r["name"], name, "{r}");
        assert_eq!(r["table"], table, "{r}");
        assert_eq!(r["address"].as_u64(), Some(address), "{r}");
        assert_eq!(r["number"].as_u64(), Some(number), "{r}");
        assert_eq!(r["count"].as_u64(), Some(count), "{r}");
        assert_eq!(r["type"], ty, "{r}");
        assert_eq!(r["format"], format, "{r}");
        assert_eq!(r["access"], access, "{r}");
        let mut got = fcs(&r["read_fc"]);
        got.sort_unstable();
        assert_eq!(got, read, "{name} read_fc: {r}");
        let mut got = fcs(&r["write_fc"]);
        got.sort_unstable();
        assert_eq!(got, write, "{name} write_fc: {r}");
    }
    let fill = &rows[0];
    assert_eq!(fill["unit"], "g");
    assert_eq!(fill["min"].as_f64(), Some(50.0));
    assert_eq!(fill["max"].as_f64(), Some(500.0));
    assert_eq!(fill["decimals"].as_u64(), Some(1));
    let run = &rows[1];
    assert!(
        run["unit"].is_null() && run["min"].is_null() && run["max"].is_null() && run["decimals"].is_null(),
        "{run}"
    );
    assert_eq!(rows[5]["min"].as_f64(), Some(-5.0));
}

#[test]
fn the_register_function_agrees_with_the_json() {
    let regs = api::registers(&full());
    assert_eq!(regs.len(), expected().len());
    for (r, (name, table, address, _, count, ty, format, access, read, write)) in regs.iter().zip(expected())
    {
        assert_eq!(
            (
                r.name.as_str(),
                r.table,
                u64::from(r.address),
                u64::from(r.count),
                r.ty,
                r.format.as_str(),
                r.access
            ),
            (name, table, address, count, ty, format, access)
        );
        let mut got = fcs_text(r.read_fc());
        got.sort_unstable();
        assert_eq!(got, read, "{name}");
        let mut got = fcs_text(r.write_fc());
        got.sort_unstable();
        assert_eq!(got, write, "{name}");
    }
    assert!(!regs.iter().find(|r| r.name == "spare").unwrap().bound);
    assert!(regs.iter().find(|r| r.name == "level").unwrap().bound);
    assert_eq!(api::registers_json(&full()), json_list(&full()));
}

#[test]
fn access_follows_the_running_program() {
    // The same map with no inputs: nothing is read/write, locked stays locked.
    let v = view(MAP, &[], &[]);
    let j = json_list(&v);
    for r in j["registers"].as_array().unwrap() {
        assert_ne!(r["access"], "read/write", "{r}");
        assert!(fcs(&r["write_fc"]).is_empty(), "{r}");
    }
    // Every share an input: each coil and hr that is not locked is read/write.
    let all = [
        "fill_weight",
        "run_cmd",
        "recipe",
        "level",
        "at_home",
        "pos",
        "spare",
        "edge",
        "last",
    ];
    let j = json_list(&view(MAP, &all, &[]));
    let access: Vec<&str> = j["registers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["access"].as_str().unwrap())
        .collect();
    assert_eq!(
        access,
        [
            "read/write",
            "read/write",
            "locked",
            "read",
            "read",
            "read/write",
            "read/write",
            "read/write",
            "locked"
        ]
    );
}

#[test]
fn the_csv_is_a_header_and_a_row_a_value_with_crlf_line_ends() {
    let r = reply("GET", "/api/registers.csv", "", &full());
    assert_eq!(r.status, 200);
    assert!(r.content_type.starts_with("text/csv"), "{}", r.content_type);
    let text = body(&r);
    assert_eq!(text, api::registers_csv(&full()));
    let rows = csv(&text);
    let header: Vec<&str> = rows[0].iter().map(|h| h.trim()).collect();
    assert_eq!(header, HEADER);
    assert_eq!(rows.len(), 1 + expected().len(), "{text}");
    let col = |row: &Vec<String>, key: &str| row[HEADER.iter().position(|h| *h == key).unwrap()].clone();
    for (row, (name, table, address, number, count, ty, format, access, read, write)) in
        rows[1..].iter().zip(expected())
    {
        assert_eq!(row.len(), HEADER.len(), "{row:?}");
        assert_eq!(col(row, "name"), name);
        assert_eq!(col(row, "table"), table);
        assert_eq!(col(row, "address"), address.to_string());
        assert_eq!(col(row, "number"), number.to_string());
        assert_eq!(col(row, "count"), count.to_string());
        assert_eq!(col(row, "type"), ty);
        assert_eq!(col(row, "format"), format);
        assert_eq!(col(row, "access"), access);
        let mut got = fcs_text(&col(row, "read_fc"));
        got.sort_unstable();
        assert_eq!(got, read, "{row:?}");
        let mut got = fcs_text(&col(row, "write_fc"));
        got.sort_unstable();
        assert_eq!(got, write, "{row:?}");
    }
    let fill = &rows[1];
    assert_eq!(col(fill, "unit"), "g");
    assert_eq!(col(fill, "min").parse::<f64>().unwrap(), 50.0);
    assert_eq!(col(fill, "max").parse::<f64>().unwrap(), 500.0);
    assert_eq!(col(fill, "decimals"), "1");
    let run = &rows[2];
    for key in ["unit", "min", "max", "decimals"] {
        assert_eq!(col(run, key), "", "run_cmd {key}");
    }
    assert_eq!(
        col(&rows[3], "write_fc"),
        "",
        "a locked value has no write function"
    );
}

#[test]
fn a_hostile_unit_is_quoted_in_the_csv_and_escaped_on_the_page() {
    let text = "share w int hr:0 unit=a,\"b<i>\nshare x int hr:1 unit=<script>\n";
    let v = view(text, &["w"], &[]);
    let regs = api::registers(&v);
    assert_eq!(regs[0].unit.as_deref(), Some("a,\"b<i>"), "{regs:?}");
    let csv_text = body(&reply("GET", "/api/registers.csv", "", &v));
    let rows = csv(&csv_text);
    assert_eq!(rows.len(), 3, "{csv_text}");
    let unit = HEADER.iter().position(|h| *h == "unit").unwrap();
    assert_eq!(rows[1][unit], "a,\"b<i>", "{csv_text}");
    assert_eq!(rows[2][unit], "<script>", "{csv_text}");
    assert_eq!(rows[1].len(), HEADER.len(), "{csv_text}");
    let page = body(&reply("GET", "/registers", "", &v));
    assert!(!page.contains("<script>"), "{page}");
    assert!(!page.contains("<i>"), "{page}");
    assert!(page.contains("&lt;script&gt;"), "{page}");
    let j = json_list(&v);
    assert_eq!(j["registers"][0]["unit"], "a,\"b<i>");
}

#[test]
fn the_page_lists_each_value_by_name_address_and_number() {
    let r = reply("GET", "/registers", "", &full());
    assert_eq!(r.status, 200);
    assert!(r.content_type.starts_with("text/html"), "{}", r.content_type);
    let page = body(&r);
    assert_eq!(page, api::registers_page(&full()));
    let mut at = 0;
    for (name, ..) in expected() {
        let i = page[at..]
            .find(name)
            .unwrap_or_else(|| panic!("{name} missing or out of order: {page}"));
        at += i + name.len();
    }
    for n in ["21", "31", "65536", "read/write", "locked", "502"] {
        assert!(page.contains(n), "{n}: {page}");
    }
}

#[test]
fn a_node_that_shares_nothing_lists_nothing_and_says_so() {
    for text in ["", "device rio modbus-tcp 192.168.3.60\nin estop bool rio di:0\n"] {
        let v = view(text, &[], &[]);
        assert_eq!(api::registers(&v), Vec::new());
        let j = json_list(&v);
        assert!(j["modbus_port"].is_null(), "{j}");
        assert_eq!(j["registers"], Json::Array(Vec::new()), "{j}");
        let rows = csv(&body(&reply("GET", "/api/registers.csv", "", &v)));
        assert_eq!(rows.len(), 1, "the header alone: {rows:?}");
        let page = body(&reply("GET", "/registers", "", &v)).to_lowercase();
        assert_eq!(reply("GET", "/registers", "", &v).status, 200);
        assert!(!page.contains("<td"), "{page}");
        assert!(
            page.contains("nothing") || page.contains("no value") || page.contains("no shared"),
            "{page}"
        );
    }
}

#[test]
fn a_map_that_does_not_parse_lists_nothing_and_does_not_panic() {
    for text in [
        "share a int hr:0 bogus\n",
        "share a int hr:0\nshare a int hr:1\n",
        "share a int hr:0 min=9 max=1\n",
        "\u{0}\u{ff}share",
        "share a int hr:0 locked locked",
    ] {
        let v = NodeView {
            map_error: Some("bad".into()),
            ..view(text, &[], &[])
        };
        assert_eq!(api::registers(&v), Vec::new(), "{text:?}");
        let j = json_list(&v);
        assert_eq!(j["registers"], Json::Array(Vec::new()), "{text:?}: {j}");
        assert_eq!(csv(&api::registers_csv(&v)).len(), 1, "{text:?}");
        let _ = api::registers_page(&v);
    }
}

#[test]
fn the_list_needs_no_token_and_ignores_a_wrong_one() {
    for path in ["/registers", "/api/registers", "/api/registers.csv"] {
        for auth in [
            "",
            "Authorization: Bearer wrong\r\n",
            "Authorization: Bearer secret\r\n",
        ] {
            let r = reply("GET", path, auth, &full());
            assert_eq!(r.status, 200, "{path} {auth:?}");
        }
        // And on a node with no token set at all.
        let r = match handle(&req("GET", path, ""), &full(), &Settings::default()) {
            Outcome::Reply(r) => r,
            other => panic!("{other:?}"),
        };
        assert_eq!(r.status, 200, "{path}, no token set");
    }
}

#[test]
fn other_methods_are_refused_as_on_any_other_read() {
    for method in ["POST", "PUT", "DELETE", "PATCH"] {
        // What the router answers that method on a read-only route.
        let elsewhere = reply(
            method,
            "/api/devices",
            "Authorization: Bearer secret\r\n",
            &full(),
        )
        .status;
        assert!(elsewhere >= 400, "{method} /api/devices: {elsewhere}");
        for path in ["/registers", "/api/registers", "/api/registers.csv"] {
            for auth in ["", "Authorization: Bearer secret\r\n"] {
                let r = reply(method, path, auth, &full());
                assert_eq!(r.status, elsewhere, "{method} {path} {auth:?}: {}", body(&r));
            }
        }
    }
    // A path beside them is no register list.
    for path in ["/api/registers/0", "/api/registers.json", "/registers/x"] {
        let r = reply("GET", path, "", &full());
        assert_ne!(r.status, 200, "{path}");
    }
}

#[test]
fn a_query_string_does_not_change_the_list() {
    let plain = body(&reply("GET", "/api/registers.csv", "", &full()));
    let q = body(&reply("GET", "/api/registers.csv?x=1", "", &full()));
    assert_eq!(plain, q);
}

// ---- round 3: what the page says, and `/api/io_map`'s access (docs/EDGE.md) ----

fn page(v: &NodeView) -> String {
    let r = reply("GET", "/registers", "", v);
    assert_eq!(r.status, 200);
    body(&r).to_lowercase()
}

#[test]
fn a_page_for_a_list_that_does_not_read_says_so_and_that_nothing_changed() {
    for text in [
        "share a int hr:0 bogus\n",
        "share a int hr:0 maxx=5\n",
        "share a int hr:0\nshare a int hr:1\n",
        "share a int hr:0 unit=\n",
        "device rio modbus-tcp nowhere\n",
    ] {
        let p = page(&view(text, &[], &[]));
        assert!(
            p.contains("does not read") || p.contains("cannot be read"),
            "{text:?}: {p}"
        );
        assert!(p.contains("nothing was changed"), "{text:?}: {p}");
        assert!(
            !p.contains("no values yet"),
            "{text:?}: says nothing is shared: {p}"
        );
        assert!(!p.contains("<td"), "{text:?}: {p}");
    }
    // An empty list (the factory list's), or one that shares nothing, is
    // not a list that does not read. (A list of comments alone is no list
    // on a node: it does not read, and the page says so.)
    for text in [
        "",
        "  \n",
        "device rio modbus-tcp 192.168.3.60\nin estop bool rio di:0\n",
    ] {
        let p = page(&view(text, &[], &[]));
        assert!(p.contains("no values yet"), "{text:?}: {p}");
        assert!(!p.contains("nothing was changed"), "{text:?}: {p}");
        assert!(
            !p.contains("does not read") && !p.contains("cannot be read"),
            "{text:?}: {p}"
        );
    }
}

#[test]
fn the_page_states_the_word_order_and_what_a_refused_write_answers() {
    let p = page(&full());
    for phrase in [
        "high word first",
        "low word first",
        "sw",
        "exception 03",
        "exception 02",
        "min",
        "max",
        "locked",
    ] {
        assert!(p.contains(phrase), "{phrase:?} missing: {p}");
    }
    // The 03 sentence says nothing of the request is written.
    let at = p.find("exception 03").unwrap();
    let around = &p[at.saturating_sub(120)..(at + 120).min(p.len())];
    assert!(around.contains("nothing"), "{around}");
    assert!(!p.contains("no values yet"), "{p}");
}

#[test]
fn the_io_map_says_locked_for_a_locked_share_as_the_register_list_does() {
    let text = "share a int hr:0\nshare b int hr:2 locked\nshare c int hr:3\nshare d bool coil:0 locked\nshare e int hr:4 locked\nshare f bool di:0\n";
    // a, b and d are inputs of the program; e is locked and its output.
    let v = view(text, &["a", "b", "d"], &[]);
    let r = reply("GET", "/api/io_map", "", &v);
    assert_eq!(r.status, 200);
    let j: Json = serde_json::from_slice(&r.body).unwrap();
    let access: Vec<(&str, &str)> = j["shares"]
        .as_array()
        .unwrap_or_else(|| panic!("{j}"))
        .iter()
        .map(|s| (s["name"].as_str().unwrap(), s["access"].as_str().unwrap()))
        .collect();
    assert_eq!(
        access,
        [
            ("a", "read/write"),
            ("b", "locked"),
            ("c", "read"),
            ("d", "locked"),
            ("e", "locked"),
            ("f", "read"),
        ],
        "{j}"
    );
    // And the register list agrees, row by row.
    let list: Vec<(String, &str)> = api::registers(&v)
        .into_iter()
        .map(|r| (r.name, r.access))
        .collect();
    let io: Vec<(String, &str)> = access.iter().map(|(n, a)| ((*n).to_string(), *a)).collect();
    assert_eq!(list, io);
}
