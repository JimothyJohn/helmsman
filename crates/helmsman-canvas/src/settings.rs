//! The person's settings as one typed record (docs/decisions/
//! local-user-settings.md, section 1): light mode, word wrap, the trend's
//! colours, the I/O tab's tiles or rows, and the advanced fields. The
//! layout of the panes stays per browser ([`Chrome::saved`]) and is not
//! in here.
//!
//! JSON, unknown fields ignored and missing ones defaulted, so an older
//! page and a newer record (or the reverse) never refuse each other. The
//! browser keeps a copy ([`SETTINGS_KEY`], first made from the old
//! preference line) and uses it from the first frame; a record kept
//! somewhere else (its **home**: today the account, `GET`/`PUT
//! /accounts/v1/me/settings`; a box's `/api/settings` later) wins when it
//! is newer, by `saved_at_ms`. The copy carries the person it was last in
//! step with: for anyone else the account's record wins whatever its date,
//! and the browser's copy only seeds an account that has none. [`SettingsSync`] only says what to ask its
//! home for ([`Out`]); the caller carries that to whichever home there is.

use serde_json::{Value as Json, json};

use crate::editor::Chrome;

/// The eframe storage key of the browser's copy.
pub const SETTINGS_KEY: &str = "helmsman-settings";
/// Quiet time after a change before it goes to the home, ms.
const DEBOUNCE_MS: u64 = 1_000;
/// After a home that did not answer, ms.
const RETRY_MS: u64 = 30_000;
/// The most trend colours kept (as the preference line keeps).
const MAX_COLORS: usize = 64;

/// How the I/O tab shows its points.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Io {
    #[default]
    Rows,
    Tiles,
}

/// The settings that follow a person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub light: bool,
    pub wrap: bool,
    /// Trend colours per signal (name, palette index), in order.
    pub colors: Vec<(String, usize)>,
    pub io: Io,
    pub advanced: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            light: false,
            wrap: true,
            colors: Vec::new(),
            io: Io::Rows,
            advanced: false,
        }
    }
}

impl Settings {
    /// What `chrome` holds of them.
    #[must_use]
    pub fn from_chrome(chrome: &Chrome) -> Self {
        Self {
            light: chrome.light,
            wrap: chrome.wrap,
            colors: chrome.colors.clone(),
            io: if chrome.io_grid { Io::Tiles } else { Io::Rows },
            advanced: chrome.advanced,
        }
    }

    /// Puts them into `chrome`.
    pub fn apply(&self, chrome: &mut Chrome) {
        chrome.light = self.light;
        chrome.wrap = self.wrap;
        chrome.colors.clone_from(&self.colors);
        chrome.io_grid = self.io == Io::Tiles;
        chrome.advanced = self.advanced;
    }

    #[must_use]
    pub fn to_json(&self) -> Json {
        json!({
            "light": self.light,
            "wrap": self.wrap,
            "trend_colors": self.colors.iter().map(|(n, i)| json!([n, i])).collect::<Vec<_>>(),
            "io": match self.io { Io::Rows => "rows", Io::Tiles => "tiles" },
            "advanced": self.advanced,
        })
    }

    /// A record read leniently: a field missing or of the wrong kind keeps
    /// its default, and anything unknown is ignored.
    #[must_use]
    pub fn from_json(v: &Json) -> Self {
        let d = Self::default();
        let colors = v["trend_colors"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|e| {
                        let n = e[0].as_str()?.trim();
                        let i = usize::try_from(e[1].as_u64()?).ok()?;
                        (!n.is_empty()).then(|| (n.to_string(), i))
                    })
                    .take(MAX_COLORS)
                    .collect()
            })
            .unwrap_or(d.colors);
        Self {
            light: v["light"].as_bool().unwrap_or(d.light),
            wrap: v["wrap"].as_bool().unwrap_or(d.wrap),
            colors,
            io: match v["io"].as_str() {
                Some("tiles") => Io::Tiles,
                Some("rows") => Io::Rows,
                _ => d.io,
            },
            advanced: v["advanced"].as_bool().unwrap_or(d.advanced),
        }
    }
}

/// What to ask the record's home for.
#[derive(Clone, Debug, PartialEq)]
pub enum Out {
    /// Read the record kept there.
    Ask,
    /// Keep this one (`{"settings": …, "saved_at_ms": …}`).
    Put(Json),
}

/// The settings in front of the person, the browser's copy of them, and
/// their exchange with a home.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SettingsSync {
    pub local: Settings,
    /// When `local` last changed, ms since the epoch (0: never known).
    pub saved_at_ms: u64,
    /// A home is there (someone signed in).
    home: bool,
    /// Who the browser's copy was last in step with (an account's person
    /// id); `None`: nobody yet.
    pub person: Option<String>,
    /// Who is signed in now, when known.
    signing: Option<String>,
    asked: bool,
    answered: bool,
    /// A change waits to go, from this time (ms).
    put_after: Option<u64>,
    /// Settings the home sent, to be put on screen.
    arrived: Option<Settings>,
}

