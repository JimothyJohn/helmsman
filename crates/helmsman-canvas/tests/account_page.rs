//! The site's Account page (docs/account/): a static page that is the
//! browser client of the accounts service. What can be held to it without a
//! browser or a service: it is reachable from the site's menus, everything a
//! visitor reads follows the Voice rules (CLAUDE.md), its Content-Security-
//! Policy lets it talk to one API host and run no inline or evaluated code,
//! its script never builds markup from text, and `scripts/account-page.sh`
//! points it at another service without changing anything else.
//!
//! The journeys, against a real accounts server in a real browser, are
//! `scripts/account-smoke.py` (`make account-smoke`, docs/FEATURES.md "The
//! Account page"); they need `HELMSMAN_ACCOUNTS_RELAY_BIN` and are skipped,
//! with a printed line, without it.

use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn docs() -> PathBuf {
    root().join("docs")
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn page() -> String {
    read(&docs().join("account/index.html"))
}

fn script() -> String {
    read(&docs().join("account/account.js"))
}

// ---- the menus

/// The hrefs of the `<nav aria-label="Site">` menu, as written.
fn menu(html: &str) -> Option<Vec<String>> {
    let at = html.find("aria-label=\"Site\"")?;
    let rest = &html[at..];
    let end = rest.find("</nav>")?;
    let mut out = Vec::new();
    for part in rest[..end].split("href=\"").skip(1) {
        out.push(part[..part.find('"')?].to_string());
    }
    Some(out)
}

/// A menu href as a site path: `../find/` and `find/` are both `find/`.
fn site_path(href: &str) -> String {
    href.trim_start_matches("../")
        .trim_start_matches("./")
        .to_string()
}

/// Every page with the Site menu, found by looking for the menu, not by a list.
fn menu_pages() -> Vec<(PathBuf, Vec<String>)> {
    let mut out = Vec::new();
    let mut dirs = vec![docs()];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                // built apps and fixtures are not site pages
                if !matches!(
                    p.file_name().and_then(|n| n.to_str()),
                    Some(
                        "playground"
                            | "help"
                            | "library"
                            | "ci"
                            | "devices"
                            | "specs"
                            | "odva-correspondence"
                            | "brand"
                    )
                ) {
                    dirs.push(p);
                }
            } else if p.extension().is_some_and(|x| x == "html")
                && let Some(m) = menu(&read(&p))
            {
                out.push((p, m));
            }
        }
    }
    out
}

#[test]
fn the_page_exists_with_its_script_and_style() {
    for f in ["index.html", "account.js", "account.css"] {
        assert!(
            docs().join("account").join(f).is_file(),
            "docs/account/{f} is missing"
        );
    }
    let html = page();
    assert!(html.contains("<html lang=\"en\">"), "the page names its language");
    assert!(html.contains("name=\"viewport\""), "a phone gets a viewport");
    assert!(html.contains("<noscript>"), "a browser without script is told so");
    assert!(html.contains("src=\"account.js\""));
}

#[test]
fn the_committed_site_has_accounts_switched_off() {
    let js = read(&docs().join("site.js"));
    let lines: Vec<&str> = js
        .lines()
        .filter(|l| l.contains("HELMSMAN_ACCOUNTS") && !l.trim_start().starts_with("//"))
        .collect();
    assert!(
        lines.contains(&"window.HELMSMAN_ACCOUNTS = false;"),
        "the switch line is missing or not off: {lines:?}"
    );
    assert!(
        !js.lines().any(|l| l == "window.HELMSMAN_ACCOUNTS = true;"),
        "the committed site.js has accounts on"
    );
}

