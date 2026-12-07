//! The simulation's projects kept in the account (docs/decisions/
//! accounts-and-orgs.md, "Programs"): signed in, the account's home space
//! (`me.home`) holds the true copy and this browser's projects
//! (`crate::sim_projects`) are its cache. Signed out, nothing here runs
//! and the browser's projects are all there is, as before.
//!
//! - **Linked.** Each local project that is a program in the account has
//!   a [`Linked`] record: its space, id, the version last seen and the
//!   hash of the files as they were then. A saved project whose hash moved
//!   is uploaded (`PUT` with `if-match`); a program whose version moved is
//!   downloaded over a local copy that has not changed. Both moved: both
//!   are kept (the local one as a new program named
//!   `<name> (conflict, <date>, <who>)`), and the person is told.
//! - **Never lose work.** A download never lands on an open project with
//!   edits not saved, nor on a copy changed since it was last in step;
//!   a failed upload stays marked "not saved to your account yet" and is
//!   tried again.
//! - **At a sign-in** the projects found in this browser that are not the
//!   account's are offered, each once: bring them in (uploaded to home;
//!   nothing is removed from the browser) or keep them in this browser
//!   only. None is uploaded unasked. Only a project made while the person
//!   is signed in goes to the account by itself.
//! - **Signing out empties the cache.** Every program in step with the
//!   account leaves this browser, the person's own and an organization's
//!   alike, with its link and its author's name. One with changes not in
//!   the account (after one more try to save it) stays, **kept for** its
//!   person ([`Kept`]): never uploaded, offered or linked for anyone else,
//!   and matched to its program again at that person's next sign-in. A
//!   session this browser still holds for someone who is no longer signed
//!   in (it ran out while the page was shut) is ended the same way
//!   ([`AccountSync::settle`]).
//!
//! Plain data: requests go out through [`Accounts::queue`], replies come
//! back through [`AccountSync::receive`]; the store is injected
//! ([`AccountSync::with_store`]) and the clock is the caller's `now_ms`.

use std::collections::{BTreeMap, BTreeSet};

use helmsman_project::Files;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use crate::accounts::{Accounts, Call, Me, Reply, error_message, error_type};
use crate::sim_projects::{SimProjects, Storage};

/// The `localStorage` slot: each person's links, kept per browser.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub const SLOT: &str = "helmsman-canvas/account-sync";
/// Between two reads of the account's list, ms.
pub const LIST_EVERY_MS: u64 = 60_000;
/// Between two looks for saved changes to upload, ms.
const CHECK_EVERY_MS: u64 = 2_000;
/// What a row says while its changes are not in the account.
pub const NOT_SAVED: &str = "not saved to your account yet";

/// A local project that is a program in the account.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Linked {
    pub space: String,
    pub id: String,
    /// The version last in step with this browser.
    pub version: u64,
    /// Its name in the account.
    pub name: String,
    pub author: String,
    pub author_id: String,
    /// `org` or `private`.
    pub visibility: String,
    /// [`hash`] of the local files when they were last in step.
    pub hash: u64,
}

/// One person's links in this browser, while their session lasts.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Person {
    links: BTreeMap<String, Linked>,
    /// The projects the person chose to keep in this browser only.
    declined: BTreeSet<String>,
    /// A session of theirs is under way in this browser.
    session: bool,
    /// How they are shown, while their session lasts.
    shown: String,
    /// The projects found in this browser when the session began: offered,
    /// never uploaded unasked.
    found: BTreeSet<String>,
}

/// A project left in this browser at a sign-out with changes not in the
/// account: whose it is, and the program it came from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    /// The person's id.
    pub person: String,
    /// How they were shown.
    pub shown: String,
    /// The program in their account it is a copy of (`None`: one made
    /// signed in that never reached it).
    pub link: Option<Linked>,
    /// The name it was to have in the account.
    pub name: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    people: BTreeMap<String, Person>,
    /// Local project → whose it is ([`Kept`]).
    kept: BTreeMap<String, Kept>,
    /// A sign-out was begun and has not finished: a page that loads with
    /// it set finishes it before anyone is shown signed in.
    leaving: bool,
}

/// A program as the account lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meta {
    pub id: String,
    pub space: String,
    pub name: String,
    pub version: u64,
    pub visibility: String,
    pub author_id: String,
    pub author: String,
    pub updated_by: String,
}

impl Meta {
    #[must_use]
    pub fn parse(v: &Json) -> Option<Self> {
        let a = &v["author"];
        let author = a["name"]
            .as_str()
            .filter(|n| !n.trim().is_empty())
            .or_else(|| a["email"].as_str())
            .unwrap_or("")
            .to_string();
        Some(Self {
            id: v["id"].as_str()?.to_string(),
            space: v["space"].as_str()?.to_string(),
            name: v["name"].as_str().unwrap_or("").to_string(),
            version: v["version"].as_u64()?,
            visibility: v["visibility"].as_str().unwrap_or("org").to_string(),
            author_id: a["person_id"].as_str().unwrap_or("").to_string(),
            author,
            updated_by: v["updated_by"].as_str().unwrap_or("").to_string(),
        })
    }

    fn linked(&self, hash: u64) -> Linked {
        Linked {
            space: self.space.clone(),
            id: self.id.clone(),
            version: self.version,
            name: self.name.clone(),
            author: self.author.clone(),
            author_id: self.author_id.clone(),
            visibility: self.visibility.clone(),
            hash,
        }
    }
}

