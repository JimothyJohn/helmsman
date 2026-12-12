//! The playground build eval's runner (evals/playground-build/README.md):
//! every case under `evals/playground-build/cases/` put to the page's own
//! instruction loop (`crate::instruct`, `crate::verify`) against the model
//! the page asks (`crate::claude`: the prompt, the model id and the
//! request all come from there, so an edit to `claude::SYSTEM` is what it
//! measures), and graded on five yes/no measures. The cases' hidden
//! requirement tests run in-process, with the engine `helmsman-plc test`
//! uses (`helmsman_iec::spec`), on the file the answer lands as.
//!
//! Ignored, because it spends tokens. The key is read from the
//! environment and goes nowhere else than the request's `x-api-key`
//! header: no log, row, trace or error line carries it.
//!
//! ```text
//! ANTHROPIC_API_KEY=... cargo test -p helmsman-canvas playground_eval -- --ignored --nocapture
//! ```
//!
//! Environment (all optional):
//! - `HELMSMAN_EVAL_ANSWERS`: `live` (the default of the ignored test),
//!   `reference` (each case's `reference/main.st` as the answer, with the
//!   case's hidden tests as the scenarios the page asks of an answer; no
//!   network) or `empty` (an empty answer; no network).
//! - `HELMSMAN_EVAL_OUT`: the flow directory, default
//!   `<repo>/.claude/hillclimb/playground-build`.
//! - `HELMSMAN_EVAL_VARIANT`: `baseline` (default) or `v<N>`; rows go
//!   to `<out>/<variant>/`.
//! - `HELMSMAN_EVAL_REPS` (default 1), `HELMSMAN_EVAL_ONLY` (comma-separated
//!   case ids), `HELMSMAN_EVAL_JOBS` (worker threads, default 4),
//!   `HELMSMAN_EVAL_TIMEOUT_S` (the wall-clock ceiling of one case, retries
//!   and backoff included, default 300).
//!
//! Output, under `<out>/<variant>/`: `results.jsonl` (one row per
//! (case, rep) that got a scorable answer, written as it finishes; a pair
//! already there is skipped on a rerun), `traces/<id>_rep<k>.json` (the
//! turns), `errors.jsonl` (one line per attempt that failed before a
//! scorable answer: never a row in `results.jsonl`, so a rerun tries it
//! again); and `<out>/_state.json` (the metrics, when absent). `rep` counts
//! from 0.
//!
//! The metrics, all 0 or 1 and all on every row, in this order:
//! - `correct`: the first answer is of the expected kind and, for code,
//!   the page accepts it (its check is green and nothing is asked again)
//!   and every hidden test of the case passes on the file it lands as.
//! - `correct_after_retries`: the same after the page's retries
//!   (`verify::RETRIES`), judged on the last answer.
//! - `page_green`: the page accepts the first answer. A reply with no code
//!   has nothing to refuse, so it counts.
//! - `hidden_pass`: the hidden tests pass on the first answer's program,
//!   whatever the page said. A case with no hidden test has none to run:
//!   there it equals `kind_right`.
//! - `kind_right`: the first answer is the kind the case expects. Code for
//!   `code`; no code and the `Offer: rename <old> <new>` line for `rename`;
//!   no code for `no_code` and `question`; for `any` either a program the
//!   page accepts or no code. A reply with no words at all is no reply, so
//!   it is never the right kind of a no-code answer.
//!
//! A big ask (`steps::big_ask`) is planned in steps first, as the page
//! does it; the first answer graded is then the first one with code in it,
//! and the row says `meta.planned`. The oracle (`reference`) adds the
//! lint pragma the page itself names to a reference line the page's linter
//! blocks (an output written in two places, a timer in a CASE), and
//! nothing else of the reference.
//!
//! A first answer that ran out of room is `status: truncated` and still
//! graded; a refusal is graded too (`meta.fail: refusal`). A transport
//! error that outlasts the retries, the ceiling and a served model that is
//! not the page's are errors, not scores.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use helmsman_agent::http::{Error as HttpError, Request, Timeouts, Url, send};
use helmsman_iec::spec::{self, Settings};
use serde_json::{Value as Json, json};

use crate::claude::{self, Chat, Incoming, Phase, Route};
use crate::instruct::{Apply, Ask, Env, Instruct, Step};
use crate::offers::{self, What};
use crate::playground::SIZES;
use crate::scope::{self, Files, Scope};
use crate::verify;

/// The metrics, in the order the report reads them: the first is the
/// headline. Labels stay within 14 characters.
const METRICS: [(&str, &str); 5] = [
    ("correct", "Correct"),
    ("correct_after_retries", "Correct, retry"),
    ("page_green", "Page green"),
    ("hidden_pass", "Hidden pass"),
    ("kind_right", "Right kind"),
];

/// Tries of one request: the first and the retries on a 429, a 529, a 5xx,
/// a dropped connection or an answer that broke off.
const MAX_TRIES: u32 = 5;
/// Requests of one case, retries of the page and the steps of a plan
/// together: a loop that goes past is a bug, not a slow case.
const MAX_REQUESTS: usize = 24;
/// The longest a response body may be.
const MAX_BODY: usize = 16 << 20;

// ---- the cases ------------------------------------------------------------

/// What kind of answer is right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Expect {
    Code,
    Rename,
    NoCode,
    Question,
    Any,
}

impl Expect {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "code" => Self::Code,
            "rename" => Self::Rename,
            "no_code" => Self::NoCode,
            "question" => Self::Question,
            "any" => Self::Any,
            _ => return None,
        })
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Code => "code",
            Self::Rename => "rename",
            Self::NoCode => "no_code",
            Self::Question => "question",
            Self::Any => "any",
        }
    }
}

/// One case folder, as `check.py` reads it.
#[derive(Clone, Debug)]
struct Case {
    id: String,
    instruction: String,
    tags: Vec<String>,
    expect: Expect,
    scope: Scope,
    earlier: Vec<String>,
    rename: Option<(String, String)>,
    /// Requirement tests (stems, `test_x`) the project holds that the
    /// instruction ends: the hidden run leaves them out.
    replaces: Vec<String>,
    unchanged: bool,
    /// The project as the engineer has it: `main.st` and its tests.
    start: Files,
    hidden: Files,
    reference: Option<String>,
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn cases_dir() -> PathBuf {
    repo_root().join("evals/playground-build/cases")
}

fn st_files(dir: &Path) -> Result<Files, String> {
    let mut out = Files::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(out);
    };
    for e in entries {
        let p = e.map_err(|e| format!("{}: {e}", dir.display()))?.path();
        if p.extension().is_some_and(|x| x == "st") && p.is_file() {
            let name = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default()
                .to_string();
            let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            out.insert(name, text);
        }
    }
    Ok(out)
}