#[test]
fn with_accounts_off_no_menu_or_footer_lists_account() {
    let pages = menu_pages();
    assert!(pages.len() >= 4, "the menu pages were not found: {pages:?}");
    for (p, hrefs) in &pages {
        assert!(
            !hrefs.iter().any(|h| site_path(h) == "account/"),
            "{} lists Account in its menu while accounts are off: {hrefs:?}",
            p.display()
        );
        let html = read(p);
        assert!(
            !html.contains("href=\"account/\"") && !html.contains("href=\"../account/\""),
            "{} links to the account page while accounts are off",
            p.display()
        );
    }
}

#[test]
fn every_page_with_the_site_menu_loads_the_shared_script_that_adds_the_entry() {
    for (p, _) in menu_pages() {
        let html = read(&p);
        assert!(
            html.contains("src=\"site.js\"") || html.contains("src=\"../site.js\""),
            "{} has the Site menu and does not load site.js, so it can never show Account",
            p.display()
        );
    }
}

#[test]
fn the_menu_entries_of_other_pages_point_at_a_page_that_is_there() {
    for (p, hrefs) in menu_pages() {
        let base = p.parent().unwrap();
        for h in hrefs {
            if h.starts_with("http") || h.starts_with('#') {
                continue;
            }
            assert!(
                base.join(&h).join("index.html").is_file() || base.join(&h).is_file(),
                "{} links to {h}, which is not there",
                p.display()
            );
        }
    }
}

// ---- Voice (CLAUDE.md): everything a visitor reads

/// The text a visitor can read in an HTML page: its text nodes outside
/// script and style, and the attributes a reader or a screen reader gets.
fn visible_html(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = html;
    let mut skip_until: Option<&str> = None;
    while let Some(lt) = rest.find('<') {
        let text = &rest[..lt];
        if skip_until.is_none() && !text.trim().is_empty() {
            out.push(text.trim().to_string());
        }
        rest = &rest[lt..];
        let Some(gt) = rest.find('>') else { break };
        let tag = &rest[1..gt];
        if let Some(end) = skip_until {
            if tag.eq_ignore_ascii_case(end) {
                skip_until = None;
            }
        } else if tag.starts_with("script") {
            skip_until = Some("/script");
        } else if tag.starts_with("style") {
            skip_until = Some("/style");
        } else if tag.starts_with("meta") && tag.contains("name=\"description\"") {
            out.extend(attr(tag, "content"));
        } else if !tag.starts_with('!') && !tag.starts_with("meta") && !tag.starts_with("link") {
            for a in ["aria-label", "title", "placeholder", "alt", "aria-description"] {
                out.extend(attr(tag, a));
            }
        }
        rest = &rest[gt + 1..];
    }
    out
}

fn attr(tag: &str, name: &str) -> Vec<String> {
    let key = format!(" {name}=\"");
    tag.match_indices(&key)
        .filter_map(|(at, _)| {
            let v = &tag[at + key.len()..];
            Some(v[..v.find('"')?].to_string())
        })
        .collect()
}

/// The string literals of a script (single, double and template), which is
/// where a script keeps what it shows. Comments are skipped.
fn literals(js: &str) -> Vec<String> {
    let b = js.as_bytes();
    let (mut i, mut out) = (0, Vec::new());
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                    i += 1;
                }
                i += 2;
            }
            q @ (b'\'' | b'"' | b'`') => {
                let start = i + 1;
                i += 1;
                while i < b.len() && b[i] != q {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    if q != b'`' && b.get(i) == Some(&b'\n') {
                        break;
                    }
                    i += 1;
                }
                if let Some(s) = js.get(start..i.min(b.len())) {
                    out.push(s.to_string());
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    out
}

/// What a visitor must not read (CLAUDE.md "Voice"): the word "agent" on a
/// marketing page, the language, the cloud and relay, the model vendor,
/// a status or a roadmap. Whole words, any case.
const BANNED: &[&str] = &[
    "agent",
    "agents",
    "agentic",
    "rust",
    "crate",
    "crates",
    "cargo",
    "relay",
    "aws",
    "lambda",
    "dynamodb",
    "cloudformation",
    "raspberry",
    "anthropic",
    "claude",
    "openai",
    "openrouter",
    "deepseek",
    "gpt",
    "llm",
    "roadmap",
    "beta",
    "alpha",
    "preview",
    "planned",
    "forecast",
    "upcoming",
    "stub",
    "todo",
    "wip",
    "tbd",
];
const BANNED_PHRASES: &[&str] = &[
    "early release",
    "early access",
    "coming soon",
    "work in progress",
    "not yet implemented",
    "under construction",
    "model vendor",
    "not supported yet",
    "in development",
];

fn words(s: &str) -> impl Iterator<Item = String> + '_ {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
}

