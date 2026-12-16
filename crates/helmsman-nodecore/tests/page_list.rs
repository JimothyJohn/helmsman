//! The pages that may control a Skipper without sign-in (card
//! `skipper-open-writes-from-pages`, Nick 2026-12-13; docs/EDGE.md,
//! "Pages that may control the Skipper without sign-in"). A tokenless
//! open value write that a browser sends is acted on only when its
//! `Origin` is on the Skipper's list and it carries
//! `X-Helmsman-Request`; the token, or no `Origin`, is not asked. The
//! Stop is open to every page that sends the header, listed or not. Read
//! through the public API: `page_origin`, the settings record, the
//! router a node runs, and the settings API and form.
//!
//! The stand-in drives the same rules end to end
//! (crates/helmsman-nodesim/tests/stand_in/share_writes.rs, "the pages
//! that may control it").

use helmsman_nodecore::api::{ModuleView, NodeView, ShareView, State, settings_json};
use helmsman_nodecore::http::{self, Read, Request};
use helmsman_nodecore::iomap;
use helmsman_nodecore::router::{Control, Effect, Outcome, handle};
use helmsman_nodecore::settings::{
    self, Invalid, LEN, Net, PAGES_CHARS, PAGES_MAX, Settings, VERSION, page_origin,
};
use proptest::prelude::*;
use serde_json::{Value as Json, json};

// ------------------------------------------------------------ the texts

const ADD: &str = "To control the Skipper from that page without signing in, add its address on the Skipper's own page under \"Pages that may control this Skipper without sign-in\"; or sign in with the Skipper's token.";

/// docs/EDGE.md, "TOKEN": no token carried.
const NONE: &str = "it carried no token";
/// docs/EDGE.md, "TOKEN": a wrong bearer token carried.
const WRONG: &str = "the token it carried is not this Skipper's";

/// docs/EDGE.md, the list is empty.
fn empty_list(origin: &str, tok: &str) -> String {
    format!(
        "the web page at {origin} may not control this Skipper without sign-in, and {tok}: no page is on the Skipper's list of pages that may, so it did not act on this request. Nothing was changed. {ADD}"
    )
}

/// docs/EDGE.md, the page is not on it.
fn not_listed(origin: &str, tok: &str) -> String {
    format!(
        "the web page at {origin} is not on this Skipper's list of pages that may control it without sign-in, and {tok}, so it did not act on this request. Nothing was changed. {ADD}"
    )
}

/// docs/EDGE.md, an `Origin` that is no page's address (`null`).
fn cannot_check(tok: &str) -> String {
    format!(
        "this request came from a web page whose address the Skipper cannot check (a page opened from a file, or one in a sandbox), and {tok}, so the Skipper did not act on it. Nothing was changed. Open the page from its http:// or https:// address, or sign in with the Skipper's token."
    )
}

/// docs/EDGE.md, no `X-Helmsman-Request` (a Stop too): the refusal from
/// before the list, whatever the list says.
fn no_header(tok: &str) -> String {
    format!(
        "this request came from a web page that is not Helmsman's, and {tok}, so the Skipper did not act on it. Nothing was changed."
    )
}

// ------------------------------------------------------------ page_origin

/// What a browser puts in `Origin` for a page's address: scheme and host
/// in lower case, the scheme's own port dropped, nothing after the host.
#[test]
fn a_page_address_is_kept_as_a_browser_names_it_in_origin() {
    for (given, want) in [
        ("https://192.168.3.10:8081", "https://192.168.3.10:8081"),
        ("http://hmi.example", "http://hmi.example"),
        ("HTTPS://Box.Example", "https://box.example"),
        ("HtTp://BOX", "http://box"),
        // The scheme's own port goes; another scheme's port stays.
        ("https://box:443", "https://box"),
        ("http://box:80", "http://box"),
        ("http://box:443", "http://box:443"),
        ("https://box:80", "https://box:80"),
        ("https://box:8443", "https://box:8443"),
        ("http://box:1", "http://box:1"),
        ("http://box:65535", "http://box:65535"),
        // A whole page address: what follows the host is dropped.
        ("https://box/", "https://box"),
        ("https://box/monitor/index.html", "https://box"),
        ("https://box:8081/a/b?c=d#e", "https://box:8081"),
        ("https://box?x=1", "https://box"),
        ("https://box#top", "https://box"),
        ("https://box:443/", "https://box"),
        // IPv6 in brackets, a punycode name.
        ("http://[::1]:8080", "http://[::1]:8080"),
        ("http://[::1]:80", "http://[::1]"),
        ("https://[FE80::1]:8443/x", "https://[fe80::1]:8443"),
        ("http://xn--bcher-kva.example", "http://xn--bcher-kva.example"),
        ("https://XN--BCHER-KVA.EXAMPLE", "https://xn--bcher-kva.example"),
        // Pasted with space around it.
        ("  https://box  ", "https://box"),
        ("\thttps://box\r\n", "https://box"),
    ] {
        assert_eq!(page_origin(given).as_deref(), Some(want), "{given:?}");
    }
}

/// docs/EDGE.md: "A user name, another scheme and `null` ... are
/// refused"; a host outside letters, digits, `-` and `.` (or IPv6 in
/// brackets), a port outside 1 to 65535 (settings.rs `page_origin`).
#[test]
fn what_is_no_page_address_is_refused() {
    let long_port = format!("http://box:{}", "9".repeat(40));
    for bad in [
        "",
        "   ",
        "null",
        "NULL",
        "Null",
        "file:///etc/passwd",
        "file://",
        "javascript:alert(1)",
        "JAVASCRIPT:alert(document.domain)",
        "data:text/html,<script>alert(1)</script>",
        "ftp://box",
        "ws://box",
        "wss://box",
        "chrome-extension://abcdef",
        "about:blank",
        "box",
        "box:8080",
        "//box",
        "http:/box",
        "http:box",
        "https:\\\\box",
        "http://",
        "https://",
        "http:///x",
        "http://:8080",
        "http://user@box",
        "http://user:pw@box",
        "http://@box",
        "https://hmi.example@evil.example",
        "http://box:0",
        "http://box:00",
        "http://box:65536",
        "http://box:99999",
        "http://box:-1",
        "http://box:+80",
        "http://box:8o",
        long_port.as_str(),
        "http://bücher.example",
        "https://BÜCHER.example",
        "http://bo x",
        "http:// box",
        "http://box\u{0}",
        "http://box\r\nX-Evil: 1",
        "http://box%2eexample",
        "http://box_name",
        "http://<script>",
        "http://\"box\"",
        "http://[::1",
        "http://::1",
        "http://[evil.example]",
        "http://[::1]x",
        "http://box\u{200b}",
        "http://ｂｏｘ",
    ] {
        assert_eq!(page_origin(bad), None, "{bad:?}");
    }
}

