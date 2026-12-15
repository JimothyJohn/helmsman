//! Projects in the Editor, the same on a box (`box_projects`) and in the
//! simulation (`sim_projects`), as docs/UI.md lays them out: the "Files"
//! sidebar (the projects, which one runs, the open project's files, new,
//! copy, rename and delete), and what the header asks of whichever is
//! open ([`Workspace`]: the project's name and dirty marker, Save, Deploy,
//! Upload, Download).
//!
//! Nothing here talks to a box or to storage: the sidebar answers with an
//! [`Act`], and the view carries it out.

use eframe::egui::{self, Color32, Key, Modifiers, RichText, Vec2};

use crate::editor::Chrome;
use crate::glyphs;
use crate::st_view::TAP;
use crate::theme::theme;
use crate::tips::Tip;

const RED: Color32 = Color32::from_rgb(255, 110, 100);

/// How much a [`Diag`] matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Severity {
    /// Stops the build.
    #[default]
    Error,
    /// Listed beside the code and never stops a save, a build or a deploy
    /// (unless the box says it is [`Diag::blocking`]).
    Warning,
}

/// A problem in a project: which file, where, and why. An error is a
/// compile error; a warning is something the checker or the build has
/// to say that does not stop the build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diag {
    pub file: String,
    pub line: u32,
    pub col: u32,
    pub message: String,
    pub severity: Severity,
    /// A stable name for the rule that raised it, when it has one (the
    /// lints will).
    pub id: Option<String>,
    /// A warning that holds a deploy like an error (the lints that block,
    /// when no pragma overrides them).
    pub blocking: bool,
}

impl Diag {
    /// A compile error at `file:line:col`.
    #[must_use]
    pub fn error(file: impl Into<String>, line: u32, col: u32, message: impl Into<String>) -> Self {
        Self {
            file: file.into(),
            line,
            col,
            message: message.into(),
            severity: Severity::Error,
            id: None,
            blocking: false,
        }
    }

    /// A warning at `file:line:col`.
    #[must_use]
    pub fn warning(file: impl Into<String>, line: u32, col: u32, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Warning,
            ..Self::error(file, line, col, message)
        }
    }

    /// Whether it is a warning.
    #[must_use]
    pub fn is_warning(&self) -> bool {
        self.severity == Severity::Warning
    }

    /// `main.st:3:5  expected ;`, or for a warning
    /// `warning  main.st:3:5  RETAIN here is not kept yet`: the word, not
    /// only the colour, tells it from an error.
    #[must_use]
    pub fn label(&self) -> String {
        let at = format!("{}:{}:{}  {}", self.file, self.line, self.col, self.message);
        match (self.is_warning(), &self.id) {
            (false, _) => at,
            (true, None) => format!("warning  {at}"),
            (true, Some(id)) if self.blocking => format!("warning {id} (holds the deploy)  {at}"),
            (true, Some(id)) => format!("warning {id}  {at}"),
        }
    }
}

/// The errors (or, with `warnings`, the warnings) among `diags` in
/// `file`, as the editor marks them: `(line, column)`.
#[must_use]
pub fn marks_in(diags: &[Diag], file: &str, warnings: bool) -> Vec<(u32, u32)> {
    diags
        .iter()
        .filter(|d| d.file == file && d.is_warning() == warnings)
        .map(|d| (d.line, d.col))
        .collect()
}

/// A project as the sidebar lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRow {
    pub name: String,
    /// It is what runs (on a box: the last deployed and still current;
    /// in the simulation: deployed in this page).
    pub running: bool,
    /// The list it is under.
    pub group: Group,
}

impl ProjectRow {
    /// A built-in project: read-only, copied to edit.
    #[must_use]
    pub fn example(&self) -> bool {
        self.group == Group::FirstSteps
    }
}

/// The sidebar's lists of projects, in the order they show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    /// The person's own.
    Mine,
    /// Programs an organization shared with the person as its guest
    /// (`crate::account_sync`): theirs to open and change, not to rename
    /// or delete.
    Shared,
    /// The built-in examples, always in view: a click asks for a name and
    /// makes the person's own copy.
    FirstSteps,
}

/// What the sidebar asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    OpenProject(String),
    OpenFile(String),
    NewProject(String),
    CopyProject {
        from: String,
        to: String,
    },
    /// A new project from a built-in machine or template.
    FromStarter {
        from: String,
        to: String,
    },
    RenameProject {
        from: String,
        to: String,
    },
    DeleteProject(String),
    NewFile(String),
    RenameFile {
        from: String,
        to: String,
    },
    DeleteFile(String),
    /// A file's text to the sidebar's clipboard (right-click › Copy).
    CopyFile(String),
    /// Deploy the open project, as File › Deploy (right-click a file ›
    /// Deploy; Nick, 2026-11-05).
    Deploy,
    /// A copy of a file beside it, under a free name (right-click ›
    /// Duplicate).
    DuplicateFile(String),
    /// The clipboard's file into the open project under a free name
    /// (right-click › Paste); works across projects.
    PasteFile {
        name: String,
        text: String,
    },
    /// The Agent's answer as a new project (a PROGRAM) or a new file in
    /// the open project, named after what it declares; `save`: the open
    /// project's unsaved edits are saved first, else dropped.
    UseAnswer {
        name: String,
        text: String,
        save: bool,
    },
    /// Show revision n of the open project's details (the History tab).
    ShowRevision(u32),
}

/// Where the projects are kept: what the tab's header names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// The page's own storage in this browser.
    Browser,
    /// The device the page is connected to.
    Box,
}

impl Place {
    /// The tab's header.
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Browser => "Files in this browser",
            Self::Box => "Files on the box",
        }
    }

    const fn tip(self) -> &'static str {
        match self {
            Self::Browser => {
                "Your programs are kept in this browser, on this computer. Download a project to keep a copy elsewhere."
            }
            Self::Box => "Your programs are kept on the box itself, so they stay when this page closes.",
        }
    }
}