fn voice_violations(what: &str, strings: &[String]) -> Vec<String> {
    let mut bad = Vec::new();
    for s in strings {
        let lower = s.to_lowercase();
        for w in words(s) {
            if BANNED.contains(&w.as_str()) {
                bad.push(format!("{what}: {w:?} in {s:?}"));
            }
        }
        for p in BANNED_PHRASES {
            if lower.contains(p) {
                bad.push(format!("{what}: {p:?} in {s:?}"));
            }
        }
        // a dollar amount, and a device bounty
        if lower.contains('$') && lower.contains("bount") {
            bad.push(format!("{what}: a dollar amount on the bounty in {s:?}"));
        }
    }
    bad
}

#[test]
fn what_a_visitor_reads_follows_the_voice_rules() {
    let mut bad = voice_violations("index.html", &visible_html(&page()));
    // a string that is an API path ("/domains/confirm/preview") is not read by anyone
    let read_by_a_visitor: Vec<String> = literals(&script())
        .into_iter()
        .filter(|l| !l.starts_with('/') || l.contains(' '))
        .collect();
    bad.extend(voice_violations("account.js", &read_by_a_visitor));
    assert!(
        literals(&script())
            .iter()
            .any(|l| l == "Accounts are not available on this site."),
        "the off state's line is not what the brief says"
    );
    // "a eight-digit code": the article for a word that starts with a vowel sound
    for s in visible_html(&page()).iter().chain(&read_by_a_visitor) {
        let lower = format!(" {} ", s.to_lowercase());
        for w in [" a eight", " a eleven", " a hour", " a honest", " a 8-"] {
            if lower.contains(w) {
                bad.push(format!("grammar: {:?} in {s:?}", w.trim()));
            }
        }
    }
    assert!(bad.is_empty(), "Voice (CLAUDE.md):\n{}", bad.join("\n"));
}

#[test]
fn the_voice_check_catches_what_it_is_for() {
    for (s, hit) in [
        ("Ask the agent to fix it", true),
        ("Agentic flow", true),
        ("Powered by Rust", true),
        ("Hosted on AWS Lambda", true),
        ("Sent through the relay", true),
        ("Ask Claude", true),
        ("Early release", true),
        ("On the roadmap", true),
        ("Your organization", false),
        ("Sign in with your email address", false),
        ("The management of agents.txt", true),
        ("Magent", false),
        ("trusted", false),
    ] {
        let found = !voice_violations("t", &[s.to_string()]).is_empty();
        assert_eq!(found, hit, "{s:?}");
    }
    let html = "<title>t</title><p>Hello <b>there</b></p><script>agent()</script><style>.relay{}</style><a aria-label=\"the agent\" href=\"x\">go</a>";
    let seen = visible_html(html);
    assert!(
        seen.contains(&"Hello".to_string()) && seen.contains(&"the agent".to_string()),
        "{seen:?}"
    );
    assert!(
        !seen.iter().any(|s| s.contains("agent()") || s.contains("relay")),
        "{seen:?}"
    );
    assert_eq!(
        literals("a('x y', \"z\"); // 'no'\n /* 'nor' */ `t`"),
        ["x y", "z", "t"]
    );
}

// ---- the CSP