/// A host or a path far past anything the list holds: answered, no panic.
#[test]
fn an_overlong_address_does_not_break_the_reader() {
    for text in [
        format!("https://{}", "a".repeat(100_000)),
        format!("https://box/{}", "/".repeat(100_000)),
        format!("https://box:{}", "1".repeat(100_000)),
        format!("https://{}", "[".repeat(10_000)),
        "https://".repeat(10_000),
    ] {
        if let Some(o) = page_origin(&text) {
            assert!(clean(&o), "{o:.80}");
        }
    }
    assert_eq!(
        page_origin(&format!("https://box/{}", "/".repeat(100_000))).as_deref(),
        Some("https://box")
    );
}

/// What a browser could send as an `Origin`: no space, no control, no
/// upper case, no user, nothing after the host, not the scheme's own port.
fn clean(o: &str) -> bool {
    let rest = o
        .strip_prefix("http://")
        .map(|r| (r, ":80"))
        .or_else(|| o.strip_prefix("https://").map(|r| (r, ":443")));
    let Some((rest, own)) = rest else { return false };
    !rest.is_empty()
        && !rest.ends_with(own)
        && rest.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.' | b':' | b'[' | b']')
        })
}

proptest! {
    /// Whatever text is given, an address that comes out is one a browser
    /// could name, and reading it again gives it back.
    #[test]
    fn page_origin_gives_only_clean_addresses_and_is_idempotent(
        text in prop_oneof![
            any::<String>(),
            "(?i)(https?|ftp|file|null|javascript):(//)?[a-z0-9.@:\\[\\]/?#%\\- _\\r\\n\\t]{0,40}",
        ],
    ) {
        if let Some(o) = page_origin(&text) {
            prop_assert!(clean(&o), "{:?} gave {:?}", text, o);
            prop_assert_eq!(page_origin(&o), Some(o.clone()), "{:?}", text);
        }
    }

    /// A page's address, with its case and its path as a person might
    /// write them, comes out as the browser's `Origin` for it.
    #[test]
    fn a_page_address_normalises_as_a_browser_would(
        secure in any::<bool>(),
        upper_scheme in any::<bool>(),
        host in "[a-z][a-z0-9-]{0,10}[a-z0-9](\\.[a-z][a-z0-9]{0,8}){0,3}",
        upper in proptest::collection::vec(any::<bool>(), 64),
        port in proptest::option::of(1u16..=65535),
        tail in "(/[a-z0-9.]{0,6}|\\?[a-z=&]{0,6}|#[a-z]{0,6}){0,3}",
    ) {
        let scheme = if secure { "https" } else { "http" };
        let written_scheme = if upper_scheme { scheme.to_uppercase() } else { scheme.to_string() };
        let written_host: String = host
            .chars()
            .zip(upper.iter().cycle())
            .map(|(c, &u)| if u { c.to_ascii_uppercase() } else { c })
            .collect();
        let written_port = port.map(|p| format!(":{p}")).unwrap_or_default();
        let text = format!("{written_scheme}://{written_host}{written_port}{tail}");
        let own = if secure { 443 } else { 80 };
        let want_port = match port {
            Some(p) if p != own => format!(":{p}"),
            _ => String::new(),
        };
        let want = format!("{scheme}://{host}{want_port}");
        prop_assert_eq!(page_origin(&text), Some(want), "{}", text);
    }
}

// ------------------------------------------------------------ the limits

fn with_pages(pages: &[&str]) -> Settings {
    Settings {
        token: "tok".into(),
        pages: pages.iter().map(|p| (*p).to_string()).collect(),
        ..Settings::default()
    }
}

/// Four pages whose addresses take exactly 85 characters.
const FULL: [&str; 4] = [
    "https://192.168.3.10:8081",
    "http://hmi.example",
    "https://[fe80::1]:8443",
    "http://10.0.0.1:8790",
];

#[test]
fn the_limits_are_four_pages_and_85_characters() {
    assert_eq!((PAGES_MAX, PAGES_CHARS), (4, 85));
    assert_eq!(FULL.iter().map(|p| p.len()).sum::<usize>(), 85);
    assert_eq!(with_pages(&FULL).validate(), Ok(()));
    assert_eq!(with_pages(&[]).validate(), Ok(()));
    // One character more.
    let over = [FULL[0], FULL[1], FULL[2], "http://10.0.0.11:8790"];
    assert_eq!(with_pages(&over).validate(), Err(Invalid::Pages));
    // One page more, each short.
    let five = ["http://a", "http://b", "http://c", "http://d", "http://e"];
    assert_eq!(with_pages(&five).validate(), Err(Invalid::Pages));
    assert_eq!(with_pages(&five[..4]).validate(), Ok(()));
    // One page alone past the characters.
    let long = format!("https://{}", "a".repeat(80));
    assert_eq!(with_pages(&[&long]).validate(), Err(Invalid::Pages));
}

/// settings.rs `Invalid::Page`: an entry that is not as `page_origin`
/// gives it, or one named twice.
#[test]
fn a_list_holds_only_browser_addresses_each_once() {
    for bad in [
        vec!["https://a", "https://a"],
        vec!["HTTPS://A"],
        vec!["https://a/"],
        vec!["https://a:443"],
        vec![""],
        vec!["null"],
        vec!["https://a", " https://b"],
        vec!["http://user@a"],
        vec!["https://a\nhttps://b"],
    ] {
        assert_eq!(with_pages(&bad).validate(), Err(Invalid::Page), "{bad:?}");
    }
    assert_eq!(with_pages(&["http://a", "https://a"]).validate(), Ok(()));
}