/// What the sidebar shows.
pub struct Listing<'a> {
    /// Where the projects are kept.
    pub place: Place,
    pub projects: &'a [ProjectRow],
    pub open: Option<&'a str>,
    /// The open project's files, each with whether it has unsaved edits.
    pub files: Vec<(String, bool)>,
    pub current: Option<&'a str>,
    /// Whether this page may write, or why not.
    pub write: Result<(), String>,
    /// The open project has unsaved edits (opening another asks first).
    pub dirty: bool,
    /// Offer the built-in machines and templates to start a project from
    /// (a box; the simulation lists them as projects).
    pub starters: bool,
    /// The open project is the one running: its `main.st` is marked.
    pub running: bool,
    /// Whether the open project may be deployed now, or why not.
    pub deploy: Result<(), String>,
}

/// Why a kept file is greyed.
pub const KEPT_TIP: &str = "Helmsman does not use this file. It stays with the project and is never built or run. It cannot be opened or edited here; right-click to delete it.";

/// Which name the sidebar's text field is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Naming {
    NewProject,
    CopyProject(String),
    FromStarter(String),
    RenameProject(String),
    NewFile,
    RenameFile(String),
}

/// The row last clicked in the sidebar: what the Delete key is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Picked {
    Project(String),
    /// A file, with the project it was clicked in.
    File {
        project: String,
        file: String,
    },
    /// What was picked is deleted or renamed: the key has no target until
    /// a row is clicked, and does not fall back to the open project.
    Gone,
}

/// The sidebar's own state: a name being typed, a delete being confirmed.
#[derive(Debug, Default)]
pub struct FilesUi {
    pub naming: Option<Naming>,
    pub input: String,
    /// A question with the page's answer pending, asked in the middle of
    /// the screen ([`Self::confirm_ui`]).
    pub confirm: Option<Act>,
    /// The project or file last clicked; the Delete key deletes it (or
    /// the open project when nothing was clicked yet). Once it is deleted
    /// or renamed, or its project is left, the key does nothing.
    pub picked: Option<Picked>,
    /// The earlier iterations (`vN.st`) are unfolded.
    pub earlier_open: bool,
    /// The file last copied (name, text): the app's own, not the
    /// system's, so a paste works in any open project here.
    pub clipboard: Option<(String, String)>,
    /// The name popup just opened: its field takes the keyboard.
    pub focus_name: bool,
    /// A line under a project's row, by project (the simulation signed in
    /// to an account: whose it is, whether it is saved there).
    pub notes: std::collections::BTreeMap<String, String>,
    /// The name a project's row shows, by project, where it is not the
    /// project's own (a program in the account keeps its own name; this
    /// browser stores it under one a file name can hold).
    pub titles: std::collections::BTreeMap<String, String>,
}

/// The name the popup uses for what was typed (Nick, 2026-11-24: "let
/// them have spaces"): the ends trimmed and each run of spaces one `_`,
/// since a name is also a folder on the box and part of an address. A
/// project's is lower case as well. Anything else a name cannot hold is
/// left for the page to refuse in its own words.
#[must_use]
pub fn typed_name(typed: &str, project: bool) -> String {
    let name = typed.split_whitespace().collect::<Vec<_>>().join("_");
    if project { name.to_ascii_lowercase() } else { name }
}

/// A file name not taken, from `want`: `want` itself, else `stem-2.ext`,
/// `stem-3.ext`, ... (`taken` says which names are).
#[must_use]
pub fn free_file_name(want: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(want) {
        return want.to_string();
    }
    let (stem, ext) = want.rsplit_once('.').unwrap_or((want, "st"));
    (2..=400)
        .map(|k| format!("{stem}-{k}.{ext}"))
        .find(|n| !taken(n))
        .unwrap_or_else(|| want.to_string())
}

/// A right-click menu's item: whether it was clicked (the menu closes).
/// `tip` shows on hover, enabled or not: when disabled, say why.
fn menu_item(
    ui: &mut egui::Ui,
    chrome: &mut Chrome,
    key: &str,
    text: &str,
    enabled: bool,
    tip: &str,
) -> bool {
    // A fixed floor, not `available_width()`: see editor::menu_item_keyed.
    let b = egui::Button::new(text).min_size(Vec2::new(110.0, TAP * 0.6));
    let r = ui.add_enabled(enabled, b).tip(tip);
    chrome.hit(key, r.rect);
    if r.clicked() {
        ui.close();
        return true;
    }
    false
}

/// The running program's arrow, on hover.
const REDEPLOY_TIP: &str = "Deploys this program again with your latest edits: saves, checks and runs it (Ctrl Shift Enter, File › Deploy).";

/// The → that deploys the open project (`deploy`: whether it may be, or
/// why not), drawn as `key` for the tests. True when pressed.
pub fn deploy_arrow(
    ui: &mut egui::Ui,
    chrome: &mut Chrome,
    key: &str,
    deploy: &Result<(), String>,
    tip: &str,
) -> bool {
    let tip = deploy.as_ref().err().map_or(tip, String::as_str);
    let r = glyphs::button_sized(ui, glyphs::Icon::Deploy, glyphs::ROW, deploy.is_ok(), false, tip);
    chrome.hit(key, r.rect);
    r.clicked()
}

/// A button that is disabled, with why on hover, unless writes are allowed.
fn write_button(ui: &mut egui::Ui, write: &Result<(), String>, text: &str, hint: &str) -> egui::Response {
    let b = egui::Button::new(text).min_size(Vec2::new(0.0, TAP * 0.7));
    match write {
        Ok(()) => ui.add(b).tip(hint),
        Err(why) => ui.add_enabled(false, b).tip(why),
    }
}