fn csp(html: &str) -> String {
    let at = html
        .find("http-equiv=\"Content-Security-Policy\"")
        .expect("a CSP meta tag");
    let rest = &html[at..];
    let start = rest.find("content=\"").expect("content") + 9;
    let end = rest[start..].find('"').expect("closing quote");
    rest[start..start + end].to_string()
}

fn directive<'a>(csp: &'a str, name: &str) -> Vec<&'a str> {
    let found: Vec<&str> = csp
        .split(';')
        .map(str::trim)
        .filter(|d| d.split_whitespace().next() == Some(name))
        .collect();
    assert_eq!(found.len(), 1, "one {name} in {csp}");
    found[0].split_whitespace().skip(1).collect()
}

fn api_host(html: &str) -> String {
    let at = html
        .find("name=\"helmsman-accounts\"")
        .expect("the helmsman-accounts meta tag");
    let tag = &html[html[..at].rfind('<').unwrap()..at + html[at..].find('>').unwrap()];
    attr(tag, "content").pop().expect("its content")
}

#[test]
fn the_csp_runs_no_inline_or_evaluated_code() {
    let html = page();
    let p = csp(&html);
    assert!(!p.contains("unsafe-inline") && !p.contains("unsafe-eval"), "{p}");
    for must in [
        "default-src 'self'",
        "base-uri 'none'",
        "form-action 'none'",
        "object-src 'none'",
    ] {
        assert!(p.contains(must), "CSP lacks {must}: {p}");
    }
    let scripts = directive(&p, "script-src");
    assert_eq!(scripts[0], "'self'", "{p}");
    for s in &scripts[1..] {
        assert!(
            s.starts_with("'sha256-") && s.ends_with('\''),
            "script-src names {s}, which is not a hash: {p}"
        );
    }
    // as many inline scripts as hashes: nothing runs that the policy does not name
    let inline = html.matches("<script>").count();
    assert_eq!(
        inline,
        scripts.len() - 1,
        "inline scripts and their hashes differ: {p}"
    );
    // every external script is the page's own
    for part in html.split("<script").skip(1) {
        let tag = &part[..part.find('>').unwrap()];
        for src in attr(&format!(" {tag}"), "src") {
            assert!(
                !src.contains("://") && !src.starts_with("//"),
                "a script from elsewhere: {src}"
            );
        }
    }
    assert!(!html.contains("javascript:"), "a javascript: URL in the page");
    assert!(
        !html.contains(" onclick=") && !html.contains(" onload=") && !html.contains(" onerror="),
        "an inline handler"
    );
}

#[test]
fn the_csp_connects_to_the_one_api_host_the_page_names() {
    let html = page();
    let host = api_host(&html);
    assert!(
        host.starts_with("https://")
            && host[8..]
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-'),
        "the meta tag names {host}, which is not https://host"
    );
    let p = csp(&html);
    let sources = directive(&p, "connect-src");
    let others: Vec<&&str> = sources
        .iter()
        .filter(|s| **s != "'self'" && **s != host)
        .collect();
    // the one exception is the page's development override (?accounts=,
    // honoured on a localhost page only), which needs a loopback origin
    for o in &others {
        assert!(
            matches!(**o, "http://127.0.0.1:*" | "http://localhost:*"),
            "connect-src names {o}: {p}"
        );
    }
    assert!(
        sources.contains(&"'self'") && sources.contains(&host.as_str()),
        "{p}"
    );
    for s in &sources {
        assert!(
            *s != "*" && *s != "https:" && *s != "http:" && !s.contains("*."),
            "{p}"
        );
    }
    // the host is one the page's other content never names a second time
    assert_eq!(
        html.matches(&host).count(),
        2,
        "the host appears in the meta tag and the CSP, and nowhere else"
    );
}

// ---- the script builds no markup from text