// ------------------------------------------------------------ the record

/// The record the settings-net fixture's node held before the list
/// existed: encoded by origin/dev (1518aec2), whose bytes 163..252 were
/// reserved and written as zeros.
const BEFORE_PAGES: &[u8; LEN] = include_bytes!("fixtures/settings_v1_before_pages.bin");
/// The same node with [`FULL`] on its list, as this firmware writes it.
const WITH_PAGES: &[u8; LEN] = include_bytes!("fixtures/settings_v1_with_pages.bin");

fn press_5() -> Settings {
    Settings {
        net: Net::Static {
            ip: [192, 168, 33, 56],
            prefix: 24,
            gateway: [192, 168, 33, 1],
        },
        name: "press-5".into(),
        site: "line-a".into(),
        token: "tok-7f3a91c2".into(),
        log_sink: Some(([192, 168, 3, 10], 5514)),
        api_port: 8080,
        pages: Vec::new(),
    }
}

/// An old record reads as an empty list, with every other field as it was.
#[test]
fn a_record_written_before_the_list_reads_as_an_empty_list() {
    let (seq, s) = settings::decode(BEFORE_PAGES).expect("an old record still reads");
    assert_eq!(seq, 41);
    assert_eq!(s, press_5());
    assert_eq!(s.pages, Vec::<String>::new());
}

/// The record keeps its size and layout version, and the list goes only
/// where the reserved zeros were: what an older firmware reads (bytes 0
/// to 163) is the record without the list.
#[test]
fn the_list_goes_into_the_reserved_bytes_and_nothing_else_moves() {
    assert_eq!((LEN, VERSION), (256, 1));
    let full = Settings {
        pages: FULL.iter().map(|p| (*p).to_string()).collect(),
        ..press_5()
    };
    let mut frame = [0u8; LEN];
    settings::encode(&full, 41, &mut frame);
    assert_eq!(&frame, WITH_PAGES, "the layout this firmware writes");
    assert_eq!(u16::from_le_bytes([frame[4], frame[5]]), 1, "version 1");
    assert_eq!(&frame[..163], &BEFORE_PAGES[..163], "the fields before the list");
    assert!(BEFORE_PAGES[163..252].iter().all(|&b| b == 0));
    assert_eq!(settings::decode(&frame), Some((41, full)));

    // Emptied again, it is the old record byte for byte.
    let mut again = [0u8; LEN];
    settings::encode(&press_5(), 41, &mut again);
    assert_eq!(&again, BEFORE_PAGES);
}

/// The list read back is the list written, for each size up to the full.
#[test]
fn a_list_survives_the_record() {
    for n in 0..=FULL.len() {
        let s = Settings {
            pages: FULL[..n].iter().map(|p| (*p).to_string()).collect(),
            ..press_5()
        };
        let mut frame = [0u8; LEN];
        settings::encode(&s, 7, &mut frame);
        assert_eq!(settings::decode(&frame), Some((7, s.clone())), "{n} pages");
        let found = settings::choose(&frame, &[0xff; LEN]).expect("chosen");
        assert_eq!(found.settings.pages, s.pages);
    }
}

/// `frame` with its checksum made right again.
fn sealed(mut frame: [u8; LEN]) -> [u8; LEN] {
    let c = settings::checksum(&frame[..LEN - 4]);
    frame[LEN - 4..].copy_from_slice(&c.to_le_bytes());
    frame
}

/// docs/EDGE.md: "Stored list bytes this firmware cannot read as a list
/// are read as an empty one, and the rest of the settings (the token
/// too) stand." Every other field is as it was, and the record is still
/// the one that is chosen at boot.
#[test]
fn a_record_whose_page_bytes_are_garbage_loads_with_an_empty_list() {
    let mut cases: Vec<(&str, Vec<u8>)> = vec![
        ("length past the area", [vec![255u8], vec![b'a'; 88]].concat()),
        ("not utf-8", [vec![88u8], vec![0xff; 88]].concat()),
        ("a length with nothing behind it", vec![40u8]),
        ("null", [vec![4u8], b"null".to_vec()].concat()),
        ("not an origin", [vec![9u8], b"hmi.local".to_vec()].concat()),
        ("a path", [vec![21u8], b"https://hmi.example/x".to_vec()].concat()),
        (
            "not as a browser names it",
            [vec![19u8], b"HTTPS://HMI.EXAMPLE".to_vec()].concat(),
        ),
        (
            "one page twice",
            [vec![38u8], b"https://a\nhttps://a".to_vec()].concat(),
        ),
        (
            "five pages",
            [
                vec![44u8],
                b"http://a\nhttp://b\nhttp://c\nhttp://d\nhttp://e".to_vec(),
            ]
            .concat(),
        ),
        (
            "a user name",
            [vec![22u8], b"http://user@hmi.example".to_vec()].concat(),
        ),
        ("all ones", vec![0xffu8; 89]),
    ];
    // Two valid pages of 87 characters in all: more than the 85 the list holds.
    let long = format!("https://{}\nhttps://{}", "a".repeat(35), "b".repeat(35));
    assert_eq!(long.len(), 87);
    cases.push((
        "over the characters",
        [vec![u8::try_from(long.len()).unwrap()], long.into_bytes()].concat(),
    ));
    for (what, bytes) in cases {
        let mut frame = *BEFORE_PAGES;
        frame[163..163 + bytes.len()].copy_from_slice(&bytes);
        let frame = sealed(frame);
        let (seq, s) =
            settings::decode(&frame).unwrap_or_else(|| panic!("{what}: the record no longer reads"));
        assert_eq!(seq, 41, "{what}");
        assert_eq!(
            s,
            press_5(),
            "{what}: the token and the rest stand, the list is empty"
        );
        assert_eq!(s.token, "tok-7f3a91c2", "{what}");
        let found = settings::choose(&frame, &[0xff; LEN])
            .unwrap_or_else(|| panic!("{what}: the record is not chosen"));
        assert_eq!(found.settings, press_5(), "{what}");
    }
}