fn load_case(dir: &Path) -> Result<Case, String> {
    let at = |m: &str| format!("{}: {m}", dir.display());
    let raw = std::fs::read_to_string(dir.join("case.json")).map_err(|e| at(&e.to_string()))?;
    let j: Json = serde_json::from_str(&raw).map_err(|e| at(&e.to_string()))?;
    let id = j["id"].as_str().ok_or_else(|| at("no id"))?.to_string();
    if id.is_empty()
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(at("the id is not a plain file name"));
    }
    let strings = |v: &Json| -> Vec<String> {
        v.as_array()
            .map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect())
            .unwrap_or_default()
    };
    let expect = j["expect"]
        .as_str()
        .and_then(Expect::parse)
        .ok_or_else(|| at("expect is not one of code, rename, no_code, question, any"))?;
    let s = &j["scope"];
    let file = || {
        s["file"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| at("scope has no file"))
    };
    let line = |k: &str| {
        s[k].as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| at("scope has no from/to"))
    };
    let scope = match s["kind"].as_str() {
        Some("new") => Scope::NewProject,
        Some("file") => Scope::File(file()?),
        Some("lines") => Scope::Lines {
            file: file()?,
            from: line("from")?,
            to: line("to")?,
        },
        _ => return Err(at("scope.kind is not new, file or lines")),
    };
    let rename = match (j["rename"]["old"].as_str(), j["rename"]["new"].as_str()) {
        (Some(o), Some(n)) => Some((o.to_string(), n.to_string())),
        _ => None,
    };
    if expect == Expect::Rename && rename.is_none() {
        return Err(at("expect rename needs rename.old and rename.new"));
    }
    Ok(Case {
        id,
        instruction: j["instruction"]
            .as_str()
            .ok_or_else(|| at("no instruction"))?
            .to_string(),
        tags: strings(&j["tags"]),
        expect,
        scope,
        earlier: strings(&j["earlier"]),
        rename,
        replaces: strings(&j["replaces"]),
        unchanged: j["hidden_passes_on_start"].as_bool().unwrap_or(false),
        start: st_files(&dir.join("start"))?,
        hidden: st_files(&dir.join("hidden"))?,
        reference: std::fs::read_to_string(dir.join("reference/main.st")).ok(),
    })
}

/// Every case, by id, or only those of `only` (an unknown id is an error).
fn load_cases(only: &[String]) -> Result<Vec<Case>, String> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(cases_dir())
        .map_err(|e| format!("{}: {e}", cases_dir().display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.join("case.json").is_file())
        .collect();
    dirs.sort();
    let mut cases = Vec::new();
    for d in dirs {
        let c = load_case(&d)?;
        if only.is_empty() || only.contains(&c.id) {
            cases.push(c);
        }
    }
    if let Some(missing) = only.iter().find(|o| !cases.iter().any(|c| &c.id == *o)) {
        return Err(format!("HELMSMAN_EVAL_ONLY: no case {missing:?}"));
    }
    Ok(cases)
}

// ---- configuration --------------------------------------------------------

/// Where answers come from.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Answers {
    /// The model, over the network.
    Live,
    /// The case's reference, shaped as the page asks an answer to be.
    Reference,
    /// Nothing at all.
    Empty,
    /// This text, for every request (a test's own answer).
    Fixed(String),
    /// A transport that fails every time (a test of the error path).
    Broken,
}

struct Config {
    answers: Answers,
    /// The flow directory: `_state.json` here, the variant's folder below.
    out: PathBuf,
    variant: String,
    reps: u32,
    only: Vec<String>,
    jobs: usize,
    timeout: Duration,
    /// Held for the request header and nowhere else. No `Debug`.
    key: String,
    /// One line per finished case on stdout.
    chatty: bool,
}

fn var(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn number<T: std::str::FromStr>(name: &str, default: T) -> T {
    var(name).map_or(default, |v| {
        v.parse()
            .unwrap_or_else(|_| panic!("{name}: {v:?} is not a number"))
    })
}

/// `baseline` or `v<N>`: the only folders the report reads.
fn variant_ok(v: &str) -> bool {
    v == "baseline"
        || v.strip_prefix('v')
            .is_some_and(|n| !n.is_empty() && !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit()))
}

impl Config {
    fn from_env() -> Self {
        let answers = match var("HELMSMAN_EVAL_ANSWERS").as_deref() {
            None | Some("live") => Answers::Live,
            Some("reference") => Answers::Reference,
            Some("empty") => Answers::Empty,
            Some(other) => panic!("HELMSMAN_EVAL_ANSWERS: {other:?} is not live, reference or empty"),
        };
        let key = if answers == Answers::Live {
            var("ANTHROPIC_API_KEY").expect("ANTHROPIC_API_KEY: needed for live answers")
        } else {
            "offline-no-key".to_string()
        };
        let variant = var("HELMSMAN_EVAL_VARIANT").unwrap_or_else(|| "baseline".into());
        assert!(
            variant_ok(&variant),
            "HELMSMAN_EVAL_VARIANT: {variant:?} is not baseline or v<N>"
        );
        let reps: u32 = number("HELMSMAN_EVAL_REPS", 1);
        assert!(reps >= 1, "HELMSMAN_EVAL_REPS: at least 1");
        Self {
            answers,
            out: var("HELMSMAN_EVAL_OUT").map_or_else(
                || repo_root().join(".claude/hillclimb/playground-build"),
                PathBuf::from,
            ),
            variant,
            reps,
            only: var("HELMSMAN_EVAL_ONLY")
                .map(|s| {
                    s.split(',')
                        .map(|p| p.trim().to_string())
                        .filter(|p| !p.is_empty())
                        .collect()
                })
                .unwrap_or_default(),
            jobs: number("HELMSMAN_EVAL_JOBS", 4usize).max(1),
            timeout: Duration::from_secs(number("HELMSMAN_EVAL_TIMEOUT_S", 300)),
            key,
            chatty: true,
        }
    }

    fn variant_dir(&self) -> PathBuf {
        self.out.join(&self.variant)
    }
}

// ---- what a failed attempt carries ------------------------------------------

/// Tokens, summed over every request of a case.
#[derive(Clone, Copy, Default)]
struct Usage {
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
}

impl Usage {
    fn add(&mut self, o: Self) {
        self.input += o.input;
        self.output += o.output;
        self.cache_read += o.cache_read;
        self.cache_write += o.cache_write;
    }

    fn json(self) -> Json {
        json!({
            "input_tokens": self.input,
            "output_tokens": self.output,
            "cache_read_input_tokens": self.cache_read,
            "cache_creation_input_tokens": self.cache_write,
        })
    }
}

/// The usage a streamed body reports: `message_start` carries the input
/// side, `message_delta` the output so far; a later figure replaces an
/// earlier one of the same field.
fn usage_of(sse: &str) -> Usage {
    let mut u = Usage::default();
    for d in sse.lines().filter_map(|l| l.strip_prefix("data:")) {
        let Ok(v) = serde_json::from_str::<Json>(d.trim()) else {
            continue;
        };
        for o in [&v["message"]["usage"], &v["usage"]] {
            let get = |k: &str| o[k].as_u64();
            if let Some(n) = get("input_tokens") {
                u.input = n;
            }
            if let Some(n) = get("output_tokens") {
                u.output = n;
            }
            if let Some(n) = get("cache_read_input_tokens") {
                u.cache_read = n;
            }
            if let Some(n) = get("cache_creation_input_tokens") {
                u.cache_write = n;
            }
        }
    }
    u
}

/// What a case has used so far, which a failure carries too: spend that
/// did not score is still spend.
#[derive(Default)]
struct Tally {
    usage: Usage,
    /// Requests that got an answer (a retry of the same request is not one).
    requests: u32,
    /// HTTP-level retries.
    retries: u32,
    model: Option<String>,
}

/// An attempt that failed before a scorable answer.
struct Failure {
    /// `timeout`, `http_<status>`, `transport`, `stream`,
    /// `serving_substitution` or `harness`.
    class: String,
    detail: String,
}

fn fail(class: impl Into<String>, detail: impl Into<String>) -> Failure {
    Failure {
        class: class.into(),
        detail: detail.into(),
    }
}

/// `s` cut to `n` characters, on one line.
fn clip(s: &str, n: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= n {
        flat
    } else {
        format!("{}...", flat.chars().take(n).collect::<String>())
    }
}