/// FNV-1a, 64 bits, of a project's files (names and texts, in order):
/// whether a saved project changed since it was in step.
#[must_use]
pub fn hash(files: &Files) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for (name, text) in &files.0 {
        for b in name.bytes().chain([0]).chain(text.bytes()).chain([0]) {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    h
}

/// A local project name for a program named `name` in the account.
#[must_use]
pub fn local_name(name: &str) -> String {
    let s = crate::projects::slug(&name.replace('.', "-"));
    // A project name starts with a letter or a digit.
    let s = s.trim_start_matches(['_', '-']);
    if s.is_empty() { "program".into() } else { s.into() }
}

/// `base` with `suffix`, the base cut so the whole fits a project name.
#[must_use]
pub fn fit(base: &str, suffix: &str) -> String {
    let room = helmsman_project::NAME_LEN.saturating_sub(suffix.len());
    let mut b = base.to_string();
    b.truncate(room);
    let b = b.trim_end_matches(['-', '_']);
    let b = if b.is_empty() { "program" } else { b };
    format!("{b}{suffix}")
}

/// The first of `base`, `base-2`, `base-3`, … that `taken` does not
/// hold, each cut to a project name's length (`base` is a project name).
#[must_use]
pub fn free_local(base: &str, taken: &dyn Fn(&str) -> bool) -> String {
    (1..1000u32)
        .map(|k| {
            if k == 1 {
                fit(base, "")
            } else {
                fit(base, &format!("-{k}"))
            }
        })
        .find(|n| !taken(n))
        .unwrap_or_else(|| fit(base, "-1000"))
}

/// What happened that the page shows the person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub text: String,
    /// It is a problem.
    pub bad: bool,
    /// The whole of it, where that says more than `text`.
    pub detail: Option<String>,
}

/// The projects kept in the account: see the module.
pub struct AccountSync {
    store: Box<dyn Storage>,
    stored: Stored,
    me: Option<Me>,
    person: Person,
    next_list_ms: u64,
    lists_out: usize,
    listed_once: bool,
    next_check_ms: u64,
    /// Uploads under way: local name → the hash sent.
    inflight: BTreeMap<String, u64>,
    /// Downloads under way: program id → (local name, its listing).
    downloading: BTreeMap<String, (String, Meta)>,
    /// Local name → why its changes are not in the account (tried again).
    failing: BTreeMap<String, String>,
    /// Local name → (the hash refused, why): not tried again until it
    /// changes.
    stopped: BTreeMap<String, (u64, String)>,
    retry_at_ms: u64,
    /// The name a local project is made with in the account (a conflict's
    /// copy); such a project is uploaded whatever the offer said.
    names: BTreeMap<String, String>,
    /// The name a local project is to have in the account, as typed.
    typed: BTreeMap<String, String>,
    /// Local projects renamed while a reply about them was on its way:
    /// old name → new.
    aliases: BTreeMap<String, String>,
    /// Projects the person chose to bring in at this session's offer.
    brought: BTreeSet<String>,
    /// Sessions this browser holds are to be looked at ([`Self::settle`]).
    unsettled: bool,
    /// Programs the page could not open: id → the version that was read.
    /// Not downloaded again until a newer one is listed.
    unreadable: BTreeMap<String, u64>,
    /// The projects offered to bring in (empty: no offer open).
    pub offer: Vec<String>,
    notes: Vec<Note>,
    /// The open project was replaced by the account's copy.
    pub reload: bool,
}

impl std::fmt::Debug for AccountSync {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountSync")
            .field("me", &self.me.as_ref().map(|m| &m.id))
            .field("links", &self.person.links.keys().collect::<Vec<_>>())
            .field("offer", &self.offer)
            .finish_non_exhaustive()
    }
}

impl Default for AccountSync {
    fn default() -> Self {
        Self::new()
    }
}

impl AccountSync {
    /// Kept in this browser's `localStorage` (natively in memory).
    #[must_use]
    pub fn new() -> Self {
        #[cfg(target_arch = "wasm32")]
        let store: Box<dyn Storage> = Box::new(crate::web::LocalSlot(SLOT));
        #[cfg(not(target_arch = "wasm32"))]
        let store: Box<dyn Storage> = Box::new(crate::sim_projects::MemStorage::default());
        Self::with_store(store)
    }

    /// Kept in `store` (tests).
    #[must_use]
    pub fn with_store(store: Box<dyn Storage>) -> Self {
        let stored = store
            .load()
            .ok()
            .flatten()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        Self {
            store,
            stored,
            me: None,
            person: Person::default(),
            next_list_ms: 0,
            lists_out: 0,
            listed_once: false,
            next_check_ms: 0,
            inflight: BTreeMap::new(),
            downloading: BTreeMap::new(),
            failing: BTreeMap::new(),
            stopped: BTreeMap::new(),
            retry_at_ms: 0,
            names: BTreeMap::new(),
            typed: BTreeMap::new(),
            aliases: BTreeMap::new(),
            brought: BTreeSet::new(),
            unsettled: true,
            unreadable: BTreeMap::new(),
            offer: Vec::new(),
            notes: Vec::new(),
            reload: false,
        }
    }

    /// Someone is signed in: their links are read and the list asked for.
    pub fn begin(&mut self, me: Me) {
        self.person = self.stored.people.get(&me.id).cloned().unwrap_or_default();
        self.me = Some(me);
        self.next_list_ms = 0;
        self.lists_out = 0;
        self.listed_once = false;
        self.next_check_ms = 0;
        self.inflight.clear();
        self.downloading.clear();
        self.failing.clear();
        self.stopped.clear();
        self.names.clear();
        self.typed.clear();
        self.aliases.clear();
        self.brought.clear();
        self.unreadable.clear();
        self.offer.clear();
        self.unsettled = true;
    }

    /// Who this is kept for.
    #[must_use]
    pub const fn me(&self) -> Option<&Me> {
        self.me.as_ref()
    }

    /// The same person, read again (`/me`): a domain claim may have moved
    /// their home into an organization, so the next list goes there.
    pub fn refresh(&mut self, me: &Me) {
        if let Some(m) = &mut self.me
            && m.id == me.id
            && *m != *me
        {
            m.clone_from(me);
            self.next_list_ms = 0;
        }
    }