impl FilesUi {
    /// The projects, then the open project's files. Returns what was asked.
    pub fn show(&mut self, ui: &mut egui::Ui, l: &Listing<'_>, chrome: &mut Chrome) -> Option<Act> {
        let t = theme(ui);
        let mut act = None;
        // The box's tab has no header (Nick, 2026-11-26): the tab says it.
        if l.place != Place::Box {
            let r = ui
                .add(egui::Label::new(RichText::new(l.place.title()).strong().color(t.fg)).truncate())
                .tip(l.place.tip());
            chrome.hit("files place", r.rect);
        }
        // Your own come first, whether or not there are any.
        let mut shown = Group::Mine;
        let mine = l.projects.iter().filter(|p| p.group == Group::Mine).count();
        group_header(ui, chrome, Group::Mine, mine);
        if mine == 0 && !chrome.files_fold_mine {
            ui.label(RichText::new("No projects yet.").color(t.muted))
                .tip("Right-click the empty space below, or use File › New project.");
        }
        for p in l.projects {
            if p.group != shown {
                shown = p.group;
                let n = l.projects.iter().filter(|q| q.group == shown).count();
                group_header(ui, chrome, shown, n);
            }
            if chrome.files_folded(p.group) {
                continue;
            }
            let open = l.open == Some(p.name.as_str());
            let title = self.titles.get(&p.name);
            let mut text = format!(
                "{} {}",
                if open { "▾" } else { "▸" },
                title.map_or(p.name.as_str(), String::as_str)
            );
            if p.running {
                text.push_str("  ● running");
            }
            let color = if p.running {
                t.ink(crate::st_view::brand::GREEN)
            } else {
                t.fg
            };
            let text = RichText::new(text).color(color);
            let tip = if p.example() {
                let title = example_title(&p.name).unwrap_or(&p.name);
                format!("{title}: click to make your own copy of this example, under a name you choose.")
            } else if p.group == Group::Shared {
                "Shared with you: open it to change it. Right-click to copy it.".into()
            } else if open {
                "Your program, open. Right-click to copy, rename or delete it.".into()
            } else {
                "Your program: click to open it. Right-click to copy, rename or delete it.".into()
            };
            // A cut row's whole name is always in its tip.
            let tip = match title {
                Some(title) => format!("{title}, kept in this browser as {}. {tip}", p.name),
                None if p.example() => tip,
                None => format!("{}. {tip}", p.name),
            };
            let r = if p.running && open {
                // The running program, open: an arrow beside it deploys
                // it again with the latest edits (Nick, 2026-11-08). The
                // name is capped to the room left of the arrow, so a
                // long one cannot widen the pane.
                ui.horizontal(|ui| {
                    let room = ui.available_width() - glyphs::ROW - ui.spacing().item_spacing.x;
                    // A snap leaves the name whole beside the arrow. The label
                    // pads its text by the button padding on both sides.
                    crate::editor::snap_wants(
                        ui,
                        text.clone(),
                        room.max(40.0) - 2.0 * ui.spacing().button_padding.x,
                    );
                    let r = ui
                        .scope(|ui| {
                            ui.set_max_width(room.max(40.0));
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                            ui.selectable_label(open, text).tip(tip.as_str())
                        })
                        .inner;
                    if deploy_arrow(ui, chrome, "deploy arrow", &l.deploy, REDEPLOY_TIP) {
                        act = Some(Act::Deploy);
                    }
                    r
                })
                .inner
            } else {
                // A long name is cut, never wrapped: a wrap leaves the
                // arrow alone on the line above it.
                ui.scope(|ui| {
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                    ui.selectable_label(open, text).tip(tip.as_str())
                })
                .inner
            };
            chrome.hit(format!("project {}", p.name), r.rect);
            if let Some(note) = self.notes.get(&p.name) {
                ui.indent(("note-of", &p.name), |ui| {
                    let n = ui
                        .add(egui::Label::new(RichText::new(note).color(t.muted)).truncate())
                        .tip(note.as_str());
                    chrome.hit(format!("project note {}", p.name), n.rect);
                });
            }
            if p.example() {
                if r.clicked() {
                    let name = free_name(l, &p.name);
                    self.ask(Naming::FromStarter(p.name.clone()), &name);
                }
                if open {
                    ui.indent(("files-of", &p.name), |ui| {
                        self.files_under(ui, l, chrome, &mut act);
                    });
                }
                continue;
            }
            if r.clicked() {
                self.picked = Some(Picked::Project(p.name.clone()));
            }
            if r.clicked() && !open {
                let a = Act::OpenProject(p.name.clone());
                if l.dirty {
                    self.naming = None;
                    self.confirm = Some(a);
                } else {
                    act = Some(a);
                }
            }
            // Right-click a project: copy it, and for one of your own
            // rename or delete it (Nick, 2026-11-01). Rename and Delete
            // live only here and on the Delete key, not as buttons
            // (Nick, 2026-11-02).
            let can_write = l.write.is_ok();
            let mine = !p.example();
            // A program shared with the person is theirs to change, not to
            // rename or delete.
            let own = p.group == Group::Mine;
            let or_why = |tip: &str| match (&l.write, mine, own) {
                (Err(why), _, _) => why.clone(),
                (Ok(()), false, _) => "A built-in example stays as it is: copy it first.".to_string(),
                (Ok(()), true, false) => {
                    "Shared with you: only its organization renames or deletes it.".to_string()
                }
                (Ok(()), true, true) => tip.to_string(),
            };
            r.context_menu(|ui| {
                if menu_item(
                    ui,
                    chrome,
                    "menu copy project",
                    "Copy project…",
                    can_write,
                    l.write
                        .as_ref()
                        .err()
                        .map_or("Copies it under a new name.", String::as_str),
                ) {
                    self.copy_project(&p.name);
                }
                if menu_item(
                    ui,
                    chrome,
                    "menu rename project",
                    "Rename project…",
                    can_write && own,
                    &or_why("Gives the project a new name."),
                ) {
                    self.ask(Naming::RenameProject(p.name.clone()), &p.name);
                }
                if menu_item(
                    ui,
                    chrome,
                    "menu delete project",
                    "Delete project…",
                    can_write && own,
                    &or_why("Deletes the project and all its files, asked first."),
                ) {
                    self.naming = None;
                    self.confirm = Some(Act::DeleteProject(p.name.clone()));
                }
                let paste = self.clipboard.is_some() && can_write && mine;
                let paste_tip = if !mine {
                    "A built-in example stays as it is: copy the project first.".to_string()
                } else if let Err(why) = &l.write {
                    why.clone()
                } else if self.clipboard.is_none() {
                    "Nothing copied yet: right-click a file and Copy.".to_string()
                } else {
                    "Pastes the copied file into this project.".to_string()
                };
                if open
                    && menu_item(ui, chrome, "menu paste", "Paste", paste, &paste_tip)
                    && let Some((name, text)) = self.clipboard.clone()
                {
                    act = Some(Act::PasteFile { name, text });
                }
            });
            if open {
                ui.indent(("files-of", &p.name), |ui| {
                    self.files_under(ui, l, chrome, &mut act);
                });
            }
        }
        if l.starters {
            self.starters_ui(ui, l, chrome);
        }
        if let Some(a) = self.delete_key(ui, l) {
            self.naming = None;
            self.confirm = Some(a);
        }
        if l.write.is_err() {
            self.naming = None;
            if !matches!(self.confirm, Some(Act::OpenProject(_))) {
                self.confirm = None;
            }
        }
        act
    }