/// Whether `served` is `asked` or its alias resolved to a snapshot
/// (`-20261001` or `-2026-10-01` after it): anything else is another model.
fn served_model_ok(asked: &str, served: &str) -> bool {
    served == asked
        || served.strip_prefix(asked).is_some_and(|rest| {
            rest.strip_prefix(['-', '@']).is_some_and(|d| {
                let digits: Vec<&str> = d.split('-').collect();
                matches!(digits.as_slice(), [y] if y.len() == 8 && y.bytes().all(|b| b.is_ascii_digit()))
                    || matches!(digits.as_slice(), [y, m, dd]
                        if y.len() == 4 && m.len() == 2 && dd.len() == 2
                            && digits.iter().all(|p| p.bytes().all(|b| b.is_ascii_digit())))
            })
        })
}

/// The wait before retry number `attempt` (from 0): a second doubled each
/// time, capped at a minute, spread by `jitter` (0 to 1) over half to one
/// and a half times that.
fn backoff(attempt: u32, jitter: f64) -> Duration {
    let base = (1u64 << attempt.min(6)).min(60);
    Duration::from_secs_f64(base as f64 * (0.5 + jitter.clamp(0.0, 1.0)))
}

fn jitter() -> f64 {
    static N: AtomicUsize = AtomicUsize::new(0);
    let mut h = RandomState::new().build_hasher();
    h.write_usize(N.fetch_add(1, Ordering::Relaxed));
    (h.finish() % 1000) as f64 / 1000.0
}

// ---- the answers ------------------------------------------------------------

/// The answer `case` gets in an offline mode.
fn offline_answer(answers: &Answers, case: &Case) -> String {
    match answers {
        Answers::Fixed(t) => t.clone(),
        Answers::Reference => reference_answer(case),
        _ => String::new(),
    }
}

/// The answer for `code` as the case's file: the Why line, the file in
/// one block, and the hidden tests as scenarios (one of them takes the
/// place of a test the instruction ends, when the case says so).
fn code_answer(case: &Case, code: &str) -> String {
    let mut s = String::from("Why: the change does what was asked.\n");
    if case.unchanged {
        s.push_str("Unchanged behaviour: the program does what it did before.\n");
    }
    let _ = write!(s, "```st\n{code}\n```\n");
    let mut replaces = case.replaces.iter();
    for text in case.hidden.values() {
        let info = replaces
            .next()
            .map_or_else(String::new, |r| format!(" replaces {r}"));
        let _ = write!(s, "```st scenario{info}\n{}\n```\n", text.trim_end());
    }
    assert!(
        replaces.next().is_none(),
        "{}: more replaced tests than hidden tests",
        case.id
    );
    s
}

/// The lint rules (id, line of the code, from 1) that the page's refusals
/// name: "Lint PLCOPEN-CP12 at the code:21: ...".
fn pragmas_for(failures: &[String]) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for f in failures {
        let Some(rest) = f.strip_prefix("Lint ") else {
            continue;
        };
        let (id, rest) = rest.split_once(' ').unwrap_or_default();
        let Some(n) = rest
            .strip_prefix("at the code:")
            .and_then(|r| r.split(':').next())
            .and_then(|n| n.trim().parse::<usize>().ok())
            .filter(|n| *n >= 1)
        else {
            continue;
        };
        if !out.iter().any(|(i, l)| i == id && *l == n) {
            out.push((id.to_string(), n));
        }
    }
    out
}

/// The case's reference as an answer the page takes: the Why line, the
/// whole file in one block, and the hidden tests as the scenarios the page
/// asks of every answer (one of them takes the place of a test the
/// instruction ends, when the case says so). The other kinds get the reply
/// a good answer makes.
fn reference_answer(case: &Case) -> String {
    match case.expect {
        Expect::Code => {
            let mut code = case
                .reference
                .as_deref()
                .unwrap_or_default()
                .trim_end()
                .to_string();
            // The page also refuses code its linter objects to, which the
            // box's test runner does not look at: a reference that writes
            // an output in two places is one. The page's own remedy is a
            // pragma on the line with the reason, so the oracle adds just
            // the ones the page names and nothing else of the reference
            // changes (`pragmas_for` is the loop, bounded).
            for _ in 0..8 {
                let answer = code_answer(case, &code);
                let check = verify::check(&case.scope, &case.start, &answer, Settings::new(SIZES));
                let found = pragmas_for(&check.failures);
                if found.is_empty() {
                    return answer;
                }
                let mut lines: Vec<String> = code.lines().map(str::to_string).collect();
                for (id, n) in found {
                    if let Some(l) = lines.get_mut(n - 1) {
                        let _ = write!(l, " {{lint: off {id} \"the reference does this on purpose\"}}");
                    }
                }
                code = lines.join("\n");
            }
            code_answer(case, &code)
        }
        Expect::Rename => {
            let (old, new) = case.rename.clone().unwrap_or_default();
            format!("The name is also used in files this change may not touch.\nOffer: rename {old} {new}\n")
        }
        Expect::NoCode => "This is an on/off output, so that is not something the program can do.".into(),
        Expect::Question | Expect::Any => "Which input starts it, and which output should it drive?".into(),
    }
}

/// An SSE body that says `text`, as the API would stream it.
fn sse_of(text: &str) -> String {
    let ev = |name: &str, data: &Json| format!("event: {name}\ndata: {data}\n\n");
    [
        ev(
            "message_start",
            &json!({"type": "message_start", "message": {"model": claude::MODEL,
                "usage": {"input_tokens": 0, "output_tokens": 0}}}),
        ),
        ev(
            "content_block_start",
            &json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
        ),
        ev(
            "content_block_delta",
            &json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": text}}),
        ),
        ev("content_block_stop", &json!({"type": "content_block_stop", "index": 0})),
        ev(
            "message_delta",
            &json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 0}}),
        ),
        ev("message_stop", &json!({"type": "message_stop"})),
    ]
    .concat()
}

/// One try of a request over the network.
enum Posted {
    /// A 200 and its whole body.
    Body(String),
    /// Worth another try, after the wait the service asked for if it did.
    Again {
        class: String,
        detail: String,
        wait: Option<Duration>,
    },
    Failed(Failure),
}

/// The error a response body names, for a failure's detail. Nothing else
/// of the body.
fn api_error(body: &str) -> String {
    let v: Json = serde_json::from_str(body).unwrap_or(Json::Null);
    let kind = v["error"]["type"].as_str().unwrap_or("no error type");
    let msg = v["error"]["message"].as_str().unwrap_or_default();
    clip(&format!("{kind}: {msg}"), 200)
}

