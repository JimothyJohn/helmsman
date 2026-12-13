//! Dictation into the Describe box (Nick, 2026-12-12): the engineer
//! presses the microphone and says what the machine should do; the words
//! are typed into the box, to check and send by hand. Nothing is sent by
//! speaking.
//!
//! Speech is recognised by the browser, on the device and nowhere else:
//! the recogniser is asked for with `processLocally`, and where a browser
//! cannot promise that (no `SpeechRecognition.available`, no
//! `processLocally`, a page that is not a secure context, no speech pack
//! for the language) the tab shows no microphone at all. docs/SOURCES.md,
//! "Web Speech API", has the references.
//!
//! [`Dictation`] is the whole rule and knows no browser: it is told what
//! happened as [`Event`]s ([`Dictation::apply`]) and edits the box's text.
//! The browser's half is `browser` below, compiled for wasm32 only; on a
//! desk build nothing ever reports support, so there is no microphone.

/// What the browser can do for speech recognised on this device.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Support {
    /// Not answered yet, or it cannot: no microphone is shown.
    #[default]
    None,
    /// It has the means; whether it can here is asked at the first
    /// press, never before. Asking is not free of risk: a headless
    /// Chromium 145 lost its page to the question (2026-12-13), so a page
    /// nobody speaks to never asks it.
    Ask,
    /// It can once its speech pack for the language is downloaded.
    Download,
    /// It can now.
    Ready,
}

/// What the microphone is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Idle,
    /// The browser is being asked what it can do, or its speech pack is
    /// being downloaded.
    Preparing,
    /// Asked to listen; the browser has not said it does yet.
    Starting,
    Listening,
}

/// What the browser reported.
// Made by the browser's half, which a desk build does not have.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// What it can do, and the language it would listen for (`en-US`).
    Support(Support, String),
    /// The speech pack's download ended: it is installed, or it is not.
    Prepared(bool),
    /// It listens.
    Started,
    /// Words: those it has settled on since the last report, and those it
    /// may still change.
    Heard { settled: String, hearing: String },
    /// It stopped listening, whatever the reason.
    Ended,
    /// It could not listen, with the Web Speech API's error code
    /// (`not-allowed`, `no-speech`, `audio-capture`, ...).
    Failed(String),
}

/// The Describe box's microphone.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dictation {
    support: Support,
    phase: Phase,
    /// The language listened for, as the browser names it.
    lang: String,
    /// The words at the box's end the recogniser may still change.
    hearing: String,
    /// Why the last press did not end in words, until the next press.
    problem: Option<String>,
    /// The browser's means have been looked at.
    asked: bool,
    /// A press waits for the browser to say what it can do.
    checking: bool,
    /// The browser said it can: carry on with the press that asked.
    go_on: bool,
}

impl Dictation {
    /// The tab shows the microphone.
    #[must_use]
    pub fn shown(&self) -> bool {
        self.support != Support::None
    }

    #[must_use]
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// The microphone is open or about to be.
    #[must_use]
    pub fn listening(&self) -> bool {
        matches!(self.phase, Phase::Starting | Phase::Listening)
    }

    /// The button's tip: what a press does now.
    #[must_use]
    pub fn tip(&self) -> String {
        let lang = if self.lang.is_empty() {
            "your language"
        } else {
            &self.lang
        };
        let what = match (self.phase, self.support) {
            (Phase::Listening | Phase::Starting, _) => {
                "Listening: speak, and the words appear in the box. Press again to stop. Nothing is sent until \
                 you press Send."
                    .to_string()
            }
            (Phase::Preparing, _) => {
                "Getting this browser's speech recognition ready; the first time it may download a speech pack. \
                 The microphone is ready when this button is."
                    .to_string()
            }
            (Phase::Idle, Support::Download) => format!(
                "Speak: the first press downloads this browser's speech pack for {lang}, once. After that your \
                 speech is recognised on this device and no audio leaves it."
            ),
            (Phase::Idle, _) => format!(
                "Speak: what you say is typed into the box, for you to check and send. It listens for {lang}. \
                 Speech is recognised on this device and no audio leaves it."
            ),
        };
        match (&self.problem, self.phase) {
            (Some(why), Phase::Idle) => format!("{why}\n\n{what}"),
            _ => what,
        }
    }