    /// The open project's files, under its row (Nick, 2026-11-13: the
    /// project, expanded, shows its files; no separate files section).
    fn files_under(
        &mut self,
        ui: &mut egui::Ui,
        l: &Listing<'_>,
        chrome: &mut Chrome,
        act: &mut Option<Act>,
    ) {
        let t = theme(ui);
        let Some(open) = l.open else { return };
        let is_example = l.projects.iter().any(|p| p.name == open && p.example());
        let can_write = l.write.is_ok() && !is_example;
        let paste_tip = if is_example {
            "A built-in example stays as it is: copy the project first."
        } else if let Err(why) = &l.write {
            why.as_str()
        } else if self.clipboard.is_none() {
            "Nothing copied yet: right-click a file and Copy."
        } else {
            "Pastes the copied file into this project."
        };
        // The program's files, then the earlier iterations folded under
        // one row, newest first (Nick, 2026-11-01).
        let mut earlier: Vec<&(String, bool)> = l
            .files
            .iter()
            .filter(|(f, _)| helmsman_project::iteration_number(f).is_some())
            .collect();
        earlier.sort_by_key(|(f, _)| std::cmp::Reverse(helmsman_project::iteration_number(f)));
        // Requirement tests live behind their rows in the Requirements
        // tab (Nick, 2026-11-05), not here.
        let mut rows: Vec<&(String, bool)> = l
            .files
            .iter()
            .filter(|(f, _)| {
                helmsman_project::iteration_number(f).is_none() && !helmsman_iec::spec::is_test(f)
            })
            .collect();
        if !earlier.is_empty() {
            let arrow = if self.earlier_open { "▾" } else { "▸" };
            let r = ui
                .selectable_label(
                    false,
                    RichText::new(format!("{arrow} earlier ({})", earlier.len())).color(t.muted),
                )
                .tip("Earlier iterations of the program, newest first. Click to show or hide them.");
            chrome.hit("earlier", r.rect);
            if r.clicked() {
                self.earlier_open = !self.earlier_open;
            }
            if self.earlier_open {
                rows.extend(earlier);
            }
        }
        for (f, dirty) in rows {
            // A file this release has no use for (a newer release's) is
            // listed, greyed and shut: it is kept with the project, not
            // opened or edited.
            if helmsman_project::kept_name(f) {
                let r = ui
                    .add(
                        egui::Label::new(RichText::new(f).color(t.muted))
                            .truncate()
                            .sense(egui::Sense::click()),
                    )
                    .tip(KEPT_TIP);
                chrome.hit(format!("file {f}"), r.rect);
                // The row last clicked is this one, which nothing
                // deletes: the Delete key must not fall back on the row
                // clicked before it.
                if r.clicked() {
                    self.picked = Some(Picked::Gone);
                }
                // Its menu removes it and does nothing else: there is
                // nothing here to open, copy or rename.
                let tip = if is_example {
                    "A built-in example stays as it is: copy the project first."
                } else {
                    l.write
                        .as_ref()
                        .err()
                        .map_or("Deletes the file, asked first.", String::as_str)
                };
                r.context_menu(|ui| {
                    if menu_item(ui, chrome, "menu delete", "Delete…", can_write, tip) {
                        self.naming = None;
                        self.confirm = Some(Act::DeleteFile(f.clone()));
                    }
                });
                continue;
            }
            let here = l.current == Some(f.as_str());
            let runs = l.running && f == helmsman_project::MAIN && !l.files.is_empty();
            let text = format!(
                "{f}{}{}",
                if *dirty { " ●" } else { "" },
                if runs { "  · runs" } else { "" }
            );
            let r = ui.selectable_label(here, RichText::new(text)).tip(if runs {
                "The file that runs. Double-click to edit it; right-click for more."
            } else {
                "Click to open, double-click to edit; right-click to deploy, copy, rename or delete."
            });
            chrome.hit(format!("file {f}"), r.rect);
            if r.clicked() {
                self.picked = Some(Picked::File {
                    project: l.open.unwrap_or_default().into(),
                    file: f.clone(),
                });
                if !here {
                    *act = Some(Act::OpenFile(f.clone()));
                }
            }
            // A double click opens the file in the Code tab (Nick,
            // 2026-11-02).
            if r.double_clicked() {
                chrome.show_code();
            }
            // Right-click a file: copy, paste, duplicate, rename, delete
            // (Nick, 2026-11-01: easy copy and paste of files).
            let write_tip = |tip: &'static str| -> &str {
                if is_example {
                    "A built-in example stays as it is: copy the project first."
                } else {
                    l.write.as_ref().err().map_or(tip, String::as_str)
                }
            };
            r.context_menu(|ui| {
                // Deploy first: the step a right-click is most often
                // for (Nick, 2026-11-05). It deploys the project, whose
                // main.st runs, whichever file was clicked.
                if menu_item(
                    ui,
                    chrome,
                    "menu deploy",
                    "Deploy",
                    l.deploy.is_ok(),
                    l.deploy.as_ref().err().map_or(
                        "Saves, checks and runs this project (its main.st), as File › Deploy.",
                        String::as_str,
                    ),
                ) {
                    *act = Some(Act::Deploy);
                }
                ui.separator();
                if menu_item(
                    ui,
                    chrome,
                    "menu copy",
                    "Copy",
                    true,
                    "Copies the file, to paste into this or another project.",
                ) {
                    *act = Some(Act::CopyFile(f.clone()));
                }
                let paste = self.clipboard.is_some() && can_write;
                if menu_item(ui, chrome, "menu paste", "Paste", paste, paste_tip)
                    && let Some((name, text)) = self.clipboard.clone()
                {
                    *act = Some(Act::PasteFile { name, text });
                }
                if menu_item(
                    ui,
                    chrome,
                    "menu duplicate",
                    "Duplicate",
                    can_write,
                    write_tip("Makes a copy of the file beside it."),
                ) {
                    *act = Some(Act::DuplicateFile(f.clone()));
                }
                if menu_item(
                    ui,
                    chrome,
                    "menu rename",
                    "Rename…",
                    can_write,
                    write_tip("Gives the file a new name."),
                ) {
                    self.ask(Naming::RenameFile(f.clone()), f);
                }
                if menu_item(
                    ui,
                    chrome,
                    "menu delete",
                    "Delete…",
                    can_write,
                    write_tip("Deletes the file, asked first (Delete key)."),
                ) {
                    self.naming = None;
                    self.confirm = Some(Act::DeleteFile(f.clone()));
                }
            });
        }
        if !is_example {
            let r = write_button(ui, &l.write, "New file", "Adds a new .st file to this project.");
            chrome.hit("new file", r.rect);
            if r.clicked() {
                self.ask(Naming::NewFile, ".st");
            }
        }
    }

    /// The Delete key (Backspace on a Mac keyboard) with the pane up and
    /// no text field focused: what to delete, asked first. The file or
    /// project last clicked; with nothing clicked, the open project. A
    /// built-in example is never offered (Nick, 2026-11-02).
    fn delete_key(&mut self, ui: &egui::Ui, l: &Listing<'_>) -> Option<Act> {
        if l.write.is_err() || self.naming.is_some() || self.confirm.is_some() {
            return None;
        }
        if ui.memory(|m| m.focused().is_some()) {
            return None;
        }
        let pressed = ui.input_mut(|i| {
            i.consume_key(Modifiers::NONE, Key::Delete) || i.consume_key(Modifiers::NONE, Key::Backspace)
        });
        if !pressed {
            return None;
        }
        let mine = |name: &str| l.projects.iter().any(|p| p.name == name && !p.example());
        let open_mine = l.open.filter(|o| mine(o));
        // A shared program is not the person's to delete.
        let own = |name: &str| {
            l.projects
                .iter()
                .any(|p| p.name == name && p.group == Group::Mine)
        };
        match &self.picked {
            Some(Picked::File { project, file }) => (open_mine == Some(project.as_str())
                && l.files.iter().any(|(n, _)| n == file))
            .then(|| Act::DeleteFile(file.clone())),
            Some(Picked::Project(p)) => own(p).then(|| Act::DeleteProject(p.clone())),
            Some(Picked::Gone) => None,
            None => l.open.filter(|o| own(o)).map(|o| Act::DeleteProject(o.into())),
        }
    }

    /// The examples on a box (the simulation lists them with the
    /// projects): a click asks for the new program's name.
    fn starters_ui(&mut self, ui: &mut egui::Ui, l: &Listing<'_>, chrome: &mut Chrome) {
        let t = theme(ui);
        ui.add_space(4.0);
        ui.label(RichText::new("Examples").strong().color(t.muted))
            .tip("Short programs that teach one thing each. Click one to make it a program of your own on this box.");
        for e in &crate::playground::EXAMPLES {
            let (name, _) = crate::sim_projects::example_project(e.src);
            let r = write_button(
                ui,
                &l.write,
                e.name,
                "makes your own copy of this example, under a name you choose",
            );
            chrome.hit(format!("starter {name}"), r.rect);
            if r.clicked() {
                let free = free_name(l, &name);
                self.ask(Naming::FromStarter(name), &free);
            }
        }
    }

    fn ask(&mut self, n: Naming, start: &str) {
        self.naming = Some(n);
        self.input = start.into();
        self.confirm = None;
        self.focus_name = true;
    }

    /// Asks for a new, empty project's name (File › New project, or a
    /// right-click on the pane's blank space).
    pub fn new_project(&mut self) {
        self.ask(Naming::NewProject, "");
    }

    /// Asks for the name of a copy of `project` (File › Copy project, or
    /// a right-click on the project).
    pub fn copy_project(&mut self, project: &str) {
        self.ask(Naming::CopyProject(project.into()), &format!("{project}-copy"));
    }

    /// The pane's blank space under everything else: a right-click there
    /// offers a new project, and a paste when the clipboard has a file
    /// (`can_paste`). Returns what was asked.
    pub fn blank_menu(
        &mut self,
        ui: &mut egui::Ui,
        chrome: &mut Chrome,
        write: &Result<(), String>,
        can_paste: bool,
    ) -> Option<Act> {
        // What is left of the view (the pane scrolls: its own height is
        // unbounded), at least a tap.
        let left = (ui.clip_rect().bottom() - ui.cursor().top()).max(TAP);
        let size = Vec2::new(ui.available_width(), left);
        let r = ui.allocate_response(size, egui::Sense::click());
        chrome.hit("files blank", r.rect);
        // Space to right-click, not a button: the menu pointer, not the finger.
        if r.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ContextMenu);
        }
        let mut act = None;
        r.context_menu(|ui| {
            if menu_item(
                ui,
                chrome,
                "menu new project",
                "New project…",
                write.is_ok(),
                write
                    .as_ref()
                    .err()
                    .map_or("Starts an empty project.", String::as_str),
            ) {
                self.new_project();
            }
            let paste = can_paste && write.is_ok() && self.clipboard.is_some();
            let paste_tip = if let Err(why) = write {
                why.as_str()
            } else if !can_paste {
                "Open a project of your own to paste into."
            } else if self.clipboard.is_none() {
                "Nothing copied yet: right-click a file and Copy."
            } else {
                "Pastes the copied file into the open project."
            };
            if menu_item(ui, chrome, "menu paste", "Paste", paste, paste_tip)
                && let Some((name, text)) = self.clipboard.clone()
            {
                act = Some(Act::PasteFile { name, text });
            }
        });
        act
    }

    /// The name asked for (new project, a copy, a rename, a new file) as
    /// a box in the middle of the screen over a dimmed page, whichever
    /// tab is up (Nick, 2026-11-05: the New project prompt a popup, not
    /// a field in the side panel). Enter or OK uses the name; Cancel or
    /// Escape leaves things as they are; a click outside does nothing
    /// ([`crate::theme::escaped`]). The view
    /// draws it each frame after the Editor; returns what was asked.
    pub fn naming_ui(&mut self, ctx: &egui::Context, chrome: &mut Chrome) -> Option<Act> {
        let n = self.naming.clone()?;
        let what = match &n {
            Naming::NewProject => "New project".to_string(),
            Naming::CopyProject(p) => format!("Copy {p} as"),
            Naming::FromStarter(p) => format!(
                "Name your program (from the {} example)",
                example_title(p).unwrap_or(p)
            ),
            Naming::RenameProject(p) => format!("Rename {p} to"),
            Naming::NewFile => "New file".to_string(),
            Naming::RenameFile(f) => format!("Rename {f} to"),
        };
        let hint = match &n {
            Naming::NewFile | Naming::RenameFile(_) => "NAME.st",
            _ => "a-z 0-9 _ -",
        };
        let project = !matches!(n, Naming::NewFile | Naming::RenameFile(_));
        let mut ok = false;
        let mut cancel = false;
        let m = crate::theme::near_pointer(ctx, "files-name").show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.label(RichText::new(what).strong().size(16.0));
            ui.add_space(8.0);
            let t = ui
                .add(
                    egui::TextEdit::singleline(&mut self.input)
                        .hint_text(hint)
                        .desired_width(f32::INFINITY),
                )
                .tip(format!(
                    "The name ({hint}). A space is saved as _{}. Enter confirms.",
                    if project {
                        " and capitals as small letters"
                    } else {
                        ""
                    }
                ));
            chrome.hit("name", t.rect);
            if std::mem::take(&mut self.focus_name) {
                t.request_focus();
            }
            let enter = t.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let tall = Vec2::new(0.0, TAP * 0.7);
                let yes = ui
                    .add(egui::Button::new(RichText::new("OK").strong()).min_size(tall))
                    .tip("Uses this name (Enter).");
                chrome.hit("name ok", yes.rect);
                let no = ui
                    .add(egui::Button::new("Cancel").min_size(tall))
                    .tip("Leaves things as they are (Escape).");
                chrome.hit("name cancel", no.rect);
                ok = yes.clicked() || enter;
                cancel = no.clicked();
            });
        });
        chrome.hit("name form", m.response.rect);
        // OK first: the click that pressed it also reads as a click on
        // the modal's backdrop, which would otherwise shut the question.
        if ok {
            self.naming = None;
            let name = typed_name(&self.input, project);
            if name.is_empty() {
                return None;
            }
            if matches!(n, Naming::RenameProject(_) | Naming::RenameFile(_)) {
                self.picked = Some(Picked::Gone);
            }
            return Some(match n {
                Naming::NewProject => Act::NewProject(name),
                Naming::CopyProject(from) => Act::CopyProject { from, to: name },
                Naming::FromStarter(from) => Act::FromStarter { from, to: name },
                Naming::RenameProject(from) => Act::RenameProject { from, to: name },
                Naming::NewFile => Act::NewFile(name),
                Naming::RenameFile(from) => Act::RenameFile { from, to: name },
            });
        }
        if cancel || crate::theme::escaped(&m) {
            self.naming = None;
        }
        None
    }

    /// The pending question ([`Self::confirm`]) as a box in the middle of
    /// the screen over a dimmed page, whichever tab is up: its buttons,
    /// Escape or a click outside answer it (Nick, 2026-11-02: every
    /// confirmation a popup in the centre). The view draws it each frame
    /// after the Editor; returns what was agreed to.
    pub fn confirm_ui(&mut self, ctx: &egui::Context, chrome: &mut Chrome) -> Option<Act> {
        let a = self.confirm.clone()?;
        let (what, verb, stay) = match &a {
            Act::DeleteProject(p) => (format!("Delete project {p} and all its files?"), "Delete", "Keep"),
            Act::DeleteFile(f) => (format!("Delete {f}?"), "Delete", "Keep"),
            Act::OpenProject(p) => (
                format!("The edits here are not saved and are dropped if you open {p}."),
                "Open, drop them",
                "Stay",
            ),
            Act::UseAnswer { name, .. } => (
                format!("The edits here are not saved. Save them before opening {name}, or drop them?"),
                "Save, then open",
                "Stay",
            ),
            _ => return None,
        };
        let mut out = None;
        let m = crate::theme::near_pointer(ctx, "files-confirm").show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.label(RichText::new(what).strong().size(16.0));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let tall = Vec2::new(0.0, TAP * 0.7);
                let yes = ui
                    .add(
                        egui::Button::new(RichText::new(verb).color(crate::theme::theme(ui).ink(RED)))
                            .min_size(tall),
                    )
                    .tip(match &a {
                        Act::DeleteProject(_) | Act::DeleteFile(_) => "Deletes it. There is no undo.",
                        Act::UseAnswer { .. } => "Saves the edits here, then opens the answer's code.",
                        _ => "Opens it. The edits here are lost.",
                    });
                chrome.hit("confirm yes", yes.rect);
                if let Act::UseAnswer { name, text, .. } = &a {
                    let drop = ui
                        .add(egui::Button::new("Drop them, then open").min_size(tall))
                        .tip("Opens the answer's code. The edits here are lost.");
                    chrome.hit("confirm drop", drop.rect);
                    if drop.clicked() {
                        out = Some(Act::UseAnswer {
                            name: name.clone(),
                            text: text.clone(),
                            save: false,
                        });
                        self.confirm = None;
                    }
                }
                let no = ui
                    .add(egui::Button::new(stay).min_size(tall))
                    .tip("Leaves everything as it is (Escape).");
                chrome.hit("confirm no", no.rect);
                if yes.clicked() {
                    if matches!(a, Act::DeleteProject(_) | Act::DeleteFile(_)) {
                        self.picked = Some(Picked::Gone);
                    }
                    out = Some(a.clone());
                    self.confirm = None;
                } else if no.clicked() {
                    self.confirm = None;
                }
            });
        });
        chrome.hit("confirm", m.response.rect);
        if m.should_close() {
            self.confirm = None;
        }
        out
    }
}