fn post(req: &claude::Request, deadline: Instant) -> Posted {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Posted::Failed(fail(
            "timeout",
            "the case's wall-clock ceiling passed before the request went",
        ));
    }
    let url = match Url::parse(&req.url) {
        Ok(u) => u,
        Err(e) => return Posted::Failed(fail("harness", format!("{}: {e}", req.url))),
    };
    let path = if url.prefix.is_empty() {
        "/"
    } else {
        url.prefix.as_str()
    };
    let headers: Vec<(&str, &str)> = req.headers().iter().map(|(n, v)| (*n, v.as_str())).collect();
    let http = Request {
        method: "POST",
        path,
        headers: &headers,
        json: Some(req.body.as_bytes()),
        raw: None,
    };
    let timeouts = Timeouts {
        connect: Duration::from_secs(10).min(left),
        idle: Duration::from_secs(120).min(left),
        // The ceiling: the exchange ends here whatever the stream still says.
        total: left,
    };
    let again = |class: &str, detail: String| Posted::Again {
        class: class.into(),
        detail,
        wait: None,
    };
    match send(&url, &http, timeouts) {
        Err(HttpError::Timeout) => {
            if Instant::now() >= deadline {
                Posted::Failed(fail(
                    "timeout",
                    "the case's wall-clock ceiling passed during the request",
                ))
            } else {
                again("transport", "no byte for 120 s".into())
            }
        }
        Err(HttpError::NoTls) => Posted::Failed(fail("harness", "this build has no TLS")),
        Err(e) => again("transport", e.to_string()),
        Ok(resp) => {
            let status = resp.status;
            let wait = resp
                .header("retry-after")
                .and_then(|v| v.trim().parse::<u64>().ok())
                .map(|s| Duration::from_secs(s.min(60)));
            let body = resp
                .read_body(MAX_BODY)
                .map(|b| String::from_utf8_lossy(&b).into_owned());
            match (status, body) {
                (200, Ok(b)) => Posted::Body(b),
                (200, Err(HttpError::Timeout)) if Instant::now() >= deadline => Posted::Failed(fail(
                    "timeout",
                    "the case's wall-clock ceiling passed while the answer streamed",
                )),
                (200, Err(e)) => again("transport", format!("reading the answer: {e}")),
                (429 | 529 | 500..=599, b) => Posted::Again {
                    class: format!("http_{status}"),
                    detail: b.map_or_else(|e| e.to_string(), |b| api_error(&b)),
                    wait,
                },
                (_, b) => Posted::Failed(fail(
                    format!("http_{status}"),
                    b.map_or_else(|e| e.to_string(), |b| api_error(&b)),
                )),
            }
        }
    }
}

/// One answer, as the page assembles it.
struct Reply {
    text: String,
    stop_reason: Option<String>,
    ran_out: bool,
    refused: bool,
    /// Why the page says the answer broke, when it ran out or was refused.
    why: String,
}

/// What a request said to the model, for the trace.
struct Sent {
    system: String,
    user: String,
}

fn sent_of(body: &str) -> Sent {
    let v: Json = serde_json::from_str(body).unwrap_or(Json::Null);
    Sent {
        system: v["system"][0]["text"].as_str().unwrap_or_default().to_string(),
        user: v["messages"]
            .as_array()
            .and_then(|m| m.last())
            .and_then(|m| m["content"].as_str())
            .unwrap_or_default()
            .to_string(),
    }
}

/// `ask` sent as the page sends it, and the answer the page assembles.
/// A try that fails in a way worth another is made again, up to
/// [`MAX_TRIES`] with a jittered wait, and counted in `tally`.
fn exchange(
    cfg: &Config,
    case: &Case,
    chat: &mut Chat,
    ask: &Ask,
    deadline: Instant,
    tally: &mut Tally,
) -> Result<(Reply, Sent), Failure> {
    let mut tries = 0;
    loop {
        let (seq, req) = chat
            .send_turn(&ask.message, &ask.context, claude::Turn::default())
            .map_err(|e| fail("harness", e))?;
        let sent = sent_of(&req.body);
        let posted = match &cfg.answers {
            Answers::Live => post(&req, deadline),
            Answers::Broken => Posted::Failed(fail("transport", "no network in this test")),
            other => Posted::Body(sse_of(&offline_answer(other, case))),
        };
        let (class, detail, wait) = match posted {
            Posted::Failed(f) => {
                chat.stop();
                return Err(f);
            }
            Posted::Body(text) => {
                tally.usage.add(usage_of(&text));
                chat.receive(Incoming::Chunk { seq, text });
                chat.receive(Incoming::End { seq });
                let a = chat.answer.clone().ok_or_else(|| fail("harness", "no answer"))?;
                if let Some(m) = &a.model {
                    tally.model = Some(m.clone());
                }
                let refused = a.stop_reason.as_deref() == Some("refusal");
                match &a.phase {
                    Phase::Done => {}
                    Phase::Failed(_) if a.ran_out() || refused => {}
                    Phase::Failed(why) => {
                        // An error event, a garbled or a cut-off stream: as
                        // transient as a 529.
                        let (c, d) = ("stream".to_string(), why.clone());
                        tries += 1;
                        tally.retries += 1;
                        if tries >= MAX_TRIES {
                            return Err(fail(c, d));
                        }
                        std::thread::sleep(
                            backoff(tries - 1, jitter())
                                .min(deadline.saturating_duration_since(Instant::now())),
                        );
                        continue;
                    }
                    Phase::Waiting | Phase::Streaming => {
                        return Err(fail("harness", "the answer never ended"));
                    }
                }
                let why = match &a.phase {
                    Phase::Failed(w) => w.clone(),
                    _ => String::new(),
                };
                return Ok((
                    Reply {
                        text: a.text.clone(),
                        stop_reason: a.stop_reason.clone(),
                        ran_out: a.ran_out(),
                        refused,
                        why,
                    },
                    sent,
                ));
            }
            Posted::Again { class, detail, wait } => (class, detail, wait),
        };
        chat.stop();
        tries += 1;
        tally.retries += 1;
        let pause = wait.unwrap_or_else(|| backoff(tries - 1, jitter()));
        if tries >= MAX_TRIES || Instant::now() + pause >= deadline {
            let class = if tries < MAX_TRIES {
                "timeout".to_string()
            } else {
                class
            };
            return Err(fail(class, format!("after {tries} tries: {detail}")));
        }
        std::thread::sleep(pause);
    }
}

// ---- grading ----------------------------------------------------------------

/// Whether `answer` carries a fenced block of any kind.
fn has_fence(answer: &str) -> bool {
    !claude::fences(answer).is_empty() || claude::extract_program(answer).is_some()
}