    /// Asks the browser what it can do, once, and takes in what it has
    /// reported since the last pass. A problem newly raised is returned
    /// for the tab to show.
    pub fn poll(&mut self, draft: &mut String, ctx: &eframe::egui::Context) -> Option<String> {
        if !self.asked {
            self.asked = true;
            browser::ask_support(ctx);
        }
        let mut raised = None;
        for event in browser::take_events() {
            raised = self.apply(draft, event).or(raised);
        }
        if std::mem::take(&mut self.go_on) {
            self.press(ctx);
        }
        raised
    }

    /// The button was pressed: listen, stop listening, or fetch the
    /// speech pack first.
    pub fn press(&mut self, ctx: &eframe::egui::Context) {
        match (self.phase, self.support) {
            (Phase::Starting | Phase::Listening, _) => browser::stop(),
            (Phase::Preparing, _) | (Phase::Idle, Support::None) => {}
            (Phase::Idle, Support::Ask) => {
                self.problem = None;
                self.phase = Phase::Preparing;
                self.checking = true;
                browser::ask_languages(ctx);
            }
            (Phase::Idle, Support::Download) => {
                self.problem = None;
                self.phase = Phase::Preparing;
                browser::prepare(ctx, &self.lang);
            }
            (Phase::Idle, Support::Ready) => {
                self.problem = None;
                self.phase = Phase::Starting;
                browser::start(ctx, &self.lang);
            }
        }
    }

    /// Stops listening at once and takes no more words: the box's text
    /// was sent, or the box is not the engineer's to fill just now. Words
    /// the recogniser had not settled on stay as they are.
    pub fn cut(&mut self) {
        if self.listening() {
            browser::abort();
            self.phase = Phase::Idle;
        }
        // A press still waiting on the browser's answer is dropped with
        // it: the answer is kept, and opens nothing.
        if std::mem::take(&mut self.checking) {
            self.phase = Phase::Idle;
        }
        self.go_on = false;
        self.hearing.clear();
    }

    /// Takes in one report of the browser's. Words go to the end of
    /// `draft`; a problem newly raised is returned.
    pub fn apply(&mut self, draft: &mut String, event: Event) -> Option<String> {
        match event {
            Event::Support(support, lang) => {
                let asked = std::mem::take(&mut self.checking);
                self.support = support;
                self.lang = clean(&lang);
                if support == Support::None {
                    // No button to stop it with: it does not stay open.
                    self.cut();
                    self.phase = Phase::Idle;
                    return if asked {
                        self.raise(
                            "This browser cannot recognise speech on this device, so the microphone was taken \
                             away and nothing was heard. Nothing was added to the box. Type the instruction \
                             instead.",
                        )
                    } else {
                        None
                    };
                }
                if asked {
                    // The press that asked goes on: listen, or fetch the pack.
                    self.phase = Phase::Idle;
                    self.go_on = support != Support::Ask;
                }
                None
            }
            Event::Prepared(ok) => {
                if self.phase == Phase::Preparing {
                    self.phase = Phase::Idle;
                }
                if ok {
                    self.support = Support::Ready;
                    None
                } else {
                    self.raise(
                        "The browser's speech pack was not downloaded, so the microphone is not ready and nothing \
                         was heard. Check the connection, then press the microphone again.",
                    )
                }
            }
            Event::Started => {
                if self.phase == Phase::Starting {
                    self.phase = Phase::Listening;
                }
                None
            }
            Event::Heard { settled, hearing } => {
                // After a cut the words belong to nothing: the box was sent.
                if self.listening() {
                    self.heard(draft, &settled, &hearing);
                }
                None
            }
            Event::Ended => {
                self.phase = match self.phase {
                    Phase::Preparing => Phase::Preparing,
                    _ => Phase::Idle,
                };
                self.hearing.clear();
                None
            }
            Event::Failed(code) => {
                let was = self.listening();
                if was {
                    self.phase = Phase::Idle;
                }
                self.hearing.clear();
                // Our own stop, or a report that comes after a cut.
                if code == "aborted" || !was {
                    return None;
                }
                self.raise(&refusal(&code))
            }
        }
    }

