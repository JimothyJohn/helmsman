//! The simulation's projects (docs/UI.md "Projects": "in the browser
//! simulation, projects persist in the browser's storage, with the same
//! Upload and Download"). Held to the box's rules and zipped the box's way
//! ([`helmsman_project`]), so a project downloaded here uploads to a box
//! and back.
//!
//! - **Storage** is whatever the page has ([`Storage`]): `localStorage` in
//!   a browser (every access wrapped: private windows, blocked site data
//!   and full quotas throw), memory natively. When it fails the page
//!   still works, says so once, and keeps the projects in memory.
//! - **The built-in examples** are read-only projects: they open, run and
//!   edit like any other, and Save makes a copy of one under a free name.
//! - **The build** is the box's: one `.st` file is compiled as it is;
//!   several are concatenated in name order, each under a `(* file NAME
//!   *)` line, so a line of the build is a line of one file
//!   ([`crate::projects::file_line`]).

use std::collections::BTreeMap;

use helmsman_project::{FileKind, Files, file_name, project_name};
use serde_json::{Value as Json, json};

use crate::playground::EXAMPLES;
use crate::projects::{Group, ProjectRow, file_line, slug};

/// Whether `f` is a program file (`NAME.st`).
#[must_use]
pub fn is_st(f: &str) -> bool {
    file_name(f) == Some(FileKind::St)
}

/// Where the projects are kept between visits.
pub trait Storage {
    /// What was stored (`None`: nothing yet).
    ///
    /// # Errors
    /// The storage cannot be read (blocked, private, broken).
    fn load(&self) -> Result<Option<String>, String>;
    /// Stores `text` in place of what was there.
    ///
    /// # Errors
    /// The storage cannot be written (blocked, full).
    fn save(&mut self, text: &str) -> Result<(), String>;
    /// Keeps `text` (what the store held and this page could not read)
    /// somewhere it is not written over. A store with no such place says
    /// so, and the page then leaves the store itself alone.
    ///
    /// # Errors
    /// There is no backup place, or it cannot be written (blocked, full).
    fn backup(&mut self, _text: &str) -> Result<(), String> {
        Err("this storage keeps no backup".into())
    }
    /// The store beside this one named `suffix` (a cleaned
    /// [`crate::desk::slot_suffix`]), for the desk of one person. `None`:
    /// the store has no neighbours, and one desk is all it keeps.
    fn keyed(&self, _suffix: &str) -> Option<Box<dyn Storage>> {
        None
    }
}

/// Storage in memory: gone with the page (native builds, tests).
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
#[derive(Debug, Default)]
pub struct MemStorage(pub Option<String>);

impl Storage for MemStorage {
    fn load(&self) -> Result<Option<String>, String> {
        Ok(self.0.clone())
    }

    fn save(&mut self, text: &str) -> Result<(), String> {
        self.0 = Some(text.to_string());
        Ok(())
    }
}

/// The format the projects are stored in.
const FORMAT: &str = "helmsman-projects 1";
/// Most revisions kept per project in the browser's storage.
pub const MAX_SIM_REVISIONS: usize = 20;

/// One revision of a project here: its files as saved, who, when, what,
/// and the Agent page the change came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimRevision {
    pub n: u32,
    pub at_ms: u64,
    pub by: String,
    pub what: String,
    pub page: Option<String>,
    pub files: BTreeMap<String, String>,
}

impl SimRevision {
    #[must_use]
    pub fn row(&self) -> crate::history_ui::RevisionRow {
        crate::history_ui::RevisionRow {
            n: self.n,
            at_ms: self.at_ms,
            by: self.by.clone(),
            what: self.what.clone(),
            page: self.page.is_some(),
            // The Agent's reason is the change in a few words.
            about: self.page.as_deref().and_then(|p| {
                p.lines()
                    .find_map(|l| l.strip_prefix("Why: "))
                    .map(str::to_string)
            }),
        }
    }

    #[must_use]
    pub fn view(&self) -> crate::history_ui::RevisionView {
        crate::history_ui::RevisionView {
            row: self.row(),
            files: self.files.clone(),
            page: self.page.clone(),
        }
    }

    fn json(&self) -> Json {
        json!({
            "n": self.n, "at_ms": self.at_ms, "by": self.by, "what": self.what,
            "page": self.page, "files": self.files,
        })
    }

    fn parse(j: &Json) -> Option<Self> {
        let files: BTreeMap<String, String> = j["files"]
            .as_object()?
            .iter()
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
            .collect();
        Files(files.clone()).check_buildable().ok()?;
        Some(Self {
            n: u32::try_from(j["n"].as_u64()?).ok()?,
            at_ms: j["at_ms"].as_u64().unwrap_or(0),
            by: j["by"].as_str().unwrap_or("you").to_string(),
            what: j["what"].as_str().unwrap_or("").to_string(),
            page: j["page"].as_str().map(str::to_string),
            files,
        })
    }
}

/// Now, as Unix milliseconds (the browser's clock, or the system's).
#[must_use]
pub fn wall_ms() -> u64 {
    #[cfg(target_arch = "wasm32")]
    {
        let ms = web_sys::js_sys::Date::now();
        if ms.is_finite() && ms > 0.0 { ms as u64 } else { 0 }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
    }
}