/// The words of `answer` outside its code blocks.
fn prose(answer: &str) -> String {
    claude::segments(answer)
        .into_iter()
        .filter_map(|s| match s {
            claude::Segment::Prose(p) => Some(p),
            claude::Segment::Code { .. } => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether `answer` is the kind `case` expects. `accepted`: the page took
/// it (for the cases where that is part of being right).
fn kind_right(case: &Case, answer: &str, files: &Files, accepted: bool) -> bool {
    let words = !prose(answer).trim().is_empty();
    match case.expect {
        Expect::Code => verify::has_code(answer),
        Expect::NoCode | Expect::Question => !has_fence(answer) && words,
        Expect::Any => accepted || (!has_fence(answer) && words),
        Expect::Rename => {
            let Some((old, new)) = &case.rename else {
                return false;
            };
            if has_fence(answer) || !words {
                return false;
            }
            let (_, whats) = offers::split(&prose(answer));
            offers::kept(whats, files)
                .iter()
                .any(|o| matches!(&o.what, What::Rename { old: a, new: b } if a == old && b == new))
        }
    }
}

/// The hidden tests of `case` on `main` as the file the instruction's
/// scope writes: the project's own tests that the instruction leaves
/// stand, the hidden ones beside them, run with the engine the box
/// uses. `Err` names the first test that does not pass.
fn hidden_verdict(case: &Case, main: &str) -> Result<(), String> {
    let name = case.scope.file().unwrap_or(helmsman_project::MAIN).to_string();
    let mut files: BTreeMap<String, String> = BTreeMap::new();
    files.insert(name, main.to_string());
    for (n, t) in &case.start {
        let stem = n.strip_suffix(".st").unwrap_or(n);
        if spec::is_test(n) && !case.replaces.iter().any(|r| r == stem) {
            files.insert(n.clone(), t.clone());
        }
    }
    files.extend(case.hidden.iter().map(|(n, t)| (n.clone(), t.clone())));
    let plan = spec::plan(files.iter().map(|(n, t)| (n.as_str(), t.as_str())));
    let verdicts = spec::run_all(&plan, Settings::new(SIZES));
    if verdicts.is_empty() {
        return Err("no test ran".into());
    }
    match verdicts.iter().find(|v| !v.passed()) {
        None => Ok(()),
        Some(v) => Err(clip(&format!("{}: {}", v.file, v.why()), 300)),
    }
}

/// The file an answer lands as, when the page took it into the project
/// (the scope rules, as `verify::check` applies them).
fn landed_of(scope: &Scope, files: &Files, answer: &str) -> Option<String> {
    let name = scope.file().unwrap_or(helmsman_project::MAIN);
    scope::apply(scope, files, answer).ok()?.get(name).cloned()
}

fn diagnostics(src: &str) -> Vec<String> {
    match helmsman_iec::compile(src, SIZES) {
        Ok(_) => Vec::new(),
        Err(d) => d.iter().map(ToString::to_string).collect(),
    }
}

/// What the page did with one answer.
enum Taken {
    /// Written.
    Apply(Box<Apply>),
    /// Sent back.
    Ask,
    /// Ended without writing.
    Done,
}

/// One answer and what the page did with it.
struct Judged {
    answer: String,
    taken: Taken,
    /// The first reason the page gave for sending it back.
    problem: Option<String>,
    refused: bool,
    stop_reason: Option<String>,
    ran_out: bool,
}

/// The five measures and the reasons behind a zero.
struct Grade {
    values: [bool; 5],
    fail: Option<String>,
    fail_after: Option<String>,
}

fn accepted(j: &Judged) -> bool {
    matches!(&j.taken, Taken::Apply(a) if a.warnings.is_empty())
}

fn grade(case: &Case, files0: &Files, first: &Judged, last: &Judged) -> Grade {
    let has_hidden = !case.hidden.is_empty();
    // What each answer lands as: what the page wrote, else the scope rules'
    // reading of it.
    let landed = |j: &Judged| match &j.taken {
        Taken::Apply(a) => Some(a.text.clone()),
        _ => landed_of(&case.scope, files0, &j.answer),
    };
    let hidden_of = |j: &Judged| -> Result<(), String> {
        if !verify::has_code(&j.answer) {
            return Err("no program".into());
        }
        landed(j).map_or_else(
            || Err("the page's scope rules take no program from it".to_string()),
            |t| hidden_verdict(case, &t),
        )
    };
    let judge = |j: &Judged| -> (bool, Option<String>, Result<(), String>) {
        let kind = kind_right(case, &j.answer, files0, accepted(j));
        let hidden = if has_hidden { hidden_of(j) } else { Ok(()) };
        let page = match case.expect {
            Expect::Code => accepted(j),
            _ => true,
        };
        let right = kind && page && hidden.is_ok();
        let why = if right {
            None
        } else if j.refused {
            Some("refusal".to_string())
        } else if !kind {
            Some("wrong kind".to_string())
        } else if !page {
            Some(format!(
                "blocked: {}",
                j.problem
                    .clone()
                    .unwrap_or_else(|| "the page did not take it".into())
            ))
        } else {
            hidden.clone().err().map(|e| format!("hidden red: {e}"))
        };
        (right, why, hidden)
    };
    let (correct, fail, hidden_first) = judge(first);
    let (after, fail_after, _) = judge(last);
    let kind = kind_right(case, &first.answer, files0, accepted(first));
    // Nothing to run for a case with no hidden test: the kind says it all.
    let hidden_pass = if has_hidden { hidden_first.is_ok() } else { kind };
    let page_green = accepted(first) || !verify::has_code(&first.answer);
    Grade {
        values: [correct, after, page_green, hidden_pass, kind],
        fail,
        fail_after,
    }
}

// ---- one case ---------------------------------------------------------------

/// The row and the trace of a scored case.
struct Scored {
    row: Json,
    trace: Json,
}

fn run_case(cfg: &Config, case: &Case, rep: u32, tally: &mut Tally) -> Result<Scored, Failure> {
    let started = Instant::now();
    let deadline = started + cfg.timeout;
    let mut chat = Chat::new();
    chat.receive(Incoming::Proxy(false));
    chat.take_env(Some(cfg.key.clone()));
    if !matches!(chat.route(), Ok(Route::Direct(_))) {
        return Err(fail(
            "harness",
            "the page does not route to the API directly in this build",
        ));
    }
    let settings = Settings::new(SIZES);
    let mut files = case.start.clone();
    let files0 = files.clone();
    let mut diags = if case.scope == Scope::NewProject {
        Vec::new()
    } else {
        diagnostics(files.get(helmsman_project::MAIN).map_or("", String::as_str))
    };
    let mut ins = Instruct {
        draft: case.instruction.clone(),
        ..Instruct::default()
    };
    // The page's own steps before the first request: a big ask is planned
    // in steps first.
    let lines = case
        .scope
        .file()
        .and_then(|f| files.get(f))
        .map(|t| t.lines().count());
    let planned = crate::steps::big_ask(&case.instruction, lines);
    let source = crate::sim_projects::SimProjects::build_src_of(&files);
    let mut next = {
        let env = Env {
            project: "eval",
            scope: case.scope.clone(),
            files: &files,
            source: &source,
            diagnostics: &diags,
            devices: "",
            settings,
        };
        Some(
            ins.start_with(&env, &case.earlier, planned)
                .map_err(|e| fail("harness", e))?,
        )
    };
    let mut trace: Vec<Json> = Vec::new();
    let mut judged_all: Vec<Judged> = Vec::new();
    let mut requests = 0;
    while let Some(ask) = next.take() {
        requests += 1;
        if requests > MAX_REQUESTS {
            return Err(fail(
                "harness",
                format!("more than {MAX_REQUESTS} requests for one case"),
            ));
        }
        let (reply, sent) = exchange(cfg, case, &mut chat, &ask, deadline, tally)?;
        tally.requests += 1;
        if let Some(m) = &tally.model
            && !served_model_ok(claude::MODEL, m)
        {
            return Err(fail(
                "serving_substitution",
                format!("served {m}, the page asks {}", claude::MODEL),
            ));
        }
        if trace.is_empty() {
            trace.push(json!({"role": "system", "content": sent.system}));
        }
        trace.push(json!({"role": "user", "content": sent.user}));
        trace.push(json!({"role": "assistant", "content": reply.text}));
        let source = crate::sim_projects::SimProjects::build_src_of(&files);
        let step = {
            let env = Env {
                project: "eval",
                scope: case.scope.clone(),
                files: &files,
                source: &source,
                diagnostics: &diags,
                devices: "",
                settings,
            };
            if reply.ran_out {
                ins.cut_off(&env, &reply.why)
            } else if reply.refused {
                ins.failed(&reply.why);
                Step::Done
            } else {
                ins.answered(&reply.text, &env)
            }
        };
        let problem = ins
            .run
            .as_ref()
            .and_then(|r| r.attempts.last())
            .and_then(|a| a.problems.first().cloned());
        let taken = match step {
            Step::Ask(a) => {
                next = Some(a);
                Taken::Ask
            }
            Step::Apply(ap) => {
                // Written, as the page writes it; a plan's next step is
                // asked on the file as it now is.
                files.insert(ap.file.clone(), ap.text.clone());
                files.extend(ap.tests.iter().cloned());
                ins.applied(&ap, None);
                diags = Vec::new();
                let source = crate::sim_projects::SimProjects::build_src_of(&files);
                let env = Env {
                    project: "eval",
                    scope: Scope::File(ap.file.clone()),
                    files: &files,
                    source: &source,
                    diagnostics: &diags,
                    devices: "",
                    settings,
                };
                next = ins.advance(&env);
                Taken::Apply(Box::new(ap))
            }
            Step::Done => Taken::Done,
            Step::Wait => {
                // A plan paused on a step: the page lets the engineer ask
                // it again, and so does the eval.
                let env = Env {
                    project: "eval",
                    scope: case.scope.clone(),
                    files: &files,
                    source: &source,
                    diagnostics: &diags,
                    devices: "",
                    settings,
                };
                next = ins.approve(&env);
                Taken::Done
            }
        };
        let judged = Judged {
            answer: reply.text,
            taken,
            problem,
            refused: reply.refused,
            stop_reason: reply.stop_reason,
            ran_out: reply.ran_out,
        };
        judged_all.push(judged);
    }
    // The first answer is the first one. A big ask is planned in steps
    // first (`steps::big_ask`), and the plan is no answer to grade: the
    // first answer is then the first with code in it.
    let at = if planned {
        judged_all
            .iter()
            .position(|j| verify::has_code(&j.answer))
            .unwrap_or(0)
    } else {
        0
    };
    let (Some(first), Some(last_ref)) = (judged_all.get(at), judged_all.last()) else {
        return Err(fail("harness", "no request was made"));
    };
    let g = grade(case, &files0, first, last_ref);
    let (stop_reason, ran_out) = (first.stop_reason.clone(), first.ran_out);
    let mut grade_json = serde_json::Map::new();
    for ((id, _), v) in METRICS.iter().zip(g.values) {
        grade_json.insert((*id).to_string(), json!(u8::from(v)));
    }
    let mut meta = json!({"expect": case.expect.name()});
    if let Some(f) = &g.fail {
        meta["fail"] = json!(f);
    }
    if let Some(f) = &g.fail_after {
        meta["fail_after"] = json!(f);
    }
    if planned {
        meta["planned"] = json!(true);
    }
    if tally.retries > 0 {
        meta["retries"] = json!(tally.retries);
    }
    let latency = started.elapsed().as_secs_f64();
    let row = json!({
        "prompt_id": case.id,
        "rep": rep,
        "prompt": case.instruction,
        "tags": case.tags,
        "status": if ran_out { "truncated" } else { "ok" },
        "stop_reason": stop_reason,
        "grade": grade_json,
        "model": tally.model,
        "usage": tally.usage.json(),
        "out_tokens": tally.usage.output,
        "latency_s": latency,
        "attempts": tally.requests,
        "retries": tally.retries,
        "meta": meta,
    });
    Ok(Scored {
        row,
        trace: Json::Array(trace),
    })
}

// ---- the run ----------------------------------------------------------------

/// The files of a variant, written under a lock so rows from several
/// threads never interleave.
struct Sink {
    dir: PathBuf,
    lock: Mutex<()>,
}

impl Sink {
    fn append(&self, file: &str, row: &Json) {
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join(file))
            .unwrap_or_else(|e| panic!("{file}: {e}"));
        writeln!(f, "{row}").unwrap_or_else(|e| panic!("{file}: {e}"));
    }

    fn trace(&self, id: &str, rep: u32, turns: &Json) {
        let p = self.dir.join("traces").join(format!("{id}_rep{rep}.json"));
        std::fs::write(&p, serde_json::to_string_pretty(turns).unwrap_or_default())
            .unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    }
}

/// The (case, rep) pairs a results file already holds.
fn finished(path: &Path) -> BTreeSet<(String, u64)> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Json>(l).ok())
        .filter_map(|r| Some((r["prompt_id"].as_str()?.to_string(), r["rep"].as_u64()?)))
        .collect()
}