/// The problems, errors in red and warnings in the warning colour with
/// the word `warning` in front, each a link to its file and line. Returns
/// the one clicked.
pub fn diags_ui(ui: &mut egui::Ui, diags: &[Diag], chrome: &mut Chrome) -> Option<Diag> {
    let mut out = None;
    for (k, d) in diags.iter().enumerate() {
        let (color, tip) = if d.is_warning() {
            (
                crate::st_view::brand::WARN,
                "A warning: the project still builds and deploys. Opens the file at this line.",
            )
        } else {
            (RED, "Opens the file at this line.")
        };
        let r = ui
            .add(
                egui::Label::new(RichText::new(d.label()).color(crate::theme::theme(ui).ink(color)))
                    .sense(egui::Sense::click()),
            )
            .tip(tip);
        chrome.hit(format!("diag {k}"), r.rect);
        if r.clicked() {
            out = Some(d.clone());
        }
    }
    out
}

/// The log line for the warnings among `diags`, or none when there are
/// none: how many, that they never stop a deploy, and the first few.
#[must_use]
pub fn warning_summary(diags: &[Diag]) -> Option<String> {
    let warned: Vec<&Diag> = diags.iter().filter(|d| d.is_warning()).collect();
    if warned.is_empty() {
        return None;
    }
    let shown: Vec<String> = warned
        .iter()
        .take(5)
        .map(|d| format!("{}:{}  {}", d.file, d.line, d.message))
        .collect();
    let more = warned.len().saturating_sub(shown.len());
    let tail = if more > 0 {
        format!(" · and {more} more")
    } else {
        String::new()
    };
    Some(format!(
        "{} warning(s), which do not stop a deploy: {}{tail}",
        warned.len(),
        shown.join(" · ")
    ))
}