/// A starter project made from a built-in example: named after its
/// PROGRAM, one file.
#[must_use]
pub fn example_project(src: &str) -> (String, String) {
    let program = src
        .lines()
        .find_map(|l| l.trim().strip_prefix("PROGRAM "))
        .map_or_else(
            || "main".into(),
            |n| n.split_whitespace().next().unwrap_or("main").to_ascii_lowercase(),
        );
    let name = slug(&program);
    let file = if file_name(&format!("{program}.st")).is_some() {
        format!("{program}.st")
    } else {
        "main.st".into()
    };
    (name, file)
}

/// The `io.map` an example takes onto a box, from its own ports: a box
/// binds every program port to a signal, and an example comes with none.
/// BOOL inputs on the box's own `di` channels and BOOL outputs on its `do`
/// channels, in order, as the old starters had them, so it runs with
/// nothing wired; a number output on the screen. A number input gets a
/// comment line, not a binding: a box refuses a screen tile on an input.
#[must_use]
pub fn example_io_map(src: &str) -> String {
    use crate::playground::Dir;
    use helmsman_iec::Ty;
    let s = crate::playground::Session::new(src);
    let mut out = String::from(
        "# This example's inputs and outputs. On/off points are on the box's\n\
         # own channels: if those are wired to anything, these lines drive\n\
         # it, so check them first. Number inputs are held in memory and\n\
         # number outputs go to the screen, so nothing needs wiring. To use\n\
         # a remote I/O module: Devices tab, Scan for Device, add the module,\n\
         # then Add I/O on it and give each point to its variable.\n",
    );
    let ports: Vec<_> = s.inputs().chain(s.outputs()).collect();
    // A name that fits a tile as it is keeps it, whatever comes before
    // it: those are taken first, and only a cut name gets a number.
    let mut tiles: std::collections::BTreeSet<String> = ports
        .iter()
        .filter(|p| p.dir == Dir::Out && number(p.dir, p.ty).is_some())
        .map(|p| p.name.to_ascii_lowercase())
        .filter(|n| n.chars().count() <= TILE_MAX)
        .collect();
    let (mut di, mut dq) = (0, 0);
    for p in ports {
        let name = p.name.to_ascii_lowercase();
        let line = match (p.dir, p.ty, number(p.dir, p.ty)) {
            (Dir::In, Ty::Bool, _) => {
                di += 1;
                format!("in  {name} bool box di:{}", di - 1)
            }
            (Dir::Out, Ty::Bool, _) => {
                dq += 1;
                format!("out {name} bool box do:{} safe=false", dq - 1)
            }
            // A screen tile is something a box shows, so a box refuses it
            // on an input: a number input is a point held in memory.
            (Dir::In, _, Some(kind)) => format!("in  {name} {kind} sim"),
            (Dir::Out, _, Some(kind)) => {
                let tile = tile_id(&name, &mut tiles);
                format!("out {name} {kind} screen {tile} safe=0")
            }
            (_, _, None) => format!(
                "# {name}: a box has no signal for this type, so the program \
                 will not start on one until it is a number or on/off"
            ),
        };
        out.push_str(&line);
        out.push('\n');
    }
    out
}

/// The signal type a box carries a number port on, if it carries it:
/// whole numbers on `int`, REAL and LREAL on `real`. No signal carries a
/// time or a date, nor a 64-bit unsigned output.
const fn number(dir: crate::playground::Dir, ty: helmsman_iec::Ty) -> Option<&'static str> {
    use crate::playground::Dir;
    use helmsman_iec::Ty;
    match (ty, dir) {
        (Ty::Real | Ty::LReal, _) => Some("real"),
        (Ty::ULInt | Ty::LWord, Dir::Out) | (Ty::Bool | Ty::Time | Ty::Date | Ty::Tod | Ty::Dt, _) => None,
        _ => Some("int"),
    }
}

/// The characters a box takes for a tile id.
const TILE_MAX: usize = 32;

/// The screen tile for a number output: its name when that fits
/// (`taken` holds every such name already), else the name cut to
/// [`TILE_MAX`] characters, with a number at the end when the cut is
/// taken.
fn tile_id(name: &str, taken: &mut std::collections::BTreeSet<String>) -> String {
    if name.chars().count() <= TILE_MAX {
        return name.into();
    }
    let cut: String = name.chars().take(TILE_MAX).collect();
    let mut id = cut.clone();
    let mut n = 1_usize;
    while !taken.insert(id.clone()) {
        n += 1;
        let tail = format!("_{n}");
        let keep = TILE_MAX.saturating_sub(tail.len());
        id = cut.chars().take(keep).chain(tail.chars()).collect();
    }
    id
}

fn examples() -> BTreeMap<String, Files> {
    let mut all: BTreeMap<String, Files> = EXAMPLES
        .iter()
        .map(|e| {
            let (name, file) = example_project(e.src);
            (name, Files(BTreeMap::from([(file, e.src.to_string())])))
        })
        .collect();
    // The front door's tank (`crate::front`): the program, the plant it
    // runs against and its requirement tests, so the editor opens on
    // exactly what the front door showed.
    let front = crate::front::TESTS
        .iter()
        .copied()
        .chain([
            (helmsman_project::MAIN, crate::front::MAIN),
            (helmsman_project::PLANT, crate::front::PLANT),
        ])
        .map(|(f, t)| (f.to_string(), t.to_string()))
        .collect();
    all.insert(crate::front::PROJECT.into(), Files(front));
    all
}

/// The list a built-in project is under.
const fn group_of(_name: &str) -> Group {
    Group::FirstSteps
}

/// What a new project starts with: a program and nothing in it (Nick,
/// 2026-11-25: "Run and lamp always shows up on a new file but it's not
/// necessary"). Describe or the editor fills it.
pub const STARTER: &str = "PROGRAM main
END_PROGRAM
";