/// `_state.json`, written when absent: the metrics, headline first, and
/// the per-case numbers worth a column.
fn write_state(out: &Path) {
    let state = json!({
        "metrics": METRICS.iter().map(|(id, label)| json!({"id": id, "kind": "binary", "label": label})).collect::<Vec<_>>(),
        "perf_fields": [
            {"id": "out_tokens", "label": "Output tokens"},
            {"id": "attempts", "label": "Requests"},
            {"id": "latency_s", "label": "Latency", "unit": "s"},
        ],
    });
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(out.join("_state.json"))
    {
        let _ = writeln!(f, "{}", serde_json::to_string_pretty(&state).unwrap_or_default());
    }
}

struct Summary {
    /// Pairs run now and scored.
    scored: usize,
    /// Pairs run now that failed before a scorable answer.
    errors: usize,
    /// Pairs found finished and skipped.
    skipped: usize,
    /// One line a metric over the variant's whole results file.
    lines: Vec<String>,
}

/// One line a metric: the rows of `status: ok` (a clipped answer is left
/// out of the means), as passes of the total.
fn summary_lines(rows: &[Json]) -> Vec<String> {
    let ok: Vec<&Json> = rows.iter().filter(|r| r["status"] == "ok").collect();
    let mut lines: Vec<String> = METRICS
        .iter()
        .map(|(id, _)| {
            let n = ok.iter().filter(|r| r["grade"][id] == 1).count();
            let pct = if ok.is_empty() {
                0.0
            } else {
                100.0 * n as f64 / ok.len() as f64
            };
            format!("{id:<22} {n}/{} ({pct:.0}%)", ok.len())
        })
        .collect();
    let truncated = rows.len() - ok.len();
    if truncated > 0 {
        lines.push(format!("{truncated} truncated row(s), left out of the means"));
    }
    lines
}

fn read_rows(path: &Path) -> Vec<Json> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

fn run_eval(cfg: &Config) -> Summary {
    let cases = load_cases(&cfg.only).unwrap_or_else(|e| panic!("{e}"));
    let dir = cfg.variant_dir();
    std::fs::create_dir_all(dir.join("traces")).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    write_state(&cfg.out);
    let sink = Sink {
        dir: dir.clone(),
        lock: Mutex::new(()),
    };
    let done = finished(&dir.join("results.jsonl"));
    let mut work: Vec<(usize, u32)> = Vec::new();
    let mut skipped = 0;
    for (k, c) in cases.iter().enumerate() {
        for rep in 0..cfg.reps {
            if done.contains(&(c.id.clone(), u64::from(rep))) {
                skipped += 1;
            } else {
                work.push((k, rep));
            }
        }
    }
    let (next, scored, errors) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
    let total = work.len();
    std::thread::scope(|s| {
        for _ in 0..cfg.jobs.min(total.max(1)) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(&(k, rep)) = work.get(i) else { break };
                    let case = &cases[k];
                    let started = Instant::now();
                    let mut tally = Tally::default();
                    match run_case(cfg, case, rep, &mut tally) {
                        Ok(done) => {
                            sink.append("results.jsonl", &done.row);
                            sink.trace(&case.id, rep, &done.trace);
                            scored.fetch_add(1, Ordering::Relaxed);
                            if cfg.chatty {
                                let g = &done.row["grade"];
                                println!(
                                    "[{}/{total}] {} rep{rep}: correct {} after-retries {} ({} request(s), {:.0}s)",
                                    i + 1,
                                    case.id,
                                    g["correct"],
                                    g["correct_after_retries"],
                                    tally.requests,
                                    started.elapsed().as_secs_f64()
                                );
                            }
                        }
                        Err(f) => {
                            sink.append(
                                "errors.jsonl",
                                &json!({
                                    "prompt_id": case.id,
                                    "rep": rep,
                                    "failure_class": f.class,
                                    "error": f.detail,
                                    "retries": tally.retries,
                                    "attempts": tally.requests,
                                    "model": tally.model,
                                    "usage": tally.usage.json(),
                                    "latency_s": started.elapsed().as_secs_f64(),
                                }),
                            );
                            errors.fetch_add(1, Ordering::Relaxed);
                            if cfg.chatty {
                                println!("[{}/{total}] {} rep{rep}: NOT SCORED, {}: {}", i + 1, case.id, f.class, f.detail);
                            }
                        }
                    }
                }
            });
        }
    });
    Summary {
        scored: scored.into_inner(),
        errors: errors.into_inner(),
        skipped,
        lines: summary_lines(&read_rows(&dir.join("results.jsonl"))),
    }
}