proptest! {
    /// Bytes on flash where the list goes that this firmware would never
    /// write (a torn write, another firmware, a hand-made image) with the
    /// checksum made to fit: never a panic, and never a list the settings
    /// would refuse; the record and its token always read.
    #[test]
    fn a_record_with_any_bytes_where_the_list_goes_reads_safely(
        bytes in proptest::collection::vec(any::<u8>(), 89),
        len in any::<u8>(),
        text in "[a-zA-Z0-9:/.\\[\\]@\\n\\r -]{0,88}",
        as_text in any::<bool>(),
    ) {
        let mut frame = *BEFORE_PAGES;
        if as_text {
            // Text, its length as written or past it.
            let n = u8::try_from(text.len()).unwrap();
            frame[163] = if len % 2 == 0 { n } else { n.saturating_add(len % 9) };
            frame[164..164 + text.len()].copy_from_slice(text.as_bytes());
        } else {
            frame[163] = len;
            frame[164..252].copy_from_slice(&bytes[..88]);
        }
        let frame = sealed(frame);
        let decoded = settings::decode(&frame);
        prop_assert!(decoded.is_some(), "bytes in the list's place lose the record");
        if let Some((_, s)) = decoded {
            prop_assert_eq!(&s.token, "tok-7f3a91c2");
            prop_assert_eq!(&s.name, "press-5");
            prop_assert!(s.pages.len() <= PAGES_MAX, "{:?}", s.pages);
            prop_assert!(s.pages.iter().map(String::len).sum::<usize>() <= PAGES_CHARS, "{:?}", s.pages);
            for p in &s.pages {
                prop_assert_eq!(page_origin(p), Some(p.clone()), "{:?}", s.pages);
            }
            prop_assert_eq!(s.validate(), Ok(()));
        }
    }

    /// Any list the settings take is the list read back.
    #[test]
    fn any_list_the_settings_take_survives_the_record(
        pages in proptest::collection::vec(
            ("[a-z][a-z0-9]{0,12}", any::<bool>(), proptest::option::of(1u16..=65535)),
            0..=4,
        ),
        seq in any::<u32>(),
    ) {
        let pages: Vec<String> = pages
            .into_iter()
            .filter_map(|(h, secure, port)| {
                let s = if secure { "https" } else { "http" };
                page_origin(&format!("{s}://{h}{}", port.map(|p| format!(":{p}")).unwrap_or_default()))
            })
            .collect();
        let s = Settings { pages, ..press_5() };
        prop_assume!(s.validate().is_ok());
        let mut frame = [0u8; LEN];
        settings::encode(&s, seq, &mut frame);
        prop_assert_eq!(settings::decode(&frame), Some((seq, s)));
    }
}

// ------------------------------------------------------------ the router

/// One open value the running program takes, one locked.
const MAP: &str = "share fill_weight real hr:20:f32 min=50 max=500\nshare recipe int hr:30 locked\n";

fn shares() -> Vec<ShareView> {
    let m = iomap::parse(MAP).expect("the map reads");
    m.shares
        .iter()
        .map(|s| ShareView {
            name: s.name.clone(),
            ty: s.ty.word(),
            address: s.token(),
            writable: s.writable_table(),
            bound: true,
            value: None,
        })
        .collect()
}

/// The write to `fill_weight` was decided and is to be committed.
fn wrote(o: &Outcome) -> bool {
    matches!(o, Outcome::Effect(Effect::WriteShare { write: Some(_), .. }))
}