    /// The link of local project `name`.
    #[must_use]
    #[allow(dead_code)] // what a test reads
    pub fn link(&self, name: &str) -> Option<&Linked> {
        self.person.links.get(name)
    }

    /// What happened since the last call.
    pub fn take_notes(&mut self) -> Vec<Note> {
        std::mem::take(&mut self.notes)
    }

    fn note(&mut self, text: String, bad: bool) {
        self.notes.push(Note {
            text,
            bad,
            detail: None,
        });
    }

    fn save(&mut self) {
        if let Some(me) = &self.me {
            self.stored.people.insert(me.id.clone(), self.person.clone());
        }
        if let Ok(t) = serde_json::to_string(&self.stored) {
            let _ = self.store.save(&t);
        }
    }

    /// The session ended (signed out here or elsewhere): the cache is
    /// emptied (see the module). `open_dirty`: the open project has edits
    /// not saved.
    pub fn end(&mut self, proj: &mut SimProjects, open_dirty: bool) {
        let Some(me) = self.me.take() else { return };
        let mut person = std::mem::take(&mut self.person);
        // Made signed in and never in the account: theirs too.
        let made: Vec<(String, Option<String>)> = proj
            .saved
            .keys()
            .filter(|n| {
                !person.links.contains_key(*n)
                    && !person.found.contains(*n)
                    && !person.declined.contains(*n)
                    && !self.stored.kept.contains_key(*n)
            })
            .map(|n| {
                (
                    n.clone(),
                    self.names.get(n).or_else(|| self.typed.get(n)).cloned(),
                )
            })
            .collect();
        let kept = self.leave(&me.id, me.shown(), &mut person, made, proj, open_dirty);
        self.stored.people.insert(me.id.clone(), person);
        self.inflight.clear();
        self.downloading.clear();
        self.failing.clear();
        self.stopped.clear();
        self.names.clear();
        self.typed.clear();
        self.aliases.clear();
        self.brought.clear();
        self.offer.clear();
        self.say_kept(&kept, me.shown());
        self.stored.leaving = false;
        self.save();
    }

    /// Person `id`'s session ends in this browser: their programs in step
    /// leave it; one with changes not in the account, and `made` (theirs,
    /// never in it, with the name it was to have), stay kept for them.
    /// The names kept.
    fn leave(
        &mut self,
        id: &str,
        shown: &str,
        person: &mut Person,
        made: Vec<(String, Option<String>)>,
        proj: &mut SimProjects,
        open_dirty: bool,
    ) -> Vec<String> {
        let mut kept = Vec::new();
        for (name, l) in std::mem::take(&mut person.links) {
            let Some(f) = proj.saved.get(&name) else { continue };
            let changed = hash(f) != l.hash || (proj.open == name && open_dirty);
            if changed {
                self.stored.kept.insert(
                    name.clone(),
                    Kept {
                        person: id.to_string(),
                        shown: shown.to_string(),
                        name: Some(l.name.clone()),
                        link: Some(l),
                    },
                );
                kept.push(name);
            } else {
                let was_open = proj.open == name;
                proj.remove_quiet(&name);
                self.reload |= was_open;
            }
        }
        for (name, as_named) in made {
            self.stored.kept.insert(
                name.clone(),
                Kept {
                    person: id.to_string(),
                    shown: shown.to_string(),
                    link: None,
                    name: as_named,
                },
            );
            kept.push(name);
        }
        person.session = false;
        person.shown.clear();
        person.found.clear();
        kept
    }

    fn say_kept(&mut self, kept: &[String], shown: &str) {
        if kept.is_empty() {
            return;
        }
        let one = kept.len() == 1;
        self.note(
            format!(
                "Signed out. {} had changes not saved to the account of {shown}, so {} in this browser, \
                 kept for {shown}: {} back to that account at its next sign-in here.",
                kept.join(", "),
                if one { "it stays" } else { "they stay" },
                if one { "it goes" } else { "they go" },
            ),
            true,
        );
    }

    /// Looks at the sessions this browser holds, once the page knows who
    /// is signed in (someone, or nobody; not while it asks): one of
    /// someone no longer signed in is ended ([`Self::end`]'s way); one
    /// just begun takes back its kept programs and notes what it found.
    pub fn settle(&mut self, proj: &mut SimProjects, open_dirty: bool) {
        if !std::mem::take(&mut self.unsettled) {
            return;
        }
        let me_id = self.me.as_ref().map(|m| m.id.clone());
        let stale: Vec<String> = self
            .stored
            .people
            .iter()
            .filter(|(id, p)| p.session && me_id.as_ref() != Some(*id))
            .map(|(id, _)| id.clone())
            .collect();
        for id in stale {
            let mut p = self.stored.people.remove(&id).unwrap_or_default();
            let shown = p.shown.clone();
            let made: Vec<(String, Option<String>)> = proj
                .saved
                .keys()
                .filter(|n| {
                    !p.links.contains_key(*n)
                        && !p.found.contains(*n)
                        && !p.declined.contains(*n)
                        && !self.stored.kept.contains_key(*n)
                })
                .map(|n| (n.clone(), None))
                .collect();
            let kept = self.leave(&id, &shown, &mut p, made, proj, open_dirty);
            self.stored.people.insert(id, p);
            self.say_kept(&kept, &shown);
        }
        if self.me.is_none() {
            // Any sign-out begun here is finished now.
            self.stored.leaving = false;
        }
        if let Some(me) = self.me.clone()
            && !self.person.session
        {
            self.person.session = true;
            me.shown().clone_into(&mut self.person.shown);
            let theirs: Vec<String> = self
                .stored
                .kept
                .iter()
                .filter(|(_, k)| k.person == me.id)
                .map(|(n, _)| n.clone())
                .collect();
            for n in &theirs {
                let Some(k) = self.stored.kept.remove(n) else {
                    continue;
                };
                if !proj.saved.contains_key(n) {
                    continue;
                }
                match (k.link, k.name) {
                    // Its program again: saved over it, or both kept.
                    (Some(l), _) => {
                        self.person.links.insert(n.clone(), l);
                    }
                    (None, Some(name)) => {
                        self.names.insert(n.clone(), name);
                    }
                    (None, None) => {}
                }
            }
            self.person.found = proj
                .saved
                .keys()
                .filter(|n| {
                    !self.person.links.contains_key(*n) && !theirs.contains(*n) && !self.tagged_other(n)
                })
                .cloned()
                .collect();
        }
        self.save();
    }