/// An uploaded file ready to go into the open project as `target`.
#[derive(Debug, Clone)]
pub struct Import {
    /// The file as the visitor named it.
    file: String,
    target: String,
    text: String,
    /// The task rates an L5X came with (name, ms).
    scans: Vec<(String, u32)>,
}

/// Everything the simulation knows about its projects.
pub struct SimProjects {
    store: Box<dyn Storage>,
    /// The visitor's projects, as last saved.
    pub saved: BTreeMap<String, Files>,
    pub examples: BTreeMap<String, Files>,
    /// The open project's name.
    pub open: String,
    /// Its files as edited here.
    pub files: BTreeMap<String, String>,
    /// The file in the ST editor.
    pub current: String,
    /// The project deployed in this page.
    pub running: Option<String>,
    /// Why the browser's storage does not keep projects, if it does not.
    pub storage_problem: Option<String>,
    /// A one-line note (`true`: an error).
    pub notice: Option<(String, bool)>,
    /// An upload whose name is taken, waiting for Replace.
    pub pending: Option<(String, Files)>,
    /// A file import whose name is taken in the open project, waiting for
    /// Replace.
    pub pending_file: Option<Import>,
    /// What the store held could not be read in full: it is left as it is
    /// (a copy is kept as a backup) until the person saves something.
    held: bool,
    /// Each project's revisions, oldest first (the newest
    /// [`MAX_SIM_REVISIONS`]).
    pub history: BTreeMap<String, Vec<SimRevision>>,
    /// What was done to each project name here, which what is made for a
    /// project is checked against ([`crate::instruct::Gens`]).
    pub gens: crate::instruct::Gens,
}