/// What the header asks of the open project, wherever it lives.
pub trait Workspace {
    /// Whether it has edits not saved.
    fn dirty(&self) -> bool;
    /// Whether this page may write (save, deploy, upload), or why not.
    fn writable(&self) -> Result<(), String>;
    fn save(&mut self);
    fn deploy(&mut self);
    /// A save or deploy is on its way.
    fn busy(&self) -> bool;
    /// A file the user picked: a `.zip` becomes a project, an `.st` or
    /// `.xml` (and, refused on a box with its reason, `.l5x`) goes into
    /// the open project.
    #[cfg_attr(not(any(test, target_arch = "wasm32")), allow(dead_code))]
    fn upload(&mut self, file: &str, bytes: Vec<u8>);
    /// The open project as a `.zip`.
    fn download(&mut self);
    /// File › New project: asks for the name, on the Files tab.
    fn new_project(&mut self, chrome: &mut Chrome);
    /// File › Copy project: asks for the copy's name, on the Files tab.
    fn copy_project(&mut self, chrome: &mut Chrome);
    /// The View menu's layout items (`arrange::menu_items`), acting on
    /// this view's diagram.
    fn layout_menu(&mut self, ui: &mut egui::Ui, chrome: &mut Chrome);
    /// Fits the open diagram to its area again.
    fn zoom_to_fit(&mut self);
    /// Undoes (or redoes) the last edit in the ST editor; whether it did.
    fn undo(&mut self, ctx: &egui::Context, redo: bool) -> bool;
    /// Sends the ST editor to the declaration of the picked block's
    /// variable (Go to definition); whether there was one.
    fn go_to_definition(&mut self, chrome: &mut Chrome) -> bool;
    /// H: the Describe tab's history, at the newest revision with an
    /// exchange (as Back from the live tab).
    fn go_history(&mut self) {}
    /// Lights every read and write of the picked block's variable on the
    /// diagram (Cross references); whether there was one.
    fn cross_references(&mut self) -> bool;
    /// Ctrl F over the diagram: opens its find box (or gives it the
    /// keyboard again); whether there is a diagram to find on.
    fn find_on_diagram(&mut self) -> bool {
        false
    }
    /// The diagram drawn has its find box open and holding the keyboard.
    fn diagram_find_focused(&mut self, _ctx: &egui::Context) -> bool {
        false
    }
    /// Ctrl G / Ctrl Shift G with the diagram's find box holding the
    /// keyboard: steps its matches.
    fn step_diagram_find(&mut self, _by: isize) {}
    /// Sets or clears a breakpoint on the picked block (Shift F9); whether
    /// there was a block to put one on. Only the simulation stops.
    fn toggle_breakpoint(&mut self) -> bool {
        false
    }
    /// Forces the input the picked block reads (Alt Shift F): a BOOL
    /// flips, a number's field takes the keyboard. On a box an engineer's
    /// force; in the simulation the input's switch. Whether it did.
    fn force_picked(&mut self, _ctx: &egui::Context) -> bool {
        false
    }
    /// Opens the picked block instance's diagram (Alt ]); a stopped
    /// simulation then steps one scan. Whether it opened one.
    fn step_into(&mut self) -> bool {
        false
    }
    /// Up one level of the diagram (Alt [); a stopped simulation then
    /// steps one scan. Whether there was a level up.
    fn step_out(&mut self) -> bool {
        false
    }
    /// Releases every force (Alt Shift U); whether there were any.
    fn release_all(&mut self) -> bool {
        false
    }
}