// ---- the tests --------------------------------------------------------------

/// A folder of this test's own under the worktree's `target/`, empty and
/// unique to the process, so six copies of the suite never share one.
fn scratch(name: &str) -> PathBuf {
    let d = repo_root()
        .join("target/playground-eval-tests")
        .join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("scratch folder");
    d
}

fn offline(answers: Answers, out: &Path, only: &[&str]) -> Config {
    Config {
        answers,
        out: out.to_path_buf(),
        variant: "baseline".into(),
        reps: 1,
        only: only.iter().map(|s| (*s).to_string()).collect(),
        jobs: 4,
        timeout: Duration::from_secs(300),
        key: "sk-ant-NOT-A-REAL-KEY-0000".into(),
        chatty: false,
    }
}

fn rows(cfg: &Config) -> Vec<Json> {
    read_rows(&cfg.variant_dir().join("results.jsonl"))
}

fn row_of<'a>(rows: &'a [Json], id: &str) -> &'a Json {
    rows.iter()
        .find(|r| r["prompt_id"] == id)
        .unwrap_or_else(|| panic!("no row for {id}"))
}

fn grade_of(row: &Json) -> Vec<u64> {
    METRICS
        .iter()
        .map(|(id, _)| row["grade"][id].as_u64().expect("every metric on every row"))
        .collect()
}

/// The live run, one line a metric at the end.
#[test]
#[ignore = "spends tokens: ANTHROPIC_API_KEY=... cargo test -p helmsman-canvas playground_eval -- --ignored --nocapture"]
fn playground_eval() {
    let cfg = Config::from_env();
    let s = run_eval(&cfg);
    println!(
        "\n{} scored, {} not scored (see errors.jsonl), {} already done; results in {}",
        s.scored,
        s.errors,
        s.skipped,
        cfg.variant_dir().display()
    );
    for l in &s.lines {
        println!("{l}");
    }
    assert!(s.scored + s.skipped > 0, "nothing was scored");
}

/// The oracle: the reference of every case, put through the whole runner
/// and grader, scores `correct` on all of them.
#[test]
fn the_reference_of_every_case_scores_correct() {
    let out = scratch("oracle");
    let cfg = offline(Answers::Reference, &out, &[]);
    let s = run_eval(&cfg);
    let all = rows(&cfg);
    let cases = load_cases(&[]).expect("the cases");
    assert_eq!(cases.len(), 49, "the eval holds 49 cases");
    let wrong: Vec<String> = all
        .iter()
        .filter(|r| grade_of(r) != [1, 1, 1, 1, 1])
        .map(|r| format!("{}: {:?} {}", r["prompt_id"], grade_of(r), r["meta"]["fail"]))
        .collect();
    assert!(
        wrong.is_empty(),
        "the reference does not score full marks:\n{}",
        wrong.join("\n")
    );
    assert_eq!((s.scored, s.errors, s.skipped), (49, 0, 0));
    assert_eq!(all.len(), 49);
    assert!(out.join("_state.json").is_file());
    for c in &cases {
        let t = out.join(format!("baseline/traces/{}_rep0.json", c.id));
        let turns: Json =
            serde_json::from_str(&std::fs::read_to_string(&t).expect("a trace each")).expect("json");
        let roles: Vec<&str> = turns
            .as_array()
            .expect("a list")
            .iter()
            .filter_map(|t| t["role"].as_str())
            .collect();
        assert_eq!(roles, ["system", "user", "assistant"], "{}", c.id);
    }
}

/// The null: an empty answer scores `correct` 0 on every case, kinds
/// that want no code included.
#[test]
fn an_empty_answer_scores_nothing_correct() {
    let out = scratch("null");
    let cfg = offline(Answers::Empty, &out, &[]);
    let s = run_eval(&cfg);
    assert_eq!((s.scored, s.errors), (49, 0));
    let right: Vec<String> = rows(&cfg)
        .iter()
        .filter(|r| {
            r["grade"]["correct"] != 0
                || r["grade"]["correct_after_retries"] != 0
                || r["grade"]["kind_right"] != 0
        })
        .map(|r| r["prompt_id"].to_string())
        .collect();
    assert!(right.is_empty(), "an empty answer scored on: {right:?}");
}