/// Whether `word` occurs in `js` as a call or an assignment target, not
/// inside a longer name and not as the property of something that is not
/// the global object.
fn uses(js: &str, word: &str, call: bool) -> Vec<usize> {
    let b = js.as_bytes();
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'$';
    js.match_indices(word)
        .filter(|(at, _)| {
            let end = at + word.len();
            let before_ok = *at == 0 || !ident(b[at - 1]);
            let after_ok = end >= b.len() || !ident(b[end]);
            if !(before_ok || *at > 0 && b[at - 1] == b'.') {
                return false;
            }
            if !after_ok {
                return false;
            }
            let rest = js[end..].trim_start();
            let dotted = *at > 0 && b[at - 1] == b'.';
            if call {
                let global = ["window.", "globalThis.", "self.", "top.", "parent.", "document."]
                    .iter()
                    .any(|g| js[..*at].ends_with(g));
                rest.starts_with('(') && (!dotted || global)
            } else {
                true
            }
        })
        .map(|(at, _)| at)
        .collect()
}

#[test]
fn the_script_never_turns_text_into_markup_or_code() {
    let js = script();
    // comments and string contents are not code: blank them before looking
    let code = blank_strings_and_comments(&js);
    let mut bad = Vec::new();
    for w in [
        "innerHTML",
        "outerHTML",
        "insertAdjacentHTML",
        "srcdoc",
        "createContextualFragment",
    ] {
        for at in uses(&code, w, false) {
            bad.push(format!("{w} at byte {at}"));
        }
    }
    for w in ["eval", "alert", "confirm", "prompt", "Function"] {
        for at in uses(&code, w, true) {
            bad.push(format!("{w}( at byte {at}"));
        }
    }
    for w in ["document.write", "document.writeln"] {
        for at in code.match_indices(w).map(|(a, _)| a) {
            bad.push(format!("{w} at byte {at}"));
        }
    }
    for w in [
        "new Function",
        "setTimeout(\"",
        "setTimeout('",
        "setInterval(\"",
        "setInterval('",
    ] {
        if js.contains(w) {
            bad.push(w.to_string());
        }
    }
    assert!(
        bad.is_empty(),
        "account.js builds markup or code from text: {bad:?}"
    );
    assert!(!js.contains("javascript:"), "a javascript: URL");
}

/// `js` with comments and the insides of string literals replaced by spaces.
fn blank_strings_and_comments(js: &str) -> String {
    let b = js.as_bytes();
    let mut out = b.to_vec();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    out[i] = b' ';
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                    out[i] = b' ';
                    i += 1;
                }
                i += 2;
            }
            q @ (b'\'' | b'"' | b'`') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    if b[i] == b'\\' {
                        out[i] = b' ';
                        i += 1;
                    }
                    if i < b.len() && b[i] != b'\n' {
                        out[i] = b' ';
                    }
                    i += 1;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[test]
fn the_markup_check_catches_what_it_is_for() {
    for (src, hit) in [
        ("el.innerHTML = x;", true),
        ("el.outerHTML = x", true),
        ("el.insertAdjacentHTML('beforeend', x)", true),
        ("eval(x)", true),
        ("window.eval(x)", true),
        ("alert('x')", true),
        ("window.confirm('x')", true),
        ("prompt(x)", true),
        ("document.write(x)", true),
        ("new Function('a')", true),
        ("el.textContent = x;", false),
        ("// el.innerHTML = x", false),
        ("const s = 'innerHTML eval(x)';", false),
        ("ui.confirm(x)", false),
        ("function confirmAll() {}", false),
        ("el.setAttribute('aria-label', x)", false),
    ] {
        let code = blank_strings_and_comments(src);
        let found = ["innerHTML", "outerHTML", "insertAdjacentHTML"]
            .iter()
            .any(|w| !uses(&code, w, false).is_empty())
            || ["eval", "alert", "confirm", "prompt", "Function"]
                .iter()
                .any(|w| !uses(&code, w, true).is_empty())
            || code.contains("document.write")
            || src.contains("new Function");
        assert_eq!(found, hit, "{src}");
    }
}