    /// One more try to save each program with changes not in the account,
    /// before signing out ([`Self::leave_ready`] says when they are back).
    /// The sign-out is remembered first, so a page shut meanwhile finishes
    /// it at its next load ([`Self::leaving_begun`]).
    pub fn prepare_leave(&mut self, acc: &mut Accounts, proj: &SimProjects) {
        if self.me.is_none() {
            return;
        }
        self.stored.leaving = true;
        self.save();
        let due: Vec<(String, Linked)> = self
            .person
            .links
            .iter()
            .filter(|(n, l)| {
                !self.inflight.contains_key(*n)
                    && proj.saved.get(*n).is_some_and(|f| {
                        let h = hash(f);
                        h != l.hash && self.stopped.get(*n).is_none_or(|(sh, _)| *sh != h)
                    })
            })
            .map(|(n, l)| (n.clone(), l.clone()))
            .collect();
        for (n, l) in due {
            if let Some(f) = proj.saved.get(&n) {
                let h = hash(f);
                self.upload(acc, &n, f, Some(&l), h);
            }
        }
    }

    /// A sign-out begun here has not finished (the page was shut in it).
    #[must_use]
    pub const fn leaving_begun(&self) -> bool {
        self.stored.leaving
    }

    /// Nothing is on its way to the account.
    #[must_use]
    pub fn leave_ready(&self) -> bool {
        self.inflight.is_empty()
    }

    /// Local project `name` is kept for someone not signed in now.
    #[must_use]
    pub fn tagged_other(&self, name: &str) -> bool {
        let me = self.me.as_ref().map(|m| m.id.as_str());
        self.stored
            .kept
            .get(name)
            .is_some_and(|k| Some(k.person.as_str()) != me)
    }

    /// Who local project `name` is kept for, if anyone ([`Kept`]).
    #[must_use]
    #[allow(dead_code)] // what a test reads
    pub fn kept_for(&self, name: &str) -> Option<&Kept> {
        self.stored.kept.get(name)
    }

    /// A reply's local name, after any rename while it was on its way.
    fn follow(&self, local: &str) -> String {
        let mut n = local.to_string();
        for _ in 0..16 {
            match self.aliases.get(&n) {
                Some(next) => n.clone_from(next),
                None => break,
            }
        }
        n
    }

    /// The name local project `name` is to have in the account, as the
    /// person typed it.
    pub fn set_typed(&mut self, name: &str, typed: &str) {
        let typed = typed.trim();
        if !typed.is_empty() && typed != name {
            self.typed.insert(name.to_string(), typed.to_string());
        }
    }

    /// Whether the person may rename, delete or hide program `l`.
    fn can_manage(&self, l: &Linked) -> bool {
        self.me.as_ref().is_some_and(|me| {
            l.space == me.id
                || l.author_id == me.id
                || matches!(me.role_in(&l.space), Some("owner" | "admin"))
        })
    }

    /// The person is a guest in `space`.
    fn guest_in(&self, space: &str) -> bool {
        self.me
            .as_ref()
            .is_some_and(|me| me.role_in(space) == Some("guest"))
    }

    /// Queues what is due at `now_ms`: the list, and uploads of saved
    /// changes.
    pub fn tick(&mut self, now_ms: u64, acc: &mut Accounts, proj: &SimProjects) {
        let Some(me) = self.me.clone() else { return };
        if !self.person.session {
            // Not settled yet: nothing goes before what was found is known.
            return;
        }
        if self.lists_out == 0 && now_ms >= self.next_list_ms {
            self.next_list_ms = now_ms + LIST_EVERY_MS;
            let r = acc.req(
                Call::Programs(me.home.clone()),
                "GET",
                &format!("/spaces/{}/programs", me.home),
                None,
            );
            acc.queue(r);
            self.lists_out = 1;
            if me.guest_anywhere() {
                let r = acc.req(Call::Shared, "GET", "/shared", None);
                acc.queue(r);
                self.lists_out += 1;
            }
        }
        if !self.listed_once || now_ms < self.next_check_ms {
            return;
        }
        self.next_check_ms = now_ms + CHECK_EVERY_MS;
        let retry = now_ms >= self.retry_at_ms;
        let names: Vec<String> = proj.saved.keys().cloned().collect();
        for name in names {
            if self.inflight.contains_key(&name) || self.downloading.values().any(|(n, _)| *n == name) {
                continue;
            }
            let Some(files) = proj.saved.get(&name) else {
                continue;
            };
            let h = hash(files);
            if self.stopped.get(&name).is_some_and(|(sh, _)| *sh == h) {
                continue;
            }
            if self.failing.contains_key(&name) && !retry {
                continue;
            }
            match self.person.links.get(&name).cloned() {
                Some(l) if l.hash != h => self.upload(acc, &name, files, Some(&l), h),
                Some(_) => {}
                None => {
                    if self.wanted(&name) {
                        self.upload(acc, &name, files, None, h);
                    }
                }
            }
        }
    }