fn view(running: bool) -> NodeView {
    NodeView {
        module: running.then(|| ModuleView {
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
        io_map: MAP.into(),
        shares: shares(),
        one_block: false,
        check: None,
        firmware: None,
        keeps_stop: true,
        stopped: None,
        map_error: None,
    }
}

/// A Skipper with the token `tok` and two pages on its list.
fn listing() -> Settings {
    with_pages(&["https://hmi.example", "http://192.168.3.10:8081"])
}

fn req(method: &str, path: &str, head: &str, body: &str) -> Request {
    let text = format!(
        "{method} {path} HTTP/1.1\r\nHost: skipper\r\n{head}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    match http::parse(text.as_bytes()) {
        Ok(Read::Done(r, _)) => r,
        other => panic!("{method} {path} {head:?}: {other:?}"),
    }
}

fn stop(head: &str, s: &Settings) -> Outcome {
    handle(&req("POST", "/api/modules/press/stop", head, ""), &view(true), s)
}

fn write(head: &str, s: &Settings) -> Outcome {
    handle(
        &req("PUT", "/api/registers/fill_weight", head, r#"{"value":130}"#),
        &view(true),
        s,
    )
}

fn stops() -> Outcome {
    Outcome::Effect(Effect::Control {
        name: "press".into(),
        action: Control::Stop,
    })
}

/// The 403's `error`, if the outcome is a 403 with a JSON body.
fn forbidden(o: &Outcome) -> Option<String> {
    match o {
        Outcome::Reply(r) if r.status == 403 => {
            let j: Json = serde_json::from_slice(&r.body)
                .unwrap_or_else(|e| panic!("a 403 that is not JSON ({e}): {o:?}"));
            Some(
                j["error"]
                    .as_str()
                    .unwrap_or_else(|| panic!("a 403 with no error: {j}"))
                    .to_string(),
            )
        }
        _ => None,
    }
}

const H: &str = "X-Helmsman-Request: 1\r\n";

fn from(origin: &str) -> String {
    format!("Origin: {origin}\r\n{H}")
}

/// docs/EDGE.md: no `Origin` (a panel, a script) is not asked, with the
/// header or without, whatever the list says.
#[test]
fn a_request_with_no_origin_is_not_asked() {
    for s in [listing(), with_pages(&[])] {
        for head in [
            "",
            H,
            "Authorization: Bearer wrong\r\n",
            "Referer: https://evil.example/\r\n",
        ] {
            assert_eq!(stop(head, &s), stops(), "{head:?} {:?}", s.pages);
            assert!(wrote(&write(head, &s)), "{head:?} {:?}", s.pages);
        }
    }
}

/// docs/EDGE.md: without `X-Helmsman-Request` a page's request, a
/// Stop too, is the refusal from before the list, whatever the list
/// says, listed page or not.
#[test]
fn a_page_without_the_header_gets_the_old_refusal_whatever_the_list() {
    for s in [listing(), with_pages(&[])] {
        for origin in [
            "https://hmi.example",
            "https://evil.example",
            "http://192.168.3.10:8081",
        ] {
            let head = format!("Origin: {origin}\r\n");
            for (what, o) in [("stop", stop(&head, &s)), ("write", write(&head, &s))] {
                assert_eq!(
                    forbidden(&o),
                    Some(no_header(NONE)),
                    "{what} {origin} {:?}",
                    s.pages
                );
            }
        }
    }
}

/// A listed page with the header is acted on, as the browser writes its
/// `Origin` and as a person might (case, the scheme's own port).
#[test]
fn a_listed_page_with_the_header_is_acted_on() {
    let s = listing();
    for origin in [
        "https://hmi.example",
        "HTTPS://HMI.EXAMPLE",
        "https://Hmi.Example:443",
        "http://192.168.3.10:8081",
        "HTTP://192.168.3.10:8081",
    ] {
        for head in [
            from(origin),
            format!("origin: {origin}\r\nx-helmsman-request: yes\r\n"),
        ] {
            assert_eq!(stop(&head, &s), stops(), "{head:?}");
            assert!(wrote(&write(&head, &s)), "{head:?}");
        }
    }
}

/// A value write from a page that is not on the list, however close
/// its address, is 403 with the page named as the list would hold it;
/// the Stop from the same page is acted on (docs/EDGE.md: Stop open).
#[test]
fn a_page_not_on_the_list_is_refused_however_close() {
    let s = listing();
    for (origin, named) in [
        ("https://evil.example", "https://evil.example"),
        ("HTTPS://Evil.Example:443", "https://evil.example"),
        // The other scheme of a listed host, both ways.
        ("http://hmi.example", "http://hmi.example"),
        ("https://192.168.3.10:8081", "https://192.168.3.10:8081"),
        // Another port of a listed host.
        ("https://hmi.example:8443", "https://hmi.example:8443"),
        ("http://192.168.3.10", "http://192.168.3.10"),
        ("http://192.168.3.10:808", "http://192.168.3.10:808"),
        // Names that start or end like a listed one.
        (
            "https://hmi.example.evil.example",
            "https://hmi.example.evil.example",
        ),
        ("https://evilhmi.example", "https://evilhmi.example"),
        ("https://hmi.exampl", "https://hmi.exampl"),
        ("https://xhmi.example", "https://xhmi.example"),
        ("https://hmi.examplex", "https://hmi.examplex"),
        ("http://192.168.3.1:8081", "http://192.168.3.1:8081"),
        ("http://192.168.3.100:8081", "http://192.168.3.100:8081"),
        ("http://2192.168.3.10:8081", "http://2192.168.3.10:8081"),
    ] {
        let head = from(origin);
        assert_eq!(
            forbidden(&write(&head, &s)),
            Some(not_listed(named, NONE)),
            "write {origin}"
        );
        assert_eq!(stop(&head, &s), stops(), "stop {origin}");
    }
}

/// An empty list (a fresh Skipper, an old record) lets no page through.
#[test]
fn an_empty_list_lets_no_page_through() {
    let s = with_pages(&[]);
    for (origin, named) in [
        ("https://hmi.example", "https://hmi.example"),
        ("HTTP://192.168.3.10:80", "http://192.168.3.10"),
        ("http://localhost:8081", "http://localhost:8081"),
    ] {
        let head = from(origin);
        assert_eq!(
            forbidden(&write(&head, &s)),
            Some(empty_list(named, NONE)),
            "write {origin}"
        );
        assert_eq!(stop(&head, &s), stops(), "stop {origin}");
    }
    let fresh = Settings::factory();
    assert_eq!(fresh.pages, Vec::<String>::new());
    let head = from("https://hmi.example");
    assert_eq!(
        forbidden(&write(&head, &fresh)),
        Some(empty_list("https://hmi.example", NONE))
    );
    assert_eq!(stop(&head, &fresh), stops());
}

/// A value write with `Origin: null` (a file, a sandboxed frame) cannot
/// be checked, list or not; neither can any other `Origin` that is no
/// page's address. The Stop is still open.
#[test]
fn an_origin_that_is_no_page_address_is_refused() {
    for s in [listing(), with_pages(&[])] {
        for origin in ["null", "NULL"] {
            let head = from(origin);
            assert_eq!(
                forbidden(&write(&head, &s)),
                Some(cannot_check(NONE)),
                "write {origin} {:?}",
                s.pages
            );
            assert_eq!(stop(&head, &s), stops(), "stop {origin} {:?}", s.pages);
        }
        let long = format!("https://{}", "a".repeat(300));
        for origin in [
            "",
            "file://",
            "file:///C:/hmi.html",
            "https://user@hmi.example",
            "https://hmi.example@evil.example",
            "https://hmi.example:0",
            "https://hmi.example:65536",
            "chrome-extension://abcdef",
            "https://hmi.example, https://evil.example",
            "https://hmi.example https://evil.example",
            long.as_str(),
        ] {
            let head = from(origin);
            let o = write(&head, &s);
            let e = forbidden(&o).unwrap_or_else(|| panic!("write {origin:.60}: acted on: {o:?}"));
            assert!(e.contains("Nothing was changed."), "write {origin:.60}: {e}");
            assert_eq!(stop(&head, &s), stops(), "stop {origin:.60}");
        }
    }
}

/// docs/EDGE.md: "a request with the token is acted on from any page".
#[test]
fn the_token_is_acted_on_from_any_page() {
    for s in [listing(), with_pages(&[])] {
        for origin in ["https://evil.example", "null", "http://hmi.example"] {
            for head in [
                format!("Origin: {origin}\r\nAuthorization: Bearer tok\r\n"),
                format!("Origin: {origin}\r\nAuthorization: Bearer tok\r\n{H}"),
            ] {
                assert_eq!(stop(&head, &s), stops(), "{head:?} {:?}", s.pages);
                assert!(wrote(&write(&head, &s)), "{head:?} {:?}", s.pages);
            }
        }
    }
}

/// A token that is not the Skipper's is no token: it lets no unlisted
/// page write a value, whatever it carries. A browser page may send any
/// `Authorization` it likes (every origin's preflight is answered, and
/// `Authorization` is among the headers allowed), so a junk one must not
/// count as signing in. The Stop is open, so a wrong token beside the
/// header does not stop it either.
#[test]
fn a_wrong_token_does_not_let_an_unlisted_page_through() {
    for s in [listing(), with_pages(&[])] {
        for auth in [
            "Authorization: Bearer junk\r\n",
            "Authorization: Bearer tok2\r\n",
            "Authorization: Bearer to\r\n",
            "Authorization: Bearer \r\n",
            "Authorization: Bearer\r\n",
            "Authorization: bearer junk\r\n",
            "Authorization: Basic dG9rOnRvaw==\r\n",
            "Authorization: tok\r\n",
        ] {
            for origin in ["https://evil.example", "null"] {
                let head = format!("Origin: {origin}\r\n{auth}{H}");
                let o = write(&head, &s);
                assert!(
                    forbidden(&o).is_some(),
                    "write from {origin} with {auth:?}, list {:?}: acted on: {o:?}",
                    s.pages
                );
                assert_eq!(stop(&head, &s), stops(), "stop {origin} {auth:?}");
            }
        }
    }
    // A Skipper with no token set: a blank bearer is not its token.
    let no_token = Settings {
        token: String::new(),
        ..listing()
    };
    for auth in ["Authorization: Bearer \r\n", "Authorization: Bearer\r\n", ""] {
        let head = format!("Origin: https://evil.example\r\n{auth}{H}");
        assert!(forbidden(&write(&head, &no_token)).is_some(), "{auth:?}");
    }
}

/// docs/EDGE.md, TOKEN: a request that carried a wrong bearer token is
/// told "the token it carried is not this Skipper's", one that carried
/// none "it carried no token", in every page refusal.
#[test]
fn a_page_refusal_says_whether_a_wrong_token_was_carried() {
    let wrong = "Authorization: Bearer junk\r\n";
    for (s, origin, named) in [
        (with_pages(&[]), "https://evil.example", "https://evil.example"),
        (listing(), "https://evil.example", "https://evil.example"),
        (listing(), "http://hmi.example", "http://hmi.example"),
    ] {
        for (auth, tok) in [(wrong, WRONG), ("", NONE)] {
            let head = format!("Origin: {origin}\r\n{auth}{H}");
            let want = if s.pages.is_empty() {
                empty_list(named, tok)
            } else {
                not_listed(named, tok)
            };
            assert_eq!(forbidden(&write(&head, &s)), Some(want), "{origin} {auth:?}");
        }
    }
    for s in [listing(), with_pages(&[])] {
        for (auth, tok) in [(wrong, WRONG), ("", NONE)] {
            let head = format!("Origin: null\r\n{auth}{H}");
            assert_eq!(
                forbidden(&write(&head, &s)),
                Some(cannot_check(tok)),
                "null {auth:?}"
            );
            // Without the header, a Stop too.
            let head = format!("Origin: https://hmi.example\r\n{auth}");
            for (what, o) in [("stop", stop(&head, &s)), ("write", write(&head, &s))] {
                assert_eq!(forbidden(&o), Some(no_header(tok)), "{what} {auth:?}");
            }
        }
    }
}

/// A listed page is not turned away for a wrong token beside the header:
/// the wrong token is no token, and the page may act without one.
#[test]
fn a_listed_page_with_a_wrong_token_is_still_a_listed_page() {
    let head = format!("Origin: https://hmi.example\r\nAuthorization: Bearer wrong\r\n{H}");
    assert_eq!(stop(&head, &listing()), stops());
}

/// docs/EDGE.md: the refusals "come before the name or the body is
/// read": a name nothing has and a body that does not parse are refused
/// for the page, not for themselves. (The Stop is not refused for a
/// page, so it is not here.)
#[test]
fn the_page_is_refused_before_the_name_or_the_body_is_read() {
    let s = listing();
    let head = from("https://evil.example");
    for (method, path, body, v) in [
        ("PUT", "/api/registers/nothing", r#"{"value":1}"#, view(true)),
        ("PUT", "/api/registers/fill_weight", "x", view(true)),
        ("PUT", "/api/registers/fill_weight", "", view(true)),
    ] {
        let o = handle(&req(method, path, &head, body), &v, &s);
        assert_eq!(
            forbidden(&o),
            Some(not_listed("https://evil.example", NONE)),
            "{method} {path} {body:?}"
        );
    }
}

/// Run and Restart still take the token from any page, listed or not:
/// the list opens only the open writes (the Stop is open to all).
#[test]
fn the_list_does_not_open_run_or_restart() {
    let s = listing();
    for action in ["run", "restart"] {
        let path = format!("/api/modules/press/{action}");
        let o = handle(
            &req("POST", &path, &from("https://hmi.example"), ""),
            &view(true),
            &s,
        );
        assert!(
            matches!(&o, Outcome::Reply(r) if r.status == 401),
            "{action} from a listed page with no token: {o:?}"
        );
    }
}

/// Reads stay open from every page, the list's own read included.
#[test]
fn reads_stay_open_from_any_page() {
    for path in ["/api/node", "/api/registers", "/api/settings", "/settings", "/"] {
        let o = handle(
            &req("GET", path, &from("https://evil.example"), ""),
            &view(true),
            &with_pages(&[]),
        );
        assert!(
            matches!(&o, Outcome::Reply(r) if r.status == 200),
            "{path}: {o:?}"
        );
    }
}

// ------------------------------------------------------------ the settings API and form

fn put_settings(s: &Settings, auth: &str, body: &str) -> Outcome {
    handle(&req("PUT", "/api/settings", auth, body), &view(true), s)
}

fn form(s: &Settings, body: &str) -> Outcome {
    let text = format!(
        "POST /settings HTTP/1.1\r\nHost: skipper\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let r = match http::parse(text.as_bytes()) {
        Ok(Read::Done(r, _)) => r,
        other => panic!("{other:?}"),
    };
    handle(&r, &view(true), s)
}

const TOK: &str = "Authorization: Bearer tok\r\n";

fn saved(o: Outcome) -> Settings {
    match o {
        Outcome::Effect(Effect::SaveSettings { settings, .. }) => settings,
        other => panic!("not saved: {other:?}"),
    }
}

/// The reply's status and, for JSON, its `error`.
fn refusal(o: &Outcome) -> (u16, String) {
    match o {
        Outcome::Reply(r) => {
            let e = serde_json::from_slice::<Json>(&r.body)
                .ok()
                .and_then(|j| j["error"].as_str().map(str::to_string))
                .unwrap_or_else(|| String::from_utf8_lossy(&r.body).into_owned());
            (r.status, e)
        }
        other => panic!("not refused: {other:?}"),
    }
}

const LIMITS: &str =
    "pages: up to 4 pages, 85 characters in all (about three addresses like https://192.168.33.100:8081)";

/// `GET /api/settings` lists `pages`; `PUT` takes them, as the browser
/// names them, each once.
#[test]
fn put_settings_takes_the_list_as_a_browser_names_each_page() {
    let s = saved(put_settings(
        &with_pages(&[]),
        TOK,
        &json!({ "pages": [
            "HTTPS://HMI.Example:443/monitor?x=1#y",
            "http://192.168.3.10:8081/",
            " https://hmi.example ",
            "http://[::1]:80",
        ] })
        .to_string(),
    ));
    assert_eq!(
        s.pages,
        ["https://hmi.example", "http://192.168.3.10:8081", "http://[::1]"]
    );
    assert_eq!(s.token, "tok", "the token is kept");
    assert_eq!(
        settings_json(&s)["pages"],
        json!(["https://hmi.example", "http://192.168.3.10:8081", "http://[::1]"])
    );
    assert_eq!(settings_json(&with_pages(&[]))["pages"], json!([]));
    assert!(
        settings_json(&listing()).get("token").is_none(),
        "the token is never read back"
    );

    // Left out, the list is kept; given empty, it is emptied.
    assert_eq!(
        saved(put_settings(&listing(), TOK, r#"{"name":"press-5"}"#)).pages,
        listing().pages
    );
    assert_eq!(
        saved(put_settings(&listing(), TOK, r#"{"pages":[]}"#)).pages,
        Vec::<String>::new()
    );

    // The full list, after the addresses are made as the browser names them.
    let long_written = json!({ "pages": [
        "https://192.168.3.10:8081/a/very/long/path/that/is/not/kept/at/all/so/it/does/not/count",
        "HTTP://HMI.EXAMPLE:80/",
        "https://[FE80::1]:8443",
        "http://10.0.0.1:8790",
    ] });
    assert_eq!(
        saved(put_settings(&with_pages(&[]), TOK, &long_written.to_string())).pages,
        FULL
    );
}

/// What the list cannot hold is 422, naming the bad line or the limits,
/// and nothing is saved.
#[test]
fn put_settings_refuses_what_the_list_cannot_hold() {
    let five = json!({ "pages": ["http://a", "http://b", "http://c", "http://d", "http://e"] });
    assert_eq!(
        refusal(&put_settings(&listing(), TOK, &five.to_string())),
        (422, LIMITS.to_string())
    );
    let over = json!({ "pages": [FULL[0], FULL[1], FULL[2], "http://10.0.0.11:8790"] });
    assert_eq!(
        refusal(&put_settings(&listing(), TOK, &over.to_string())),
        (422, LIMITS.to_string())
    );

    for bad in [
        "null",
        "file:///hmi.html",
        "javascript:alert(1)",
        "http://user@hmi.example",
        "http://hmi.example:0",
        "http://hmi.example:65536",
        "hmi.example",
        "ftp://hmi.example",
        "http://bücher.example",
    ] {
        let body = json!({ "pages": ["https://hmi.example", bad] });
        let (status, e) = refusal(&put_settings(&listing(), TOK, &body.to_string()));
        assert_eq!(status, 422, "{bad}: {e}");
        assert!(e.starts_with("pages: "), "{bad}: {e}");
        assert!(e.contains(&format!("{bad:?}")), "names the line {bad:?}: {e}");
    }
    for body in [
        json!({ "pages": [1] }),
        json!({ "pages": [{"x": 1}] }),
        json!({ "pages": 7 }),
    ] {
        let (status, e) = refusal(&put_settings(&listing(), TOK, &body.to_string()));
        assert_eq!(status, 422, "{body}: {e}");
    }
}

/// A body of thousands of distinct pages is refused for what it is, 422
/// with the limits, at once: the refusal does not wait on reading or
/// checking each page. (The deadline is generous; a refusal that read
/// them all quadratically would miss it by far.)
#[test]
fn a_huge_list_is_refused_promptly_with_the_limits() {
    let page = |i: usize| format!("https://host-{i:05}.example");
    // As many distinct pages as the largest body the Skipper reads holds.
    let mut n = 0;
    let mut body = json!({ "pages": [] }).to_string();
    loop {
        let next = json!({ "pages": (0..=n).map(page).collect::<Vec<_>>() }).to_string();
        if next.len() > http::MAX_BODY {
            break;
        }
        body = next;
        n += 1;
    }
    assert!(body.len() > http::MAX_BODY - 40 && n > 400, "{} {n}", body.len());
    let start = std::time::Instant::now();
    let r = refusal(&put_settings(&listing(), TOK, &body));
    let took = start.elapsed();
    assert_eq!(r, (422, LIMITS.to_string()));
    assert!(took.as_secs() < 2, "took {took:?}");

    let mut fields = String::from("pages=");
    let mut m = 0;
    while fields.len() + 40 < http::MAX_BODY {
        fields.push_str(&page(m).replace(':', "%3A").replace('/', "%2F"));
        fields.push_str("%0D%0A");
        m += 1;
    }
    fields.push_str("&auth=tok");
    let start = std::time::Instant::now();
    let (status, page) = refusal(&form(&listing(), &fields));
    let took = start.elapsed();
    assert_eq!(status, 422, "{page:.300}");
    assert!(
        page.contains("up to 4 pages, 85 characters in all"),
        "{page:.300}"
    );
    assert!(took.as_secs() < 2, "took {took:?}");
}

/// docs/EDGE.md: "a page named twice is kept once", also when the two
/// differ only as the browser would not tell them apart.
#[test]
fn a_page_named_twice_is_kept_once() {
    let body =
        json!({ "pages": ["https://hmi.example", "HTTPS://HMI.EXAMPLE:443/x", "https://hmi.example"] });
    assert_eq!(
        saved(put_settings(&with_pages(&[]), TOK, &body.to_string())).pages,
        ["https://hmi.example"]
    );
}

/// Saving the list needs the token, as any settings save does.
#[test]
fn the_list_is_saved_only_with_the_token() {
    let body = json!({ "pages": ["https://evil.example"] }).to_string();
    for auth in [
        "",
        "Authorization: Bearer wrong\r\n",
        "Authorization: Bearer \r\n",
        "Origin: https://hmi.example\r\nX-Helmsman-Request: 1\r\n",
    ] {
        let o = put_settings(&listing(), auth, &body);
        assert!(
            matches!(&o, Outcome::Reply(r) if r.status == 401 || r.status == 403),
            "{auth:?}: {o:?}"
        );
    }
    for fields in [
        "pages=https%3A%2F%2Fevil.example",
        "pages=https%3A%2F%2Fevil.example&auth=",
        "pages=https%3A%2F%2Fevil.example&auth=wrong",
        "pages=https%3A%2F%2Fevil.example&auth=to",
    ] {
        let o = form(&listing(), fields);
        assert!(
            matches!(&o, Outcome::Reply(r) if r.status == 401),
            "{fields}: {o:?}"
        );
    }
}

/// The form: one address a line, CRLF as a browser sends a textarea,
/// blank lines and space ignored, each line made as the browser names
/// it; a bad line is 422 naming it; an empty field empties the list; a
/// form with no `pages` field (a page loaded before the list existed)
/// keeps it.
#[test]
fn the_form_takes_one_page_a_line() {
    let s = saved(form(
        &with_pages(&[]),
        "pages=%0D%0AHTTPS%3A%2F%2FHMI.example%3A443%2Fmonitor%0D%0A%0D%0A++http%3A%2F%2F192.168.3.10%3A8081++%0D%0A%0D%0A&auth=tok",
    ));
    assert_eq!(s.pages, listing().pages);
    let s = saved(form(
        &with_pages(&[]),
        "pages=https%3A%2F%2Fa%0Ahttps%3A%2F%2Fb&auth=tok",
    ));
    assert_eq!(s.pages, ["https://a", "https://b"], "a bare LF also ends a line");

    assert_eq!(
        saved(form(&listing(), "pages=&auth=tok")).pages,
        Vec::<String>::new()
    );
    assert_eq!(
        saved(form(&listing(), "pages=%0D%0A%0D%0A&auth=tok")).pages,
        Vec::<String>::new()
    );
    assert_eq!(
        saved(form(&listing(), "name=press-5&auth=tok")).pages,
        listing().pages
    );

    let (status, page) = refusal(&form(
        &with_pages(&[]),
        "pages=https%3A%2F%2Fa%0D%0Anull%0D%0Ahttps%3A%2F%2Fb&auth=tok",
    ));
    assert_eq!(status, 422, "{page}");
    assert!(page.contains("&quot;null&quot;"), "names the line: {page}");
    let (status, page) = refusal(&form(
        &with_pages(&[]),
        "pages=http%3A%2F%2Fa%0D%0Ahttp%3A%2F%2Fb%0D%0Ahttp%3A%2F%2Fc%0D%0Ahttp%3A%2F%2Fd%0D%0Ahttp%3A%2F%2Fe&auth=tok",
    ));
    assert_eq!(status, 422);
    assert!(
        page.contains(
            "up to 4 pages, 85 characters in all (about three addresses like https://192.168.33.100:8081)"
        ),
        "{page}"
    );

    // A line that is markup is named as text, never as markup.
    let (status, page) = refusal(&form(
        &with_pages(&[]),
        "pages=http%3A%2F%2F%3Cscript%3Ealert(1)%3C%2Fscript%3E&auth=tok",
    ));
    assert_eq!(status, 422);
    assert!(!page.contains("<script>"), "{page}");
}

/// On a Skipper with no token yet, the form saves without one, so a
/// fresh Skipper can be set up from its page.
#[test]
fn a_fresh_skipper_saves_its_list_from_the_form_without_a_token() {
    let fresh = Settings::factory();
    let s = saved(form(&fresh, "pages=https%3A%2F%2Fhmi.example&token=tok"));
    assert_eq!(
        (s.pages, s.token.as_str()),
        (vec!["https://hmi.example".to_string()], "tok")
    );
}

/// The Skipper's own page has the field, by the name the docs give it,
/// with the list in it one a line, and the current-token input a save
/// needs.
#[test]
fn the_page_shows_the_list_and_asks_for_the_current_token() {
    let page = match handle(&req("GET", "/settings", "", ""), &view(true), &listing()) {
        Outcome::Reply(r) => String::from_utf8(r.body).unwrap(),
        other => panic!("{other:?}"),
    };
    assert!(
        page.contains("Pages that may control this Skipper without sign-in"),
        "{page}"
    );
    assert!(page.contains(r#"name="pages""#), "{page}");
    assert!(
        page.contains("https://hmi.example\nhttp://192.168.3.10:8081")
            || page.contains("https://hmi.example\r\nhttp://192.168.3.10:8081"),
        "the list, one a line: {page}"
    );
    assert!(
        page.contains(r#"name="auth""#),
        "the current token's input: {page}"
    );
    assert!(!page.contains("tok\""), "the token is never on the page: {page}");
}