    fn raise(&mut self, why: &str) -> Option<String> {
        self.problem = Some(why.to_string());
        self.problem.clone()
    }

    /// The unsettled words last put at the box's end are taken back (where
    /// they still stand), then the settled ones and the new unsettled ones
    /// are added.
    fn heard(&mut self, draft: &mut String, settled: &str, hearing: &str) {
        if !self.hearing.is_empty()
            && let Some(at) = draft.rfind(&self.hearing)
        {
            draft.replace_range(at..at + self.hearing.len(), "");
        }
        self.hearing.clear();
        add(draft, settled);
        let before = draft.len();
        add(draft, hearing);
        self.hearing = draft[before..].to_string();
    }
}

/// `words` at the end of `draft`, after a space when it needs one.
fn add(draft: &mut String, words: &str) {
    let words = clean(words);
    if words.is_empty() {
        return;
    }
    if !draft.is_empty() && !draft.ends_with(char::is_whitespace) {
        draft.push(' ');
    }
    draft.push_str(&words);
}

/// What a recogniser said as one line of plain words: no control
/// characters or line separators, no space at either end.
fn clean(words: &str) -> String {
    words
        .chars()
        .map(|c| {
            // The line and paragraph separators are lines too.
            if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                c
            }
        })
        .collect::<String>()
        .trim()
        .to_string()
}