impl std::fmt::Debug for SimProjects {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SimProjects")
            .field("open", &self.open)
            .field("current", &self.current)
            .field("saved", &self.saved.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl SimProjects {
    /// The projects `store` holds, and the examples; opens the one open
    /// last, else the first example. A storage that fails is noted, not
    /// fatal.
    pub fn load(store: Box<dyn Storage>) -> Self {
        let examples = examples();
        let first = example_project(EXAMPLES[0].src).0;
        let mut s = Self {
            store,
            saved: BTreeMap::new(),
            examples,
            open: String::new(),
            files: BTreeMap::new(),
            current: String::new(),
            running: None,
            storage_problem: None,
            notice: None,
            pending: None,
            pending_file: None,
            held: false,
            history: BTreeMap::new(),
            gens: crate::instruct::Gens::default(),
        };
        let mut open = None;
        match s.store.load() {
            Ok(Some(text)) => {
                let left_out = match parse(&text) {
                    Some(((saved, last, history), left_out)) => {
                        s.saved = saved;
                        s.history = history;
                        open = last;
                        left_out
                    }
                    None => usize::MAX,
                };
                if left_out > 0 {
                    s.hold(&text, left_out);
                }
            }
            Ok(None) => {}
            Err(e) => {
                s.storage_problem = Some(format!(
                    "this browser does not keep projects ({e}): they last until the page closes"
                ));
            }
        }
        let open = open.filter(|o| s.exists(o)).unwrap_or(first);
        s.open_project(&open);
        s
    }

    /// `text`, what the store held, was not read in full (`left_out`
    /// projects or revisions dropped; `usize::MAX`: none of it read): a
    /// copy goes to the backup place and the store is not written until
    /// the person saves, so opening a project cannot overwrite it.
    fn hold(&mut self, text: &str, left_out: usize) {
        let kept = match self.store.backup(text) {
            Ok(()) => "the stored copy is kept as a backup".to_string(),
            Err(e) => format!("the stored copy could not be backed up ({e})"),
        };
        let what = if left_out == usize::MAX {
            "what this browser stored is not readable; starting afresh".to_string()
        } else {
            format!("{left_out} stored project(s) or revision(s) are not readable and were left out")
        };
        self.storage_problem = Some(format!("{what}; {kept} and left as it is until you save"));
        self.held = true;
    }

    pub(crate) fn exists(&self, name: &str) -> bool {
        self.saved.contains_key(name) || self.examples.contains_key(name)
    }

    /// The open project is a built-in example.
    #[must_use]
    pub fn is_example(&self) -> bool {
        !self.saved.contains_key(&self.open) && self.examples.contains_key(&self.open)
    }

    /// The projects for the sidebar: the visitor's, then the examples.
    #[must_use]
    pub fn rows(&self) -> Vec<ProjectRow> {
        let mine = self.saved.keys().map(|n| ProjectRow {
            running: self.running.as_deref() == Some(n.as_str()),
            name: n.clone(),
            group: Group::Mine,
        });
        let ex = self
            .examples
            .keys()
            .filter(|n| !self.saved.contains_key(*n))
            .map(|n| ProjectRow {
                running: self.running.as_deref() == Some(n.as_str()),
                name: n.clone(),
                group: group_of(n),
            });
        let mut rows: Vec<ProjectRow> = mine.chain(ex).collect();
        rows.sort_by_key(|r| r.group);
        rows
    }

    /// What the open project holds as stored (the example's own text for
    /// an example).
    fn base(&self) -> Option<&Files> {
        self.saved
            .get(&self.open)
            .or_else(|| self.examples.get(&self.open))
    }

    /// Whether file `f` has edits not saved.
    #[must_use]
    pub fn file_dirty(&self, f: &str) -> bool {
        !helmsman_project::agent::is_agent_file(f)
            && self.base().and_then(|b| b.get(f)) != self.files.get(f).map(String::as_str)
    }

    /// The open project has edits not saved. The Agent's pages
    /// (`agent.md`) are written as they come and never count.
    #[must_use]
    pub fn dirty(&self) -> bool {
        self.base().is_none_or(|b| {
            let mine = self
                .files
                .iter()
                .filter(|(n, _)| !helmsman_project::agent::is_agent_file(n));
            let theirs =
                b.0.iter()
                    .filter(|(n, _)| !helmsman_project::agent::is_agent_file(n));
            !mine.eq(theirs)
        })
    }

    /// Opens `name` (its stored files; unsaved edits elsewhere are
    /// dropped), showing its `main.st` if it has one, else its first
    /// program file.
    pub fn open_project(&mut self, name: &str) {
        let Some(files) = self.saved.get(name).or_else(|| self.examples.get(name)).cloned() else {
            return;
        };
        name.clone_into(&mut self.open);
        self.files = files.0;
        self.current = self.first_shown();
        self.pending = None;
        self.pending_file = None;
        if self.is_example()
            && let Some(e) = EXAMPLES.iter().find(|e| example_project(e.src).0 == name)
        {
            self.note(
                format!("{}: a built-in example. Save keeps your own copy.", e.name),
                false,
            );
        }
        self.persist();
    }

    /// Shows `file` in the ST editor.
    pub fn open_file(&mut self, file: &str) {
        if self.files.contains_key(file) {
            file.clone_into(&mut self.current);
        }
    }

    /// The text of the file in the ST editor.
    pub fn current_text_mut(&mut self) -> Option<&mut String> {
        self.files.get_mut(&self.current)
    }

    /// The open project's `.st` files that build: every one but the
    /// requirement tests (`test_NAME.st`, `helmsman_iec::spec`), in name
    /// order.
    fn built_files(&self) -> impl Iterator<Item = (&String, &String)> {
        self.files
            .iter()
            .filter(|(n, _)| file_name(n) == Some(FileKind::St) && !helmsman_iec::spec::is_test(n))
    }

    /// The open project's build: its `.st` files (tests aside), one as it
    /// is, several each under a `(* file NAME *)` line.
    #[must_use]
    pub fn build_src(&self) -> String {
        Self::build_src_of(&self.files)
    }

    /// A build's source from any set of files (a revision's): its `.st`
    /// files (tests aside), one as it is, several each under a
    /// `(* file NAME *)` line.
    #[must_use]
    pub fn build_src_of(files: &BTreeMap<String, String>) -> String {
        let st: Vec<(&String, &String)> = files
            .iter()
            .filter(|(n, _)| file_name(n) == Some(FileKind::St) && !helmsman_iec::spec::is_test(n))
            .collect();
        if let [(_, text)] = st.as_slice() {
            return (*text).clone();
        }
        let mut out = String::new();
        for (name, text) in st {
            out.push_str("(* file ");
            out.push_str(name);
            out.push_str(" *)\n");
            out.push_str(text);
            if !text.ends_with('\n') {
                out.push('\n');
            }
        }
        out
    }

    /// The open project's requirement tests, planned against its build
    /// (`helmsman_iec::spec::plan`): what the Requirements tab runs.
    #[must_use]
    pub fn test_plan(&self) -> helmsman_iec::spec::Plan {
        helmsman_iec::spec::plan(
            self.files
                .iter()
                .filter(|(n, _)| file_name(n) == Some(FileKind::St))
                .map(|(n, t)| (n.as_str(), t.as_str())),
        )
    }

    /// The file and line a line of the build is.
    #[must_use]
    pub fn locate(&self, line: u32) -> Option<(String, u32)> {
        let st: Vec<&String> = self.built_files().map(|(n, _)| n).collect();
        match st.as_slice() {
            [one] => Some(((*one).clone(), line)),
            _ => file_line(&self.build_src(), line),
        }
    }

    pub(crate) fn note(&mut self, text: impl Into<String>, error: bool) {
        self.notice = Some((text.into(), error));
    }

    /// Writes the visitor's projects and which is open; a failure is
    /// noted once, and the projects stay in memory.
    fn persist(&mut self) {
        if self.held {
            return;
        }
        let text = render(&self.saved, &self.open, &self.history);
        if let Err(e) = self.store.save(&text)
            && self.storage_problem.is_none()
        {
            self.storage_problem = Some(format!(
                "this browser does not keep projects ({e}): they last until the page closes"
            ));
        }
    }

    /// A file name not taken in the open project, from `want`
    /// (`name-2.st`, ... when it is).
    #[must_use]
    pub fn free_file(&self, want: &str) -> String {
        crate::projects::free_file_name(want, |n| self.files.contains_key(n))
    }

    pub(crate) fn free(&self, base: &str) -> String {
        let base: String = base.chars().take(44).collect();
        let taken = |n: &str| self.saved.contains_key(n) || self.examples.contains_key(n);
        if !taken(&base) {
            return base;
        }
        // At most 256 + 64 names are taken, so one of these is free.
        (2..=400)
            .map(|k| format!("{base}-{k}"))
            .find(|n| !taken(n))
            .unwrap_or(base)
    }

    /// Saves the open project, its Structured Text in the one layout
    /// ([`Self::format`]); an example is saved as a copy, which opens.
    pub fn save(&mut self) {
        self.format();
        self.save_as("saved", None);
    }

    /// Puts the open project's edited Structured Text files in the one
    /// layout (`helmsman_iec::tidy`; Nick, 2026-11-11: on save and on
    /// deploy). A file with no edits since it was saved is left as it
    /// is: nothing the visitor did not touch is rewritten. Only spacing,
    /// line breaks and the capitals of keywords change. Returns how many
    /// files it changed.
    pub fn format(&mut self) -> usize {
        let edited: Vec<String> = self
            .files
            .keys()
            .filter(|n| is_st(n) && self.file_dirty(n))
            .cloned()
            .collect();
        let mut changed = 0;
        for (name, text) in &mut self.files {
            if !edited.contains(name) {
                continue;
            }
            let tidy = helmsman_iec::tidy::format(text);
            if tidy != *text {
                *text = tidy;
                changed += 1;
            }
        }
        changed
    }

    /// [`Self::save`], recorded in the project's history as `what`, with
    /// the Agent `page` the change came from when there was one.
    pub fn save_as(&mut self, what: &str, page: Option<&str>) {
        // A change's page goes into the history log too, which is saved
        // with the files below and outlives this revision.
        if let Some(entry) = page.and_then(crate::instruct::log_entry) {
            let mut log = self.log();
            log.push(entry);
            self.log_write(&log);
        }
        let files = Files(self.files.clone());
        if let Err(e) = files.check() {
            self.note(format!("Not saved: {}", e.join("; ")), true);
            return;
        }
        if self.is_example() {
            let name = self.free(&self.open);
            let from = std::mem::replace(&mut self.open, name.clone());
            self.saved.insert(name.clone(), files);
            self.note(
                format!("{from} is a built-in example: saved your copy as {name}."),
                false,
            );
        } else {
            self.saved.insert(self.open.clone(), files);
            self.note(format!("Saved {}.", self.open), false);
        }
        self.record_revision(what, page);
        self.held = false;
        self.persist();
    }

    /// The open project's files as stored, as its next revision.
    fn record_revision(&mut self, what: &str, page: Option<&str>) {
        let Some(files) = self.saved.get(&self.open) else {
            return;
        };
        let files: BTreeMap<String, String> = files
            .0
            .iter()
            .filter(|(n, _)| !helmsman_project::agent::is_agent_file(n))
            .map(|(n, t)| (n.clone(), t.clone()))
            .collect();
        let revs = self.history.entry(self.open.clone()).or_default();
        let n = revs.last().map_or(1, |r| r.n + 1);
        revs.push(SimRevision {
            n,
            at_ms: wall_ms(),
            by: "you".into(),
            what: what.chars().take(200).collect(),
            page: page.map(|p| {
                helmsman_project::agent::sanitize(p)
                    .chars()
                    .take(16 * 1024)
                    .collect()
            }),
            files,
        });
        if revs.len() > MAX_SIM_REVISIONS {
            let extra = revs.len() - MAX_SIM_REVISIONS;
            revs.drain(..extra);
        }
    }

    /// The open project's history log, oldest first: what was asked of
    /// each file, why, and how it came out (`instruct::log_entry` pages),
    /// with a summary where older entries were written up. Kept in the
    /// project's `agent.md` (`helmsman_project::agent`: saved and zipped
    /// with the project, in no revision), so it is still there when the
    /// revisions it tells of are gone: a browser keeps
    /// [`MAX_SIM_REVISIONS`]. A project from before the log has the pages
    /// of the revisions it still holds.
    #[must_use]
    pub fn log(&self) -> Vec<String> {
        let kept: Vec<String> = self
            .files
            .get(helmsman_project::AGENT)
            .map(|t| helmsman_project::agent::parse(t))
            .unwrap_or_default()
            .into_iter()
            .filter_map(|p| crate::instruct::log_entry(&p.answer))
            .collect();
        if !kept.is_empty() {
            return kept;
        }
        self.revisions()
            .iter()
            .filter_map(|r| r.page.as_deref().and_then(crate::instruct::log_entry))
            .collect()
    }

    /// Writes `log` as the open project's history log, into its files and
    /// into what is stored of it (the log is no edit: it never makes the
    /// project unsaved).
    fn log_write(&mut self, log: &[String]) {
        let pages: Vec<helmsman_project::agent::Page> = log
            .iter()
            .map(|e| helmsman_project::agent::Page {
                // A heading for someone reading agent.md; the entry is the answer.
                question: e.lines().next().unwrap_or_default().chars().take(80).collect(),
                asked: String::new(),
                answer: e.clone(),
            })
            .collect();
        let text = helmsman_project::agent::render(&pages);
        self.files.insert(helmsman_project::AGENT.into(), text.clone());
        if let Some(saved) = self.saved.get_mut(&self.open) {
            saved.0.insert(helmsman_project::AGENT.into(), text);
        }
    }

    /// The summary `page`, asked for with `ask`, takes the place of the
    /// log entries it covers (`instruct::summarised`), and the log is
    /// stored.
    pub fn log_summarise(&mut self, ask: &crate::instruct::Compact, page: &str) {
        if self.is_example() {
            return;
        }
        let log = crate::instruct::summarised(&self.log(), ask, page);
        self.log_write(&log);
        self.persist();
    }

    /// The open project's revisions, oldest first.
    #[must_use]
    pub fn revisions(&self) -> &[SimRevision] {
        self.history.get(&self.open).map_or(&[], Vec::as_slice)
    }

    /// The open project's files back to revision `n`, saved as a new
    /// revision. Whether there was such a revision.
    pub fn restore(&mut self, n: u32) -> bool {
        let Some(rev) = self.revisions().iter().find(|r| r.n == n).cloned() else {
            return false;
        };
        let agent = self.files.get(helmsman_project::AGENT).cloned();
        self.files = rev.files;
        if let Some(a) = agent {
            self.files.insert(helmsman_project::AGENT.into(), a);
        }
        self.current = self
            .files
            .keys()
            .find(|f| *f == "main.st")
            .or_else(|| self.files.keys().find(|f| file_name(f) == Some(FileKind::St)))
            .cloned()
            .unwrap_or_default();
        self.save_as(&format!("restored revision {n}"), None);
        true
    }

    /// The open project's shared diagram layout (`""`: none), as edited.
    #[must_use]
    pub fn layout(&self) -> &str {
        self.files
            .get(helmsman_project::LAYOUT)
            .map_or("", String::as_str)
    }

    /// Why the open project cannot keep a default layout, if it cannot.
    ///
    /// # Errors
    /// It is a built-in example.
    pub fn can_save_layout(&self) -> Result<(), String> {
        if self.is_example() {
            return Err(
                "A built-in example is read-only: Save your own copy first, then save its layout.".into(),
            );
        }
        Ok(())
    }

    /// Saves `text` as the open project's shared diagram layout, that one
    /// file alone (other edits stay unsaved). Whether it was saved.
    pub fn save_layout(&mut self, text: &str) -> bool {
        if let Err(e) = self.can_save_layout() {
            self.note(e, true);
            return false;
        }
        if let Err(e) = helmsman_project::check_file(helmsman_project::LAYOUT, text.as_bytes()) {
            self.note(format!("The layout was not saved: {e}"), true);
            return false;
        }
        let mut stored = self.base().cloned().unwrap_or_default();
        stored.0.insert(helmsman_project::LAYOUT.into(), text.to_string());
        if let Err(e) = stored.check() {
            self.note(format!("The layout was not saved: {}", e.join("; ")), true);
            return false;
        }
        self.files
            .insert(helmsman_project::LAYOUT.into(), text.to_string());
        self.saved.insert(self.open.clone(), stored);
        self.note(
            format!("Saved this arrangement as {}'s default layout.", self.open),
            false,
        );
        self.held = false;
        self.persist();
        true
    }

    /// A new project with a starter program, opened.
    pub fn create(&mut self, name: &str, from: Option<&str>) {
        if !project_name(name) {
            self.note(
                format!("{name:?} is not a project name: 1 to 48 of a-z 0-9 _ -"),
                true,
            );
            return;
        }
        if self.exists(name) {
            self.note(format!("{name} already exists."), true);
            return;
        }
        let files = match from {
            Some(f) if f == self.open => Files(self.files.clone()),
            Some(f) => match self.saved.get(f).or_else(|| self.examples.get(f)) {
                Some(files) => files.clone(),
                None => return,
            },
            None => Files(BTreeMap::from([("main.st".to_string(), STARTER.to_string())])),
        };
        self.saved.insert(name.to_string(), files);
        self.held = false;
        self.open_project(name);
        self.note(format!("Made {name}."), false);
    }

    /// Puts `files` in as project `name`, quietly (a copy the account
    /// sent, `crate::account_sync`): replacing what was stored under it.
    /// The open project's editor takes it only when it holds no edits.
    /// Refused (`false`, nothing changed) when the store could not take
    /// it back ([`storable`]).
    pub fn put_quiet(&mut self, name: &str, files: Files) -> bool {
        if !storable(name, &files) {
            return false;
        }
        if self.saved.contains_key(name) {
            self.gens.done(&[name], &format!("replace {name}"));
        }
        if self.open == name && !self.dirty() {
            self.files.clone_from(&files.0);
            if !self.files.contains_key(&self.current) {
                self.current = self.first_shown();
            }
        }
        self.saved.insert(name.to_string(), files);
        // A held store stays as it was until the person saves.
        self.persist();
        true
    }

    /// Removes project `name` from this browser, quietly (an
    /// organization's copy when its person signs out). The open one is
    /// left for the first example.
    pub fn remove_quiet(&mut self, name: &str) {
        if self.saved.remove(name).is_none() {
            return;
        }
        self.history.remove(name);
        self.gens.done(&[name], &format!("delete {name}"));
        if self.running.as_deref() == Some(name) {
            self.running = None;
        }
        if self.open == name {
            let first = example_project(EXAMPLES[0].src).0;
            self.open_project(&first);
        } else {
            self.persist();
        }
    }

    pub fn rename(&mut self, from: &str, to: &str) {
        if !project_name(to) || self.exists(to) {
            self.note(format!("{to:?} is taken or not a project name."), true);
            return;
        }
        let Some(files) = self.saved.remove(from) else {
            return;
        };
        self.saved.insert(to.to_string(), files);
        self.gens.done(&[from, to], &format!("rename {from} to {to}"));
        if let Some(revisions) = self.history.remove(from) {
            self.history.insert(to.to_string(), revisions);
        }
        if self.open == from {
            to.clone_into(&mut self.open);
        }
        if self.running.as_deref() == Some(from) {
            self.running = Some(to.to_string());
        }
        self.note(format!("Renamed {from} to {to}."), false);
        self.held = false;
        self.persist();
    }

    pub fn delete(&mut self, name: &str) {
        if self.saved.remove(name).is_none() {
            return;
        }
        self.history.remove(name);
        self.gens.done(&[name], &format!("delete {name}"));
        self.held = false;
        if self.running.as_deref() == Some(name) {
            self.running = None;
        }
        self.note(format!("Deleted {name}."), false);
        if self.open == name {
            let first = example_project(EXAMPLES[0].src).0;
            self.open_project(&first);
        } else {
            self.persist();
        }
    }

    pub fn new_file(&mut self, file: &str) {
        self.add_file(file, String::new());
    }

    /// A new file `file` holding `text`, opened; refused with a note when
    /// the name is not a project file's or is taken.
    pub fn add_file(&mut self, file: &str, text: String) {
        if file_name(file).is_none() {
            self.note(
                format!(
                    "{file:?} is not a project file name: {}",
                    helmsman_project::FILE_NAMES
                ),
                true,
            );
            return;
        }
        if self.files.keys().any(|f| f.eq_ignore_ascii_case(file)) {
            self.note(format!("{file} already exists."), true);
            return;
        }
        self.files.insert(file.to_string(), text);
        file.clone_into(&mut self.current);
    }

    pub fn rename_file(&mut self, from: &str, to: &str) {
        // As the box has it: a name differing only by case is taken.
        if file_name(to).is_none() || self.files.keys().any(|f| f.eq_ignore_ascii_case(to)) {
            self.note(format!("{to:?} is taken or not a project file name."), true);
            return;
        }
        let Some(text) = self.files.remove(from) else {
            return;
        };
        self.files.insert(to.to_string(), text);
        if self.current == from {
            to.clone_into(&mut self.current);
        }
    }

    /// The file to show when none is chosen: main.st, else the first
    /// program file, else the first file that is not a kept one (those
    /// stay shut).
    fn first_shown(&self) -> String {
        self.files
            .keys()
            .find(|f| *f == "main.st")
            .or_else(|| self.files.keys().find(|f| file_name(f) == Some(FileKind::St)))
            .or_else(|| self.files.keys().find(|f| !helmsman_project::kept_name(f)))
            .cloned()
            .unwrap_or_default()
    }

    pub fn delete_file(&mut self, file: &str) {
        if self.files.remove(file).is_some() && self.current == file {
            self.current = self.first_shown();
        }
    }

    /// The open project as a `.zip` (as edited here), and its file name.
    ///
    /// # Errors
    /// The files break a rule (too many, too large).
    pub fn zip(&self) -> Result<(String, Vec<u8>), String> {
        let files = Files(self.files.clone());
        files.check().map_err(|e| e.join("; "))?;
        Ok((format!("{}.zip", self.open), files.to_zip()?))
    }

    /// A file the visitor picked: a `.zip` becomes the project its name
    /// says (a taken name waits for Replace); `.st`, `PLCopen` `.xml` and
    /// Logix `.L5X` (ladder in the converted subset) go into the open
    /// project; anything else is refused, as the box does.
    pub fn upload(&mut self, file: &str, bytes: &[u8]) {
        let ext = file.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
        match ext.as_deref() {
            Some("zip") => match helmsman_project::read_zip(bytes) {
                Ok(files) => {
                    let mut name = slug(file);
                    if !self.saved.contains_key(&name) && self.examples.contains_key(&name) {
                        name = self.free(&name);
                    }
                    if self.saved.contains_key(&name) {
                        self.pending = Some((name.clone(), files));
                        self.note(
                            format!("A project named {name} is already here. Replace it?"),
                            true,
                        );
                    } else {
                        self.install(&name, files);
                    }
                }
                Err(e) => self.note(format!("Upload refused: the archive is refused: {e}"), true),
            },
            Some("st" | "xml" | "l5x") => self.import(file, bytes),
            _ => self.note(
                format!(
                    "{file} was refused: upload takes .zip, .st, .xml (PLCopen TC6) or .L5X (Logix ladder)"
                ),
                true,
            ),
        }
    }

    /// Installs the upload waiting for Replace.
    pub fn replace(&mut self) {
        if let Some((name, files)) = self.pending.take() {
            self.install(&name, files);
        }
        if let Some(i) = self.pending_file.take() {
            self.import_into(&i, true);
        }
    }

    fn install(&mut self, name: &str, files: Files) {
        if self.saved.contains_key(name) {
            self.gens.done(&[name], &format!("replace {name}"));
        }
        self.saved.insert(name.to_string(), files);
        self.held = false;
        self.open_project(name);
        self.note(format!("Uploaded {name}."), false);
    }

    fn import(&mut self, file: &str, bytes: &[u8]) {
        let (stem, ext) = file.rsplit_once('.').unwrap_or((file, ""));
        let target = format!("{stem}.st");
        if file_name(&target) != Some(FileKind::St) {
            self.note(
                format!("{file}: not a project file name (NAME.st, NAME 1 to 64 of A-Z a-z 0-9 _ -)"),
                true,
            );
            return;
        }
        if ext.eq_ignore_ascii_case("l5x") {
            match l5x(file, bytes) {
                Ok((text, scans)) => self.import_into(
                    &Import {
                        file: file.to_string(),
                        target,
                        text,
                        scans,
                    },
                    false,
                ),
                Err(e) => self.note(e, true),
            }
            return;
        }
        let text = match helmsman_project::check_text(bytes) {
            Ok(t) => t.to_string(),
            Err(e) => {
                self.note(format!("{file} was refused: {e}"), true);
                return;
            }
        };
        let text = if ext.eq_ignore_ascii_case("xml") {
            match helmsman_iec::plcopen::lower(&text) {
                Ok(l) => l.st().to_string(),
                Err(diags) => {
                    let lines: Vec<String> = diags.iter().take(5).map(ToString::to_string).collect();
                    self.note(
                        format!("{file} is not a PLCopen project this reads: {}", lines.join("; ")),
                        true,
                    );
                    return;
                }
            }
        } else {
            text
        };
        self.import_into(
            &Import {
                file: file.to_string(),
                target,
                text,
                scans: Vec::new(),
            },
            false,
        );
    }

    /// Puts `i` into the open project as the box's import does: a name
    /// that differs only by case from one there is refused, and a name
    /// that is taken waits for Replace (`replace`: it was asked for).
    fn import_into(&mut self, i: &Import, replace: bool) {
        let taken = self
            .files
            .keys()
            .find(|f| f.eq_ignore_ascii_case(&i.target))
            .cloned();
        if let Some(other) = taken {
            if other != i.target {
                self.note(format!("{other} exists; names differ only by case."), true);
                return;
            }
            if !replace {
                self.note(
                    format!("{} already has that file ({}). Replace it?", self.open, i.target),
                    true,
                );
                self.pending_file = Some(i.clone());
                return;
            }
        }
        self.files.insert(i.target.clone(), i.text.clone());
        self.current.clone_from(&i.target);
        // The task rates, as the box writes them.
        let mut said = format!("Imported {} into {} as {}.", i.file, self.open, i.target);
        if !i.scans.is_empty() {
            let settings = helmsman_project::SETTINGS;
            let had = self.files.get(settings).cloned().unwrap_or_default();
            let (text, notes) = helmsman_project::settings::set_scans(&had, &i.scans);
            if text != had {
                self.files.insert(settings.to_string(), text);
                said.push_str(" Its task rates are in project.settings.");
            }
            for n in notes {
                said.push(' ');
                said.push_str(&n);
                said.push('.');
            }
        }
        self.note(said, false);
    }
}

/// An L5X export as the box imports it (helmsman-plc's `api/projects.rs`):
/// ladder in the converted subset becomes Structured Text
/// ([`helmsman_iec::ladder::convert`]); anything else refuses the whole
/// file, every problem with its rung (the first 20, then how many more).
fn l5x(file: &str, bytes: &[u8]) -> Result<(String, Vec<(String, u32)>), String> {
    let text = std::str::from_utf8(bytes).map_err(|_| format!("{file}: not UTF-8"))?;
    let converted = helmsman_iec::ladder::convert(text).map_err(|r| {
        let mut lines: Vec<String> = r.problems.iter().take(20).map(ToString::to_string).collect();
        if r.total > lines.len() {
            lines.push(format!("and {} more", r.total - lines.len()));
        }
        format!("{file} is not converted: {}", lines.join("; "))
    })?;
    helmsman_project::check_text(converted.st.as_bytes()).map_err(|e| format!("{file} was refused: {e}"))?;
    Ok((converted.st, converted.scans))
}

fn render(
    saved: &BTreeMap<String, Files>,
    open: &str,
    history: &BTreeMap<String, Vec<SimRevision>>,
) -> String {
    json!({
        "format": FORMAT,
        "open": open,
        "projects": saved.iter().map(|(n, f)| (n.clone(), json!(f.0))).collect::<serde_json::Map<_, _>>(),
        "history": history
            .iter()
            .filter(|(n, _)| saved.contains_key(*n))
            .map(|(n, r)| (n.clone(), Json::Array(r.iter().map(SimRevision::json).collect())))
            .collect::<serde_json::Map<_, _>>(),
    })
    .to_string()
}

/// Whether project `name` with `files` may be kept in the store: what
/// [`parse`] takes back. Anything written quietly is held to it too.
#[must_use]
pub fn storable(name: &str, files: &Files) -> bool {
    project_name(name) && files.check_buildable().is_ok()
}

/// What [`render`] wrote, each project held to the rules (one that breaks
/// them is dropped, not trusted).
type Parsed = (
    BTreeMap<String, Files>,
    Option<String>,
    BTreeMap<String, Vec<SimRevision>>,
);

/// What `text` holds, and how many projects and revisions in it were left
/// out because they did not read or broke a rule; `None`: not in this
/// format at all.
fn parse(text: &str) -> Option<(Parsed, usize)> {
    let j: Json = serde_json::from_str(text).ok()?;
    if j["format"] != FORMAT {
        return None;
    }
    let mut left_out = 0;
    let mut out = BTreeMap::new();
    for (name, files) in j["projects"].as_object()? {
        let Some(files) = files.as_object() else {
            left_out += 1;
            continue;
        };
        let read = Files(
            files
                .iter()
                .filter_map(|(f, t)| Some((f.clone(), t.as_str()?.to_string())))
                .collect(),
        );
        if read.0.len() == files.len() && storable(name, &read) {
            out.insert(name.clone(), read);
        } else {
            left_out += 1;
        }
    }
    let mut history = BTreeMap::new();
    if let Some(h) = j["history"].as_object() {
        for (name, revs) in h {
            if !out.contains_key(name) {
                continue;
            }
            let all = revs.as_array().map_or(&[][..], Vec::as_slice);
            let mut revs: Vec<SimRevision> = all.iter().filter_map(SimRevision::parse).collect();
            left_out += all.len() - revs.len();
            revs.sort_by_key(|r| r.n);
            if revs.len() > MAX_SIM_REVISIONS {
                let extra = revs.len() - MAX_SIM_REVISIONS;
                revs.drain(..extra);
            }
            history.insert(name.clone(), revs);
        }
    }
    Some(((out, j["open"].as_str().map(str::to_string), history), left_out))
}