    /// Whether unlinked local project `name` goes to the account by
    /// itself: made while the person is signed in (or a conflict's copy),
    /// or brought in at the offer; never one kept for someone else, one
    /// found at the sign-in and not brought, or one they keep here.
    fn wanted(&self, name: &str) -> bool {
        if self.tagged_other(name) {
            return false;
        }
        self.names.contains_key(name)
            || self.brought.contains(name)
            || (!self.person.found.contains(name)
                && !self.person.declined.contains(name)
                && !self.offer.iter().any(|o| o == name))
    }

    fn upload(&mut self, acc: &mut Accounts, name: &str, files: &Files, link: Option<&Linked>, h: u64) {
        let Some(me) = &self.me else { return };
        let bytes = match files
            .check()
            .map_err(|e| e.join("; "))
            .and_then(|()| files.to_zip())
        {
            Ok(b) => b,
            Err(e) => {
                self.stopped.insert(name.to_string(), (h, e.clone()));
                self.note(format!("{name} could not be saved to your account: {e}"), true);
                return;
            }
        };
        let req = if let Some(l) = link {
            acc.req(
                Call::Save {
                    local: name.to_string(),
                    space: l.space.clone(),
                    id: l.id.clone(),
                },
                "PUT",
                &format!("/spaces/{}/programs/{}", l.space, l.id),
                Some(("application/zip", bytes)),
            )
            .map(|mut r| {
                r.headers.push(("if-match", format!("\"{}\"", l.version)));
                r
            })
        } else {
            let shown = self
                .names
                .get(name)
                .or_else(|| self.typed.get(name))
                .cloned()
                .unwrap_or_else(|| name.to_string());
            acc.req(
                Call::Create {
                    local: name.to_string(),
                    space: me.home.clone(),
                },
                "POST",
                &format!(
                    "/spaces/{}/programs?name={}",
                    me.home,
                    crate::accounts::percent_encode(&shown)
                ),
                Some(("application/zip", bytes)),
            )
        };
        if req.is_some() {
            self.inflight.insert(name.to_string(), h);
        }
        acc.queue(req);
    }

    /// Takes a reply for the programs. `open_dirty`: the open project has
    /// edits not saved.
    pub fn receive(
        &mut self,
        call: Call,
        reply: &Reply,
        now_ms: u64,
        acc: &mut Accounts,
        proj: &mut SimProjects,
        open_dirty: bool,
    ) {
        if self.me.is_none() {
            return;
        }
        match call {
            Call::Programs(space) => {
                self.lists_out = self.lists_out.saturating_sub(1);
                if reply.ok() {
                    let metas = metas(&reply.json());
                    self.reconcile(&metas, &|l: &Linked| l.space == space, acc, proj, open_dirty);
                    self.listed_once = true;
                    self.make_offer(proj);
                } else {
                    self.next_list_ms = now_ms + crate::accounts::RETRY_MS;
                }
            }
            Call::Shared => {
                self.lists_out = self.lists_out.saturating_sub(1);
                if reply.ok() {
                    let metas = metas(&reply.json());
                    let guest: BTreeSet<String> = self
                        .me
                        .iter()
                        .flat_map(|m| m.orgs.iter())
                        .filter(|o| o.role == "guest")
                        .map(|o| o.id.clone())
                        .collect();
                    self.reconcile(
                        &metas,
                        &|l: &Linked| guest.contains(&l.space),
                        acc,
                        proj,
                        open_dirty,
                    );
                }
            }
            Call::Download { id, .. } => {
                // Under the name it has now (renamed while it came).
                let Some((local, meta)) = self.downloading.remove(&id) else {
                    return;
                };
                if !reply.ok() {
                    if reply.status == 404 && self.person.links.remove(&local).is_some() {
                        // Not uploaded again by itself.
                        self.person.declined.insert(local);
                        self.save();
                    }
                    return;
                }
                let Ok(files) = helmsman_project::read_zip(&reply.body) else {
                    self.unreadable.insert(meta.id.clone(), meta.version);
                    let text = format!(
                        "{} in your account is not a program this page can open, so it was not \
                         brought into this browser. Nothing here was changed. Save it to your \
                         account again from the page where it was made.",
                        meta.name
                    );
                    // The version in the whole text: a newer one that
                    // cannot be opened either is said again.
                    let detail = format!("{text} This was its version {}.", meta.version);
                    self.notes.push(Note {
                        text,
                        bad: true,
                        detail: Some(detail),
                    });
                    return;
                };
                let mut meta = meta;
                if let Some(v) = reply.version() {
                    meta.version = v;
                }
                // The account holds what is here already (a save whose
                // answer was lost): in step, no copy, nothing to say.
                let h = hash(&files);
                if proj.saved.get(&local).is_some_and(|f| hash(f) == h) {
                    self.person.links.insert(local.clone(), meta.linked(h));
                    self.failing.remove(&local);
                    self.stopped.remove(&local);
                    self.save();
                    return;
                }
                // The local copy changed while this came: keep both.
                let base = self.person.links.get(&local).map(|l| l.hash);
                if let Some(f) = proj.saved.get(&local)
                    && base.is_none_or(|b| b != hash(f))
                {
                    if base.is_some() {
                        self.conflict(&local, &meta, acc, proj, now_ms);
                    }
                    return;
                }
                if proj.open == local && open_dirty {
                    // Tried again at the next list, once it is saved.
                    return;
                }
                let reload = proj.open == local;
                if !proj.put_quiet(&local, files) {
                    self.unreadable.insert(meta.id.clone(), meta.version);
                    self.note(
                        format!(
                            "{} in your account cannot be kept in this browser: it is not a program this \
                             page can store. Nothing here was changed.",
                            meta.name
                        ),
                        true,
                    );
                    return;
                }
                self.reload |= reload;
                self.person.links.insert(local, meta.linked(h));
                self.save();
            }
            Call::Create { local, .. } | Call::Save { local, .. } => {
                let local = self.follow(&local);
                let sent = self.inflight.remove(&local);
                self.settle_upload(&local, sent, reply, now_ms, acc);
            }
            Call::Patch { local, .. } => {
                let local = self.follow(&local);
                if reply.ok() {
                    if let (Some(m), Some(l)) =
                        (Meta::parse(&reply.json()), self.person.links.get_mut(&local))
                    {
                        l.name = m.name;
                        l.visibility = m.visibility;
                        l.version = l.version.max(m.version);
                    }
                    self.save();
                } else {
                    let why = refusal(reply);
                    self.note(
                        format!("{local}: the change in your account was not made. {why}"),
                        true,
                    );
                }
            }
            Call::Delete { .. } if !reply.ok() && reply.status != 404 => {
                let why = refusal(reply);
                self.note(
                    format!("The program was not deleted from your account. {why}"),
                    true,
                );
            }
            _ => {}
        }
    }