impl SettingsSync {
    /// From the browser's copy (`stored`, [`Self::browser_copy`]), else
    /// from what `chrome` was restored with (the old preference line),
    /// dated 0 so any home's record wins over it.
    #[must_use]
    pub fn load(stored: Option<&str>, chrome: &Chrome) -> Self {
        let v: Option<Json> = stored.and_then(|t| serde_json::from_str(t).ok());
        match v {
            Some(v) if v.is_object() => Self {
                local: Settings::from_json(&v["settings"]),
                saved_at_ms: v["saved_at_ms"].as_u64().unwrap_or(0),
                person: v["person"].as_str().map(str::to_string),
                ..Self::default()
            },
            _ => Self {
                local: Settings::from_chrome(chrome),
                ..Self::default()
            },
        }
    }

    /// The browser's copy, as text.
    #[must_use]
    pub fn browser_copy(&self) -> String {
        json!({"settings": self.local.to_json(), "saved_at_ms": self.saved_at_ms, "person": self.person})
            .to_string()
    }

    /// One frame: what is on screen (`chrome`) is compared with the
    /// record. A change made on screen dates the record `now_ms`; a newer
    /// record from the home goes on screen.
    pub fn frame(&mut self, chrome: &mut Chrome, now_ms: u64) {
        if let Some(s) = self.arrived.take() {
            s.apply(chrome);
        }
        let shown = Settings::from_chrome(chrome);
        if shown != self.local {
            self.local = shown;
            self.saved_at_ms = now_ms.max(self.saved_at_ms + 1);
            if self.home {
                self.put_after = Some(now_ms + DEBOUNCE_MS);
            }
        }
    }

    /// Person `id` signed in: their record is asked for, and newest wins
    /// only if the browser's copy was last theirs.
    pub fn signed_in_as(&mut self, id: &str) {
        self.signed_in();
        self.signing = Some(id.to_string());
    }

    /// A home is there now: its record is asked for.
    pub fn signed_in(&mut self) {
        self.signing = None;
        self.home = true;
        self.asked = false;
        self.answered = false;
        self.put_after = None;
    }

    /// Whether a home is there.
    #[must_use]
    pub const fn has_home(&self) -> bool {
        self.home
    }

    /// No home any more: the browser's copy is all there is.
    pub fn signed_out(&mut self) {
        self.home = false;
        self.put_after = None;
    }

    /// What to send the home at `now_ms`.
    pub fn due(&mut self, now_ms: u64) -> Option<Out> {
        if !self.home {
            return None;
        }
        if !self.asked {
            self.asked = true;
            return Some(Out::Ask);
        }
        // Nothing goes before the home's own record was read: it may be
        // the newer one.
        if !self.answered {
            return None;
        }
        match self.put_after {
            Some(t) if now_ms >= t => {
                self.put_after = None;
                Some(Out::Put(self.record(now_ms)))
            }
            _ => None,
        }
    }

    fn record(&mut self, now_ms: u64) -> Json {
        if self.saved_at_ms == 0 {
            // A record never dated (made from the old line): dated now, so
            // the home keeps it.
            self.saved_at_ms = now_ms;
        }
        json!({"settings": self.local.to_json(), "saved_at_ms": self.saved_at_ms})
    }

    /// The home's answer to [`Out::Ask`] or [`Out::Put`]: `status` and the
    /// record it holds now (`body`). Newer than the browser's: it is put
    /// on screen; older: the browser's goes to the home.
    pub fn receive(&mut self, status: u16, body: &Json, now_ms: u64) {
        if !(200..300).contains(&status) {
            if self.home && (status == 0 || status >= 500 || status == 429) {
                // Asked again, or sent again, a while later.
                if self.answered {
                    self.put_after = Some(now_ms + RETRY_MS);
                } else {
                    self.asked = false;
                }
            }
            return;
        }
        self.answered = true;
        let theirs = body["saved_at_ms"].as_u64().unwrap_or(0);
        let empty = body["settings"].as_object().is_none_or(serde_json::Map::is_empty);
        // The browser's copy is someone else's (or nobody's known): the
        // account's record wins whatever its date.
        let stranger = self.signing.is_some() && self.signing != self.person;
        if self.signing.is_some() {
            self.person.clone_from(&self.signing);
        }
        if !empty && (stranger || theirs > self.saved_at_ms) {
            let s = Settings::from_json(&body["settings"]);
            self.local = s.clone();
            self.saved_at_ms = theirs;
            self.arrived = Some(s);
        } else if empty || theirs < self.saved_at_ms {
            self.put_after.get_or_insert(now_ms);
        }
    }
}