/// The file and line a line of a project build is from: the build is every
/// file under a `(* file NAME *)` line (the box's `project::build`, and the
/// simulation's). `None` before the first such line.
#[must_use]
pub fn file_line(src: &str, line: u32) -> Option<(String, u32)> {
    let mut at = None;
    for (k, l) in src.lines().enumerate().take(line as usize) {
        if let Some(name) = l
            .trim()
            .strip_prefix("(* file ")
            .and_then(|r| r.strip_suffix(" *)"))
        {
            at = Some((name.to_string(), u32::try_from(k + 1).unwrap_or(u32::MAX)));
        }
    }
    let (file, header) = at?;
    (line > header).then(|| (file, line - header))
}

/// A project name from a file the user picked (`Line 3 (copy).zip` →
/// `line-3-copy`): lower case, `a-z 0-9 _ -`, at most 48.
#[must_use]
pub fn slug(file: &str) -> String {
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    let mut out = String::new();
    for c in stem.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let mut out = out.trim_end_matches('-').to_string();
    out.truncate(48);
    if out.is_empty() { "project".into() } else { out }
}

/// An example's title from its project name.
fn example_title(name: &str) -> Option<&'static str> {
    crate::playground::EXAMPLES
        .iter()
        .find(|e| crate::sim_projects::example_project(e.src).0 == name)
        .map(|e| e.name)
}