/// Why listening ended with the Web Speech API's error `code`, for the
/// engineer: what was not done, what stays, what to check.
fn refusal(code: &str) -> String {
    match code {
        "not-allowed" => "The browser did not let this page use the microphone, so nothing was heard and nothing was \
                          added to the box. Allow the microphone for this page in the browser's site settings, then \
                          press the microphone again."
            .to_string(),
        "audio-capture" => "No microphone answered, so nothing was heard and nothing was added to the box. Check \
                            that one is plugged in and chosen in the browser's settings, then press the microphone \
                            again."
            .to_string(),
        "no-speech" => "The microphone heard no speech and stopped listening. Nothing was added to the box. Press \
                        the microphone and speak again; if it stays silent, check which microphone the browser uses \
                        and that it is not muted."
            .to_string(),
        "service-not-allowed" | "language-not-supported" => {
            "This browser could not recognise speech on this device just now, so nothing was heard and nothing was \
             added to the box. Speech is never sent anywhere else to be recognised. Type the instruction, or press \
             the microphone again."
                .to_string()
        }
        other => {
            let code = clean(other);
            let code: String = code.chars().take(40).collect();
            format!(
                "Listening stopped: the browser reported \u{201c}{code}\u{201d}. The words already in the box are \
                 still there and nothing was sent. Press the microphone to try again."
            )
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod browser {
    //! No browser: nothing ever reports support.
    use eframe::egui;

    pub fn ask_support(_ctx: &egui::Context) {}
    pub fn ask_languages(_ctx: &egui::Context) {}
    pub fn take_events() -> Vec<super::Event> {
        Vec::new()
    }
    pub fn prepare(_ctx: &egui::Context, _lang: &str) {}
    pub fn start(_ctx: &egui::Context, _lang: &str) {}
    pub fn stop() {}
    pub fn abort() {}
}

#[cfg(target_arch = "wasm32")]
mod browser {
    //! The Web Speech API, asked for on-device recognition only.
    use std::cell::RefCell;

    use eframe::egui;
    use eframe::wasm_bindgen::closure::Closure;
    use eframe::wasm_bindgen::{JsCast as _, JsValue};
    use wasm_bindgen_futures::JsFuture;
    use web_sys::js_sys::{Array, Function, Object, Promise, Reflect};

    use super::{Event, Support};

    /// The recogniser that listens, with the handlers it calls: kept
    /// until the next one replaces it, never dropped from inside one.
    struct Live {
        recognition: web_sys::SpeechRecognition,
        _handlers: [Closure<dyn FnMut(JsValue)>; 4],
    }

    thread_local! {
        static EVENTS: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
        static LIVE: RefCell<Option<Live>> = const { RefCell::new(None) };
    }

    fn push(ctx: &egui::Context, event: Event) {
        EVENTS.with(|e| e.borrow_mut().push(event));
        ctx.request_repaint();
    }

    pub fn take_events() -> Vec<Event> {
        EVENTS.with(|e| std::mem::take(&mut *e.borrow_mut()))
    }

    fn get(of: &JsValue, name: &str) -> Option<JsValue> {
        Reflect::get(of, &JsValue::from_str(name))
            .ok()
            .filter(|v| !v.is_undefined() && !v.is_null())
    }

    /// The page's `SpeechRecognition`, where it can be told to stay on
    /// the device: a secure context, the unprefixed constructor, its
    /// `available` and `install`, and `processLocally` on its instances.
    /// A browser without `processLocally` would take the assignment as a
    /// plain property and send the audio to its maker, so it gets none.
    fn constructor() -> Option<Function> {
        let window = web_sys::window()?;
        if !window.is_secure_context() {
            return None;
        }
        let ctor = get(&window, "SpeechRecognition")?.dyn_into::<Function>().ok()?;
        let prototype = get(&ctor, "prototype")?;
        let local = Reflect::has(&prototype, &JsValue::from_str("processLocally")).unwrap_or(false);
        let asks = ["available", "install"]
            .iter()
            .all(|name| get(&ctor, name).is_some_and(|f| f.is_function()));
        (local && asks).then_some(ctor)
    }

    /// `{ langs: [lang], processLocally: true }`.
    fn on_device(lang: &str) -> Object {
        let o = Object::new();
        let _ = Reflect::set(&o, &"langs".into(), &Array::of1(&JsValue::from_str(lang)));
        let _ = Reflect::set(&o, &"processLocally".into(), &JsValue::TRUE);
        o
    }

    /// Calls the static `name` of the constructor with the on-device
    /// options for `lang` and waits for its promise.
    async fn ask(ctor: &Function, name: &str, lang: &str) -> Option<JsValue> {
        let f = get(ctor, name)?.dyn_into::<Function>().ok()?;
        let promise = f.call1(ctor, &on_device(lang)).ok()?.dyn_into::<Promise>().ok()?;
        JsFuture::from(promise).await.ok()
    }

    /// The languages to try: the browser's own, then English.
    fn languages() -> Vec<String> {
        let own = web_sys::window()
            .and_then(|w| get(&w, "navigator"))
            .and_then(|n| get(&n, "language"))
            .and_then(|l| l.as_string())
            .filter(|l| !l.is_empty());
        let mut langs: Vec<String> = own.into_iter().collect();
        if !langs.iter().any(|l| l == "en-US") {
            langs.push("en-US".to_string());
        }
        langs
    }

    /// Looks at what the page has, and asks the browser nothing.
    pub fn ask_support(ctx: &egui::Context) {
        if constructor().is_some() {
            push(ctx, Event::Support(Support::Ask, String::new()));
        }
    }

    /// Asks the browser which language it recognises on the device: its
    /// own, else English. Reports [`Support::None`] when neither.
    pub fn ask_languages(ctx: &egui::Context) {
        let Some(ctor) = constructor() else {
            push(ctx, Event::Support(Support::None, String::new()));
            return;
        };
        let ctx = ctx.clone();
        wasm_bindgen_futures::spawn_local(async move {
            for lang in languages() {
                let support = match ask(&ctor, "available", &lang)
                    .await
                    .and_then(|v| v.as_string())
                    .as_deref()
                {
                    Some("available") => Support::Ready,
                    Some("downloadable" | "downloading") => Support::Download,
                    _ => continue,
                };
                push(&ctx, Event::Support(support, lang));
                return;
            }
            push(&ctx, Event::Support(Support::None, String::new()));
        });
    }

    pub fn prepare(ctx: &egui::Context, lang: &str) {
        let ctx = ctx.clone();
        let lang = lang.to_string();
        wasm_bindgen_futures::spawn_local(async move {
            let ok = match constructor() {
                Some(ctor) => ask(&ctor, "install", &lang).await.is_some_and(|v| v.is_truthy()),
                None => false,
            };
            push(&ctx, Event::Prepared(ok));
        });
    }

    /// The words of a `result` event: those of the results that are
    /// final, and those of the ones that are not.
    fn words(event: &JsValue) -> (String, String) {
        let (mut settled, mut hearing) = (String::new(), String::new());
        let Some(results) = get(event, "results") else {
            return (settled, hearing);
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let index = |name: &str, of: &JsValue| {
            get(of, name)
                .and_then(|v| v.as_f64())
                .map_or(0, |n| n.max(0.0) as u32)
        };
        for k in index("resultIndex", event)..index("length", &results) {
            let Ok(result) = Reflect::get_u32(&results, k) else {
                continue;
            };
            let Some(said) = Reflect::get_u32(&result, 0)
                .ok()
                .and_then(|best| get(&best, "transcript"))
                .and_then(|t| t.as_string())
            else {
                continue;
            };
            let into = if get(&result, "isFinal").is_some_and(|f| f.is_truthy()) {
                &mut settled
            } else {
                &mut hearing
            };
            if !into.is_empty() {
                into.push(' ');
            }
            into.push_str(said.trim());
        }
        (settled, hearing)
    }

    pub fn start(ctx: &egui::Context, lang: &str) {
        abort();
        let made = constructor()
            .and_then(|ctor| Reflect::construct(&ctor, &Array::new()).ok())
            .map(eframe::wasm_bindgen::JsCast::unchecked_into::<web_sys::SpeechRecognition>);
        let Some(recognition) = made else {
            push(ctx, Event::Failed("service-not-allowed".to_string()));
            return;
        };
        // On the device or not at all: without this the browser may send
        // the audio to its maker's service.
        let local = Reflect::set(&recognition, &"processLocally".into(), &JsValue::TRUE).unwrap_or(false);
        if !local || !get(&recognition, "processLocally").is_some_and(|v| v.is_truthy()) {
            push(ctx, Event::Failed("service-not-allowed".to_string()));
            return;
        }
        recognition.set_lang(lang);
        recognition.set_interim_results(true);
        let _ = recognition.set_continuous(true);
        let handler = |make: fn(&JsValue) -> Event| {
            let ctx = ctx.clone();
            Closure::<dyn FnMut(JsValue)>::new(move |e: JsValue| push(&ctx, make(&e)))
        };
        let on_start = handler(|_| Event::Started);
        let on_end = handler(|_| Event::Ended);
        let on_result = handler(|e| {
            let (settled, hearing) = words(e);
            Event::Heard { settled, hearing }
        });
        let on_error = handler(|e| {
            Event::Failed(
                get(e, "error")
                    .and_then(|c| c.as_string())
                    .unwrap_or_else(|| "unknown".to_string()),
            )
        });
        recognition.set_onstart(Some(on_start.as_ref().unchecked_ref()));
        recognition.set_onend(Some(on_end.as_ref().unchecked_ref()));
        recognition.set_onresult(Some(on_result.as_ref().unchecked_ref()));
        recognition.set_onerror(Some(on_error.as_ref().unchecked_ref()));
        if recognition.start().is_err() {
            push(ctx, Event::Failed("service-not-allowed".to_string()));
            return;
        }
        LIVE.with(|l| {
            // The one before it is over; it calls nothing of ours again.
            if let Some(old) = l.borrow_mut().take() {
                old.recognition.set_onstart(None);
                old.recognition.set_onend(None);
                old.recognition.set_onresult(None);
                old.recognition.set_onerror(None);
            }
            *l.borrow_mut() = Some(Live {
                recognition,
                _handlers: [on_start, on_end, on_result, on_error],
            });
        });
    }

    /// Stop listening; what was said so far still arrives.
    pub fn stop() {
        LIVE.with(|l| {
            if let Some(live) = &*l.borrow() {
                live.recognition.stop();
            }
        });
    }

    /// Stop listening and drop what was not reported yet.
    pub fn abort() {
        LIVE.with(|l| {
            if let Some(live) = &*l.borrow() {
                live.recognition.abort();
            }
        });
    }
}