    fn settle_upload(
        &mut self,
        local: &str,
        sent: Option<u64>,
        reply: &Reply,
        now_ms: u64,
        acc: &mut Accounts,
    ) {
        // Not sent in this session (a reply from before a sign-out).
        let Some(h) = sent else { return };
        let kind = error_type(&reply.body);
        if reply.ok() {
            if let Some(m) = Meta::parse(&reply.json()) {
                let l = m.linked(h);
                // Renamed while it went: the account's name follows.
                let moved = self.aliases.values().any(|v| v == local);
                self.aliases.retain(|_, v| v != local);
                let want = self
                    .typed
                    .get(local)
                    .cloned()
                    .unwrap_or_else(|| local.to_string());
                if moved && l.name != want && self.can_manage(&l) {
                    let r = acc.json_req(
                        Call::Patch {
                            local: local.to_string(),
                            space: l.space.clone(),
                            id: l.id.clone(),
                        },
                        "PATCH",
                        &format!("/spaces/{}/programs/{}", l.space, l.id),
                        &json!({"name": want}),
                    );
                    acc.queue(r);
                }
                self.person.links.insert(local.to_string(), l);
                self.names.remove(local);
                self.failing.remove(local);
                self.stopped.remove(local);
                self.save();
            }
            return;
        }
        match (reply.status, kind.as_deref()) {
            (412, _) | (_, Some("version_mismatch")) => {
                let v = reply.json();
                let cur = &v["error"]["current"];
                let Some(l) = self.person.links.get(local).cloned() else {
                    return;
                };
                let meta = Meta {
                    version: cur["version"].as_u64().unwrap_or(l.version + 1),
                    updated_by: cur["updated_by"].as_str().unwrap_or("").to_string(),
                    id: l.id.clone(),
                    space: l.space.clone(),
                    name: l.name.clone(),
                    visibility: l.visibility.clone(),
                    author_id: l.author_id.clone(),
                    author: l.author.clone(),
                };
                // Its bytes decide: the same as here, in step; else both kept.
                self.download(acc, local, &meta);
            }
            (404, _) => {
                self.person.links.remove(local);
                self.failing.remove(local);
                self.names.remove(local);
                self.brought.remove(local);
                // Deleted elsewhere: it does not come back by itself.
                self.person.declined.insert(local.to_string());
                self.save();
                self.note(
                    format!("{local} is no longer in your account. It stays in this browser only."),
                    false,
                );
            }
            (0 | 429 | 500.., _) => {
                self.failing.insert(local.to_string(), NOT_SAVED.into());
                self.retry_at_ms = now_ms + crate::accounts::RETRY_MS;
            }
            _ => {
                let why = refusal(reply);
                self.stopped.insert(local.to_string(), (h, why.clone()));
                self.failing.remove(local);
                self.note(format!("{local} was not saved to your account. {why}"), true);
            }
        }
    }

    /// Program `meta` moved on while local project `local` changed too:
    /// the local files are kept as a new project (made in the account as
    /// `<name> (conflict, <date>, <who>)`) and the account's copy comes
    /// down into `local`.
    fn conflict(
        &mut self,
        local: &str,
        meta: &Meta,
        acc: &mut Accounts,
        proj: &mut SimProjects,
        now_ms: u64,
    ) {
        let Some(files) = proj.saved.get(local).cloned() else {
            return;
        };
        let who = self
            .me
            .as_ref()
            .map_or_else(String::new, |m| m.shown().to_string());
        let date = crate::accounts::date_text(now_ms, crate::accounts::local_offset_min());
        let base = fit(local, &format!("-conflict-{date}"));
        let copy = free_local(&base, &|n| proj.exists(n));
        let shown = self
            .person
            .links
            .get(local)
            .map_or(local, |l| l.name.as_str())
            .to_string();
        if !proj.put_quiet(&copy, files.clone()) {
            return;
        }
        self.names
            .insert(copy.clone(), conflict_name(&shown, &date, &who));
        // The local copy is safe: the account's may land on it.
        if let Some(l) = self.person.links.get_mut(local) {
            l.hash = hash(&files);
        }
        self.failing.remove(local);
        self.download(acc, local, meta);
        let by = if meta.updated_by.is_empty() {
            "someone else".to_string()
        } else {
            meta.updated_by.clone()
        };
        let kept_as = &self.names[&copy];
        self.note(
            format!(
                "{shown} was changed in your account by {by} while you changed it here. Both are kept: \
                 {local} now holds the account's version, and your changes are in {copy}, saved to \
                 your account as \"{kept_as}\"."
            ),
            false,
        );
        self.save();
    }