#[test]
fn a_finished_case_and_rep_is_skipped_on_a_rerun() {
    let out = scratch("resume");
    let cfg = offline(Answers::Reference, &out, &["new-blinker", "new-latch"]);
    let dir = cfg.variant_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let kept = json!({"prompt_id": "new-blinker", "rep": 0, "marker": "from an earlier run", "grade": {}, "status": "ok"});
    std::fs::write(dir.join("results.jsonl"), format!("{kept}\n")).unwrap();
    let s = run_eval(&cfg);
    assert_eq!((s.scored, s.skipped), (1, 1));
    let all = rows(&cfg);
    assert_eq!(all.len(), 2, "one old row, one new, no repeat");
    assert_eq!(row_of(&all, "new-blinker")["marker"], "from an earlier run");
    assert!(
        !dir.join("traces/new-blinker_rep0.json").exists(),
        "the skipped pair ran again"
    );
    // A second rep asked for runs, the first stays.
    let again = Config { reps: 2, ..cfg };
    let s = run_eval(&again);
    assert_eq!((s.scored, s.skipped), (2, 2));
    let all = rows(&again);
    assert_eq!(all.len(), 4);
    let reps: BTreeSet<(String, u64)> = all
        .iter()
        .map(|r| {
            (
                r["prompt_id"].as_str().unwrap().to_string(),
                r["rep"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(reps.len(), 4, "a (case, rep) appears once");
}

#[test]
fn an_error_writes_no_row_and_one_error_line() {
    let out = scratch("errors");
    let cfg = offline(Answers::Broken, &out, &["new-blinker", "edit-jog"]);
    let s = run_eval(&cfg);
    assert_eq!((s.scored, s.errors), (0, 2));
    assert!(
        rows(&cfg).is_empty(),
        "a failed attempt took a place in results.jsonl"
    );
    assert!(!cfg.variant_dir().join("traces/new-blinker_rep0.json").exists());
    let lines = read_rows(&cfg.variant_dir().join("errors.jsonl"));
    assert_eq!(lines.len(), 2);
    for l in &lines {
        assert_eq!(l["failure_class"], "transport");
        assert!(l["prompt_id"].is_string() && l["rep"] == 0);
    }
    // A rerun with working answers is not blocked by the failures.
    let ok = Config {
        answers: Answers::Reference,
        ..cfg
    };
    assert_eq!(run_eval(&ok).scored, 2);
}

#[test]
fn the_key_is_in_no_file() {
    let out = scratch("key");
    let cfg = offline(Answers::Reference, &out, &["new-blinker", "offer-rename-input"]);
    let broken = Config {
        answers: Answers::Broken,
        ..offline(Answers::Broken, &out, &["edit-jog"])
    };
    let _ = run_eval(&cfg);
    let _ = run_eval(&broken);
    let mut seen = 0;
    let mut stack = vec![out];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                seen += 1;
                let text = std::fs::read_to_string(&p).unwrap();
                assert!(!text.contains("NOT-A-REAL-KEY"), "{} holds the key", p.display());
            }
        }
    }
    assert!(seen >= 5, "{seen} files looked at");
}

/// Runs one case on a fixed answer and returns its row.
fn on_answer(name: &str, id: &str, answer: &str) -> Json {
    let out = scratch(name);
    let cfg = offline(Answers::Fixed(answer.into()), &out, &[id]);
    assert_eq!(run_eval(&cfg).scored, 1);
    row_of(&rows(&cfg), id).clone()
}

const A_PROGRAM: &str = "Why: it runs.\n```st\nPROGRAM main\nVAR_OUTPUT\n  lamp : BOOL;\nEND_VAR\nlamp := TRUE;\nEND_PROGRAM\n```\n";

#[test]
fn code_for_a_case_that_wants_none_is_the_wrong_kind() {
    for id in ["cannot-colour", "needs-a-fact", "unrelated"] {
        let r = on_answer(&format!("nocode-{id}"), id, A_PROGRAM);
        assert_eq!(grade_of(&r)[4], 0, "{id}: kind_right");
        assert_eq!(grade_of(&r)[0], 0, "{id}: correct");
        assert_eq!(r["meta"]["fail"], "wrong kind", "{id}");
    }
}

#[test]
fn a_rename_needs_its_offer_line_and_no_code() {
    let id = "offer-rename-input";
    let plain = on_answer("rename-plain", id, "Use the I/O panel to call it e_stop instead.");
    assert_eq!(grade_of(&plain)[4], 0, "no Offer line");
    let wrong_name = on_answer(
        "rename-wrong",
        id,
        "It is used in other files.\nOffer: rename start e_stop\n",
    );
    assert_eq!(grade_of(&wrong_name)[4], 0, "an offer for another name");
    let with_code = on_answer(
        "rename-code",
        id,
        &format!("Offer: rename stop e_stop\n{A_PROGRAM}"),
    );
    assert_eq!(grade_of(&with_code)[4], 0, "code beside the offer");
    let right = on_answer(
        "rename-right",
        id,
        "It is used in other files.\nOffer: rename stop e_stop\n",
    );
    assert_eq!(grade_of(&right)[4], 1);
    assert_eq!(grade_of(&right)[0], 1);
}

#[test]
fn a_wrong_program_is_red_on_the_hidden_tests_through_the_same_path() {
    let id = "new-blinker";
    let case = load_cases(&[id.to_string()]).unwrap().remove(0);
    let good = reference_answer(&case);
    // The lamp is the opposite of what it should be.
    let reference = case.reference.clone().unwrap();
    assert!(reference.contains("lamp := NOT lamp;"));
    let broken = reference.replace("lamp := NOT lamp;", "lamp := lamp;");
    let bad = good.replace(reference.trim_end(), broken.trim_end());
    assert_ne!(good, bad);
    let r = on_answer("wrong-program", id, &bad);
    let g = grade_of(&r);
    assert_eq!(g[3], 0, "hidden_pass: {r}");
    assert_eq!(g[0], 0, "correct");
    assert_eq!(g[4], 1, "it is code, as asked");
    assert!(
        r["meta"]["fail"]
            .as_str()
            .unwrap_or_default()
            .starts_with("hidden red")
            || r["meta"]["fail"]
                .as_str()
                .unwrap_or_default()
                .starts_with("blocked"),
        "{r}"
    );
    // And the right one, on the same path, is green.
    let r = on_answer("right-program", id, &good);
    assert_eq!(grade_of(&r), [1, 1, 1, 1, 1], "{r}");
}

#[test]
fn a_program_the_page_would_ask_again_is_not_correct_on_the_first_answer() {
    // Right code, no scenario: the page asks for one, so the first answer
    // is not accepted, though the hidden tests pass on it.
    let id = "new-blinker";
    let case = load_cases(&[id.to_string()]).unwrap().remove(0);
    let bare = format!(
        "Why: it blinks.\n```st\n{}\n```\n",
        case.reference.unwrap().trim_end()
    );
    let r = on_answer("bare", id, &bare);
    let g = grade_of(&r);
    assert_eq!((g[0], g[2], g[3], g[4]), (0, 0, 1, 1), "{r}");
    assert!(r["attempts"].as_u64().unwrap() >= 2, "the page asked again: {r}");
}

#[test]
fn the_row_carries_what_the_report_reads() {
    let out = scratch("shape");
    let cfg = offline(Answers::Reference, &out, &["followup-faster"]);
    run_eval(&cfg);
    let r = row_of(&rows(&cfg), "followup-faster").clone();
    assert_eq!(r["rep"], 0);
    assert_eq!(r["status"], "ok");
    assert_eq!(r["model"], claude::MODEL);
    assert!(r["tags"].as_array().is_some_and(|t| t[0] == "followup"));
    assert!(r["prompt"].as_str().unwrap().contains("4 times a second"));
    for k in [
        "input_tokens",
        "output_tokens",
        "cache_read_input_tokens",
        "cache_creation_input_tokens",
    ] {
        assert!(r["usage"][k].is_u64(), "usage.{k}");
    }
    assert_eq!(r["meta"]["expect"], "code");
    let state: Json =
        serde_json::from_str(&std::fs::read_to_string(out.join("_state.json")).unwrap()).unwrap();
    let ids: Vec<&str> = state["metrics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["id"].as_str())
        .collect();
    assert_eq!(ids, METRICS.map(|(id, _)| id));
    assert!(
        state["metrics"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["kind"] == "binary" && m["label"].as_str().unwrap().chars().count() <= 14)
    );
    let perf: Vec<&str> = state["perf_fields"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["id"].as_str())
        .collect();
    assert_eq!(perf, ["out_tokens", "attempts", "latency_s"]);
}

#[test]
fn the_variant_is_baseline_or_v_and_a_number() {
    for ok in ["baseline", "v1", "v12"] {
        assert!(variant_ok(ok), "{ok}");
    }
    for bad in [
        "",
        "v",
        "v0",
        "v01",
        "v1-better",
        "variant_a",
        "Baseline",
        "../v1",
        "v1/../v2",
    ] {
        assert!(!variant_ok(bad), "{bad}");
    }
}

#[test]
fn only_the_pages_model_or_its_snapshot_is_served() {
    let m = claude::MODEL;
    assert!(served_model_ok(m, m));
    assert!(served_model_ok(m, &format!("{m}-20261001")));
    assert!(served_model_ok(m, &format!("{m}-2026-10-01")));
    assert!(!served_model_ok(m, "claude-sonnet-5-5-mini"));
    assert!(!served_model_ok(m, "claude-sonnet-5"));
    assert!(!served_model_ok(m, "claude-opus-5-5"));
    assert!(!served_model_ok(m, &format!("{m}-2026")));
    assert!(!served_model_ok(m, ""));
}

#[test]
fn the_backoff_grows_stays_capped_and_is_spread() {
    assert!(backoff(0, 0.0) >= Duration::from_millis(500));
    assert!(backoff(0, 1.0) <= Duration::from_millis(1500));
    assert!(backoff(3, 0.5) > backoff(1, 0.5));
    assert!(backoff(30, 1.0) <= Duration::from_secs(90), "capped");
    assert!(backoff(2, 0.1) < backoff(2, 0.9), "the jitter moves it");
}

#[test]
fn usage_sums_the_start_and_the_last_delta() {
    let sse = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"m\",\"usage\":{\"input_tokens\":10,\"cache_read_input_tokens\":7,\"cache_creation_input_tokens\":3,\"output_tokens\":1}}}\n\n\
               event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{},\"usage\":{\"output_tokens\":42}}\n\n";
    let u = usage_of(sse);
    assert_eq!((u.input, u.output, u.cache_read, u.cache_write), (10, 42, 7, 3));
}