// ---- scripts/account-page.sh

const SH: &str = "scripts/account-page.sh";

/// The committed page as a deployed copy has it: the development loopback
/// hosts are not in its connect-src.
fn deployed(committed: &str) -> String {
    committed
        .replace(" http://127.0.0.1:*", "")
        .replace(" http://localhost:*", "")
        // and the committed page's noindex line, which the script takes out
        .replace("<meta name=\"robots\" content=\"noindex\">\n", "")
}
const PROD: &str = "https://api.helmsman.advin.io";

/// A copy of the committed page in a docs directory of its own.
fn staged(tag: &str) -> (PathBuf, PathBuf) {
    let dir = root()
        .join("target/account-page-tests")
        .join(format!("{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("account")).unwrap();
    let file = dir.join("account/index.html");
    std::fs::copy(docs().join("account/index.html"), &file).unwrap();
    std::fs::copy(docs().join("site.js"), dir.join("site.js")).unwrap();
    (dir, file)
}

fn run_sh(args: &[&str]) -> (bool, String) {
    let out = Command::new("bash")
        .arg(root().join(SH))
        .args(args)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), text)
}

#[test]
fn the_script_rewrites_both_places_and_nothing_else() {
    let (dir, file) = staged("rewrite");
    let before = read(&file);
    let (ok, said) = run_sh(&[dir.to_str().unwrap(), "https://api.staging.example.com"]);
    assert!(ok, "{said}");
    let after = read(&file);
    assert_eq!(api_host(&after), "https://api.staging.example.com");
    assert!(directive(&csp(&after), "connect-src").contains(&"https://api.staging.example.com"));
    assert!(!after.contains(PROD), "the old host is left somewhere");
    // a deployed copy has no loopback host to connect to, and nothing else changed
    assert_eq!(
        directive(&csp(&after), "connect-src"),
        ["'self'", "https://api.staging.example.com"],
        "{}",
        csp(&after)
    );
    assert!(!after.contains("127.0.0.1") && !after.contains("localhost"));
    assert_eq!(
        after.replace("https://api.staging.example.com", PROD),
        deployed(&before),
        "something else changed"
    );
    // the rewritten page still passes the rules above
    assert!(!csp(&after).contains("unsafe-"));
    // and the switch in site.js is on, with nothing else in it changed
    let js_before = read(&docs().join("site.js"));
    let js_after = read(&dir.join("site.js"));
    assert!(js_after.lines().any(|l| l == "window.HELMSMAN_ACCOUNTS = true;"));
    assert!(!js_after.lines().any(|l| l == "window.HELMSMAN_ACCOUNTS = false;"));
    assert_eq!(
        js_after.replace(
            "window.HELMSMAN_ACCOUNTS = true;",
            "window.HELMSMAN_ACCOUNTS = false;"
        ),
        js_before,
        "something else in site.js changed"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_script_is_idempotent_and_every_run_ends_at_the_committed_page_without_loopback() {
    let (dir, file) = staged("round");
    let committed = std::fs::read(docs().join("account/index.html")).unwrap();
    let d = dir.to_str().unwrap();
    assert!(run_sh(&[d, "https://a.example:8443"]).0);
    let once = std::fs::read(&file).unwrap();
    let js_once = std::fs::read(dir.join("site.js")).unwrap();
    assert!(run_sh(&[d, "https://a.example:8443"]).0);
    assert_eq!(
        std::fs::read(dir.join("site.js")).unwrap(),
        js_once,
        "a second run changed site.js"
    );
    assert_eq!(
        std::fs::read(&file).unwrap(),
        once,
        "a second run with the same URL changed the file"
    );
    assert!(
        run_sh(&[d, "https://b.example"]).0,
        "a second host after the first"
    );
    assert!(
        run_sh(&[d, "https://b.example/"]).0,
        "a trailing slash is the same host"
    );
    assert!(run_sh(&[d, PROD]).0);
    // the loopback hosts are not put back, so the way home is the committed
    // page without them, byte for byte
    assert_eq!(
        read(&file),
        deployed(&String::from_utf8(committed).unwrap()),
        "back at the first host, the file is not the committed page less its loopback hosts"
    );
    // a run on a copy that has been through it already still works
    let again = std::fs::read(&file).unwrap();
    assert!(run_sh(&[d, PROD]).0);
    assert_eq!(std::fs::read(&file).unwrap(), again);
    assert_eq!(
        std::fs::read(dir.join("site.js")).unwrap(),
        js_once,
        "site.js drifted over many runs"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_script_refuses_what_is_not_a_bare_https_host_and_leaves_the_file_alone() {
    let (dir, file) = staged("refuse");
    let committed = std::fs::read(&file).unwrap();
    let d = dir.to_str().unwrap();
    for bad in [
        "http://api.example.com",
        "http://127.0.0.1:8788",
        "https://api.example.com/accounts/v1",
        "https://api.example.com/x",
        "https://api.example.com?x=1",
        "https://api.example.com#x",
        "https://user@api.example.com",
        "https://api.example.com:port",
        "https://",
        "api.example.com",
        "ftp://api.example.com",
        "https://api example.com",
        "https://a&b.example",
        "https://a|b.example",
        "https://a\\1.example",
        "https://api.example.com'; connect-src *; '",
        "https://*.example.com",
        "",
    ] {
        let (ok, said) = run_sh(&[d, bad]);
        assert!(!ok, "{bad:?} was accepted: {said}");
        assert!(!said.trim().is_empty(), "{bad:?} was refused without a word");
        assert_eq!(
            std::fs::read(&file).unwrap(),
            committed,
            "{bad:?} changed the file"
        );
        assert_eq!(
            read(&dir.join("site.js")),
            read(&docs().join("site.js")),
            "{bad:?} changed site.js"
        );
    }
    // wrong argument counts
    assert!(!run_sh(&[]).0);
    assert!(!run_sh(&[d]).0);
    assert!(!run_sh(&[d, "https://a.example", "extra"]).0);
    assert_eq!(std::fs::read(&file).unwrap(), committed);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_script_stops_when_a_replacement_target_is_missing() {
    for (tag, from, to) in [
        (
            "nometa",
            "<meta name=\"helmsman-accounts\"".to_string(),
            "<meta name=\"helmsman-other\"",
        ),
        (
            "nocsp",
            format!("connect-src 'self' {PROD} "),
            "connect-src 'self' https://other.example ",
        ),
        (
            "nocsphost",
            format!("connect-src 'self' {PROD} "),
            "connect-src 'self' ",
        ),
    ] {
        let (dir, file) = staged(tag);
        let broken = read(&file).replace(&from, to);
        assert_ne!(broken, read(&file), "{tag}: the fixture did not change");
        std::fs::write(&file, &broken).unwrap();
        let (ok, said) = run_sh(&[dir.to_str().unwrap(), "https://new.example.com"]);
        assert!(!ok, "{tag}: the script said it worked: {said}");
        assert!(!said.trim().is_empty(), "{tag}: no word of why");
        assert_eq!(read(&file), broken, "{tag}: the file was touched");
        assert_eq!(
            read(&dir.join("site.js")),
            read(&docs().join("site.js")),
            "{tag}: site.js was touched"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
    // site.js without the switch line, or missing: the script fails and
    // neither file changes
    for (tag, js) in [
        ("nosw", Some("// no switch here\n")),
        ("sw-on", Some("window.HELMSMAN_ACCOUNTS = maybe;\n")),
        ("nojs", None),
    ] {
        let (dir, file) = staged(tag);
        let page_before = read(&file);
        match js {
            Some(t) => std::fs::write(dir.join("site.js"), t).unwrap(),
            None => std::fs::remove_file(dir.join("site.js")).unwrap(),
        }
        let (ok, said) = run_sh(&[dir.to_str().unwrap(), "https://new.example.com"]);
        assert!(!ok, "{tag}: the script said it worked: {said}");
        assert!(!said.trim().is_empty(), "{tag}: no word of why");
        assert_eq!(read(&file), page_before, "{tag}: the page was touched");
        if let Some(t) = js {
            assert_eq!(read(&dir.join("site.js")), t, "{tag}: site.js was touched");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
    // no page at all
    let dir = root()
        .join("target/account-page-tests")
        .join(format!("nopage-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (ok, said) = run_sh(&[dir.to_str().unwrap(), "https://new.example.com"]);
    assert!(!ok && !said.trim().is_empty(), "{said}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_script_leaves_no_temporary_file_behind() {
    let tmp = root().join("target/account-page-tests/tmpdir");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let (dir, _) = staged("tmp");
    let go = |url: &str| {
        Command::new("bash")
            .arg(root().join(SH))
            .args([dir.to_str().unwrap(), url])
            .env("TMPDIR", &tmp)
            .output()
            .unwrap()
    };
    assert!(go("https://x.example").status.success());
    assert!(!go("http://x.example").status.success());
    let left: Vec<_> = std::fs::read_dir(&tmp)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert!(left.is_empty(), "left behind: {left:?}");
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(tmp);
}

#[test]
fn the_script_refuses_a_url_that_is_not_one_whole_https_host_string() {
    let (dir, file) = staged("whole");
    let page_before = std::fs::read(&file).unwrap();
    let js_before = std::fs::read(dir.join("site.js")).unwrap();
    let d = dir.to_str().unwrap();
    for bad in [
        "https://a.example\nx",
        "https://a.example\nhttps://b.example",
        "https://a.example\n",
        "x\nhttps://a.example",
        "https://a.example ",
        " https://a.example",
        "https://a.example\t",
        "https://a.example/path",
        "https://-a.example",
        "https://a.example-",
        "https://.a.example",
        "https://a.example.",
        "https://a.example:80:80",
        "https://a.example:",
    ] {
        let (ok, said) = run_sh(&[d, bad]);
        assert!(!ok, "{bad:?} was accepted: {said}");
        assert!(!said.trim().is_empty(), "{bad:?} was refused without a word");
        assert_eq!(
            std::fs::read(&file).unwrap(),
            page_before,
            "{bad:?} changed the page"
        );
        assert_eq!(
            std::fs::read(dir.join("site.js")).unwrap(),
            js_before,
            "{bad:?} changed site.js"
        );
    }
    // a good one still works afterwards, with a port
    assert!(run_sh(&[d, "https://ok-host.example:8443"]).0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_committed_page_is_noindex_and_a_copy_switched_on_is_not() {
    let noindex = "<meta name=\"robots\" content=\"noindex\">";
    let committed = page();
    assert_eq!(
        committed.matches(noindex).count(),
        1,
        "the committed account page must carry the noindex meta tag once"
    );
    let (dir, file) = staged("noindex");
    let d = dir.to_str().unwrap();
    assert!(run_sh(&[d, PROD]).0);
    let once = std::fs::read(&file).unwrap();
    assert!(
        !read(&file).contains("noindex") && !read(&file).contains("name=\"robots\""),
        "a switched-on copy still says noindex"
    );
    assert!(run_sh(&[d, PROD]).0);
    assert_eq!(
        std::fs::read(&file).unwrap(),
        once,
        "a second run changed the bytes"
    );
    assert!(run_sh(&[d, "https://b.example"]).0);
    assert!(
        !read(&file).contains("noindex"),
        "a run to another host brought it back"
    );
    assert!(run_sh(&[d, PROD]).0);
    assert_eq!(
        std::fs::read(&file).unwrap(),
        once,
        "back at the first host the bytes are not stable"
    );
    let _ = std::fs::remove_dir_all(dir);
}