    fn download(&mut self, acc: &mut Accounts, local: &str, meta: &Meta) {
        if self.downloading.contains_key(&meta.id) {
            return;
        }
        let r = acc.req(
            Call::Download {
                local: local.to_string(),
                space: meta.space.clone(),
                id: meta.id.clone(),
            },
            "GET",
            &format!("/spaces/{}/programs/{}", meta.space, meta.id),
            None,
        );
        if r.is_some() {
            self.downloading
                .insert(meta.id.clone(), (local.to_string(), meta.clone()));
        }
        acc.queue(r);
    }

    /// Brings this browser in step with `metas` (one list); `covers` says
    /// which links that list speaks for.
    fn reconcile(
        &mut self,
        metas: &[Meta],
        covers: &dyn Fn(&Linked) -> bool,
        acc: &mut Accounts,
        proj: &SimProjects,
        open_dirty: bool,
    ) {
        // A link whose project is gone from this browser: the program comes
        // down again as new.
        let missing: Vec<String> = self
            .person
            .links
            .keys()
            .filter(|n| !proj.saved.contains_key(*n) && !self.downloading.values().any(|(d, _)| d == *n))
            .cloned()
            .collect();
        for n in &missing {
            self.person.links.remove(n);
        }
        let by_id: BTreeMap<String, String> = self
            .person
            .links
            .iter()
            .map(|(n, l)| (l.id.clone(), n.clone()))
            .collect();
        let mut reserved: BTreeSet<String> = self.downloading.values().map(|(n, _)| n.clone()).collect();
        let mut work = Vec::new();
        for m in metas {
            if self.downloading.contains_key(&m.id) || self.unreadable.get(&m.id) == Some(&m.version) {
                continue;
            }
            match by_id.get(&m.id) {
                None => {
                    let name = free_local(&local_name(&m.name), &|n| proj.exists(n) || reserved.contains(n));
                    reserved.insert(name.clone());
                    work.push((name, m.clone()));
                }
                Some(local) => {
                    let Some(l) = self.person.links.get_mut(local) else {
                        continue;
                    };
                    // A program moves with a domain claim (same id, the
                    // organization's space): the link follows it.
                    l.space.clone_from(&m.space);
                    l.name.clone_from(&m.name);
                    l.author.clone_from(&m.author);
                    l.author_id.clone_from(&m.author_id);
                    l.visibility.clone_from(&m.visibility);
                    if m.version <= l.version {
                        continue;
                    }
                    let busy = proj.open == *local && open_dirty;
                    if self.inflight.contains_key(local) || busy {
                        continue;
                    }
                    work.push((local.clone(), m.clone()));
                }
            }
        }
        // A copy changed on both sides comes down first: its bytes decide
        // (the same as here: in step; else both are kept).
        for (local, m) in work {
            self.download(acc, &local, &m);
        }
        // A program gone from the account: the local copy stays, unlinked.
        let ids: BTreeSet<&str> = metas.iter().map(|m| m.id.as_str()).collect();
        let gone: Vec<String> = self
            .person
            .links
            .iter()
            .filter(|(_, l)| covers(l) && !ids.contains(l.id.as_str()))
            .map(|(n, _)| n.clone())
            .collect();
        for n in &gone {
            self.person.links.remove(n);
            self.person.declined.insert(n.clone());
        }
        if !gone.is_empty() {
            self.note(
                format!(
                    "{} {} no longer in your account. The copy in this browser is kept.",
                    gone.join(", "),
                    if gone.len() == 1 { "is" } else { "are" }
                ),
                false,
            );
        }
        self.save();
    }

    /// After the session's first list: the projects found in this browser
    /// at the sign-in that are not the account's are offered, each once
    /// (one the person keeps here is not asked about again).
    fn make_offer(&mut self, proj: &SimProjects) {
        let local: Vec<String> = proj
            .saved
            .keys()
            .filter(|n| {
                self.person.found.contains(*n)
                    && !self.person.links.contains_key(*n)
                    && !self.person.declined.contains(*n)
                    && !self.brought.contains(*n)
                    && !self.tagged_other(n)
                    && !self.downloading.values().any(|(d, _)| d == *n)
            })
            .cloned()
            .collect();
        self.offer = local;
    }

    /// The offer answered: bring them in (`true`; uploaded to home, nothing
    /// removed here) or keep them in this browser only.
    pub fn answer_offer(&mut self, bring: bool) {
        if bring {
            self.brought.extend(self.offer.iter().cloned());
        } else {
            self.person.declined.extend(self.offer.iter().cloned());
        }
        self.offer.clear();
        self.next_check_ms = 0;
        self.save();
    }

    /// Local project `from` was renamed `to`: the link follows, and the
    /// account's program is renamed (to what the person typed,
    /// [`Self::set_typed`]) when the person may.
    pub fn renamed(&mut self, from: &str, to: &str, acc: &mut Accounts) {
        for m in [&mut self.failing, &mut self.names] {
            if let Some(v) = m.remove(from) {
                m.insert(to.to_string(), v);
            }
        }
        if let Some(v) = self.stopped.remove(from) {
            self.stopped.insert(to.to_string(), v);
        }
        if let Some(v) = self.stored.kept.remove(from) {
            self.stored.kept.insert(to.to_string(), v);
        }
        for set in [
            &mut self.person.declined,
            &mut self.person.found,
            &mut self.brought,
        ] {
            if set.remove(from) {
                set.insert(to.to_string());
            }
        }
        if let Some(v) = self.inflight.remove(from) {
            self.inflight.insert(to.to_string(), v);
            self.aliases.insert(from.to_string(), to.to_string());
        }
        for (d, _) in self.downloading.values_mut() {
            if d == from {
                to.clone_into(d);
            }
        }
        let account_name = self.typed.get(to).cloned().unwrap_or_else(|| to.to_string());
        let Some(mut l) = self.person.links.remove(from) else {
            self.save();
            return;
        };
        if self.me.is_some() && self.can_manage(&l) {
            let r = acc.json_req(
                Call::Patch {
                    local: to.to_string(),
                    space: l.space.clone(),
                    id: l.id.clone(),
                },
                "PATCH",
                &format!("/spaces/{}/programs/{}", l.space, l.id),
                &json!({"name": account_name}),
            );
            acc.queue(r);
            l.name = account_name;
        }
        self.person.links.insert(to.to_string(), l);
        self.save();
    }