/// `base`, or `base-2`, `base-3`, ... whichever no project has yet.
fn free_name(l: &Listing<'_>, base: &str) -> String {
    let taken = |n: &str| l.projects.iter().any(|p| p.name == n);
    if !taken(base) {
        return base.to_string();
    }
    // One more name tried than there are projects: one of them is free.
    let last = l.projects.len() + 2;
    (2..=last)
        .map(|k| format!("{base}-{k}"))
        .find(|n| !taken(n))
        .unwrap_or_else(|| format!("{base}-{last}"))
}

/// A list's heading: its name and count, a click folds it or opens it.
fn group_header(ui: &mut egui::Ui, chrome: &mut Chrome, g: Group, count: usize) {
    let t = theme(ui);
    let (title, key, tip) = match g {
        Group::Mine => (
            "My Files",
            "files head mine",
            "The programs you made or copied. Right-click one to copy, rename or delete it.",
        ),
        Group::Shared => (
            "Shared with you",
            "files head shared",
            "Programs an organization shared with you. Changes you save go to that organization's copy.",
        ),
        Group::FirstSteps => (
            "Examples",
            "files head examples",
            "Short programs that teach one thing each. Click one to make your own copy under a name you choose.",
        ),
    };
    let folded = chrome.files_folded(g);
    if g != Group::Mine {
        ui.add_space(4.0);
    }
    let arrow = if folded { "▸" } else { "▾" };
    let how = if folded {
        "Click to show them."
    } else {
        "Click to fold them away."
    };
    let r = ui
        .add(
            egui::Label::new(
                RichText::new(format!("{arrow} {title}  {count}"))
                    .strong()
                    .color(t.muted),
            )
            .truncate()
            .sense(egui::Sense::click()),
        )
        .tip(format!("{tip} {how}"));
    chrome.hit(key, r.rect);
    if r.clicked() {
        chrome.set_files_folded(g, !folded);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_line_maps_back_to_its_file() {
        let src = "(* file a.st *)\nPROGRAM a\nEND_PROGRAM\n(* file b.st *)\nFUNCTION_BLOCK b\n";
        assert_eq!(file_line(src, 1), None, "the header itself");
        assert_eq!(file_line(src, 2), Some(("a.st".into(), 1)));
        assert_eq!(file_line(src, 3), Some(("a.st".into(), 2)));
        assert_eq!(file_line(src, 5), Some(("b.st".into(), 1)));
        assert_eq!(file_line("PROGRAM x\n", 1), None, "not a build");
    }

    #[test]
    fn a_picked_file_names_a_project() {
        assert_eq!(typed_name("  Tank  fill 2 ", true), "tank_fill_2");
        assert_eq!(typed_name("Pump control.st", false), "Pump_control.st");
        assert_eq!(typed_name("a\tb", false), "a_b");
        assert_eq!(typed_name("   ", true), "");
        // What a name cannot hold otherwise is not guessed at.
        assert_eq!(typed_name("tank/fill", true), "tank/fill");
        assert_eq!(slug("Line 3 (copy).zip"), "line-3-copy");
        assert_eq!(slug("conveyor_2.zip"), "conveyor_2");
        assert_eq!(slug("....zip"), "project");
        assert_eq!(slug("ÜBER.zip"), "ber");
        assert!(slug(&"x".repeat(100)).len() <= 48);
    }
}