    /// Local project `name` was deleted: the account's program is deleted
    /// when the person may (it can be restored there for 30 days);
    /// otherwise it stays in the account and comes back at the next list.
    pub fn deleted(&mut self, name: &str, acc: &mut Accounts) {
        self.failing.remove(name);
        self.stopped.remove(name);
        self.names.remove(name);
        self.typed.remove(name);
        self.brought.remove(name);
        self.person.declined.remove(name);
        self.person.found.remove(name);
        // One kept for a person: it was only ever in this browser.
        self.stored.kept.remove(name);
        let Some(l) = self.person.links.remove(name).filter(|_| self.me.is_some()) else {
            self.save();
            return;
        };
        if self.can_manage(&l) {
            let r = acc.req(
                Call::Delete {
                    space: l.space.clone(),
                    id: l.id.clone(),
                },
                "DELETE",
                &format!("/spaces/{}/programs/{}", l.space, l.id),
                None,
            );
            acc.queue(r);
        } else {
            let Some(org) = self
                .me
                .as_ref()
                .and_then(|m| m.org_name(&l.space))
                .map(str::to_string)
            else {
                self.save();
                return;
            };
            self.note(
                format!(
                    "{name} was removed from this browser. It stays in {org}'s programs: only its author or an admin can delete it there."
                ),
                false,
            );
        }
        self.save();
    }

    /// Whether the "Only me" switch is offered for local project `name`:
    /// a program of the person's in an organization's space. `Some(on)`.
    #[must_use]
    pub fn only_me(&self, name: &str) -> Option<bool> {
        let me = self.me.as_ref()?;
        let l = self.person.links.get(name)?;
        (l.space != me.id && l.author_id == me.id && !self.guest_in(&l.space))
            .then(|| l.visibility == "private")
    }

    /// Sets program `name` to be seen by its author only (`true`) or by
    /// the organization.
    pub fn set_only_me(&mut self, name: &str, on: bool, acc: &mut Accounts) {
        let Some(l) = self.person.links.get_mut(name) else {
            return;
        };
        let visibility = if on { "private" } else { "org" };
        visibility.clone_into(&mut l.visibility);
        let (space, id) = (l.space.clone(), l.id.clone());
        let r = acc.json_req(
            Call::Patch {
                local: name.to_string(),
                space: space.clone(),
                id: id.clone(),
            },
            "PATCH",
            &format!("/spaces/{space}/programs/{id}"),
            &json!({"visibility": visibility}),
        );
        acc.queue(r);
        self.save();
    }

    /// Local project `name` is a program shared with the person as a guest.
    #[must_use]
    pub fn shared(&self, name: &str) -> bool {
        self.person
            .links
            .get(name)
            .is_some_and(|l| self.guest_in(&l.space))
    }

    /// The name local project `name` has in the account, where that is
    /// not `name` itself.
    #[must_use]
    pub fn account_name(&self, name: &str) -> Option<&str> {
        self.person
            .links
            .get(name)
            .map(|l| l.name.as_str())
            .or_else(|| self.names.get(name).map(String::as_str))
            .filter(|n| *n != name)
    }

    /// What the project list says under local project `name`, signed in.
    #[must_use]
    pub fn row_note(&self, name: &str) -> Option<String> {
        let me = self.me.as_ref()?;
        let mut parts: Vec<String> = Vec::new();
        match self.person.links.get(name) {
            Some(l) => {
                if self.guest_in(&l.space)
                    && let Some(org) = me.org_name(&l.space)
                {
                    parts.push(org.to_string());
                }
                if l.author_id != me.id && !l.author.is_empty() {
                    parts.push(format!("by {}", l.author));
                }
                if l.visibility == "private" && l.space != me.id {
                    parts.push("only you".into());
                }
            }
            None => match self.stored.kept.get(name) {
                Some(k) if k.person != me.id => {
                    parts.push(format!("kept for {}: not in your account", k.shown));
                }
                _ if self.wanted(name) => {}
                _ => parts.push("only in this browser".into()),
            },
        }
        if self.failing.contains_key(name) {
            parts.push(NOT_SAVED.into());
        } else if let Some((_, why)) = self.stopped.get(name) {
            parts.push(format!("not saved to your account: {why}"));
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

/// The longest program name the service takes, in characters.
const NAME_MAX: usize = 120;

/// `<name> (conflict, <date>, <who>)`, cut to [`NAME_MAX`]: the name
/// gives way first, then who.
fn conflict_name(name: &str, date: &str, who: &str) -> String {
    let cut = |t: &str, n: usize| -> String {
        if t.chars().count() <= n {
            t.to_string()
        } else {
            let mut c: String = t.chars().take(n.saturating_sub(1)).collect();
            c.push('…');
            c
        }
    };
    let who = cut(who, 60);
    let tail = format!(" (conflict, {date}, {who})");
    let room = NAME_MAX.saturating_sub(tail.chars().count()).max(1);
    format!("{}{tail}", cut(name, room))
}

/// The programs in a list reply.
fn metas(v: &Json) -> Vec<Meta> {
    v["programs"]
        .as_array()
        .map(|a| a.iter().filter_map(Meta::parse).collect())
        .unwrap_or_default()
}

/// The service's words for a refusal, or a plain line.
fn refusal(reply: &Reply) -> String {
    error_message(&reply.body).unwrap_or_else(|| {
        "The account service could not do it just now; nothing was changed there. Try again in a moment."
            .to_string()
    })
}
