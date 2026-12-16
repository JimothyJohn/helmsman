# The Helmsman UI

What the browser app is, agreed with Nick on 2026-10-31 (interview). Build to
this; change it here first when a decision changes.

## Principles

- **Structured Text and its live diagram, nothing else.** The diagram is a
  view of the ST. On it the user edits the layout and toggles inputs; code
  changes are typed in the editor or asked of the Agent (Nick, 2026-11-18:
  "on the diagram the user edits the layout and toggles inputs; code
  changes are typed or asked of the Agent"). The diagram's right-click menu
  holds Chat about this and the io.map items (Assign to device I/O…, Back
  to simulated I/O), none of which changes the code. What was built and why it
  went: docs/decisions/diagram-edits.md. (The node-graph Lab
  editor is gone.) **Names and set values are the exception** (Nick,
  2026-11-23: "I do want to be able to change set values, labels, and names
  on the visual panel, but I don't want to manipulate the logic"): Rename…
  on a block that names a variable and on an I/O row, Set value… on a
  constant or a timer's preset, a double click for either, and the code
  follows. Each is saved as one revision with a History entry, as a
  described change is, and Undo takes it back. The label is the variable's
  name; a label of its own is a later layer (TODO.md `label-layer`).
- **One app wherever it runs.** Served by a Pi, it talks to that Pi. Opened
  from the public site (docs/playground), it runs a simulated box in the
  page. Same screens, same buttons; the source is a setting, not a mode.
- **Runs in every engine, with or without a GPU.** Chromium (Chrome, Edge),
  Firefox and WebKit (Safari on a Mac or iPad) each need WebGL2. `make
  canvas-smoke BROWSER=all` and `NOGPU=1` drive all three headless, with
  hardware drawing and in software, on every PR (the `canvas-browsers` job).
  A browser with no WebGL2 shows a notice (loading/loading.js) in place of
  the app.
- **Two screens: Editor and Monitor.** No Lab, Live, Site, Demo, Andon or
  Playground modes.
- **Navigation is never lost.** The header is always there: project name,
  Editor | Monitor, Save, Deploy, login, and a ⋯ menu (Proposals with a
  badge when one waits, Upload, Download).

## Tooltips (Nick, 2026-11-23)

The key first, then what it does; two lines at most. A longer
explanation belongs in Help. `tips_tests` counts the tips over the limit
(110 characters, or more than one line break) and holds the count: it may
only go down.

## Look and feel (Nick, 2026-11-27)

The canvas must feel alive and professionally built. The theme basics stay
(Inter and Plex Mono, tonal fills, no outlines, radius 6, shadows in
`theme.rs`); what changes is contrast, motion, colour meaning and finish.

- **Contrast.** The canvas is the darkest layer; each layer of chrome above
  it is clearly lighter (about 10 to 16 levels a step, not 4 to 6). The
  chrome floats: the side panes, the Signals (bottom) pane and the toolbar
  sit 8 to 12 px in from the edges with rounded corners and a shadow, as the
  diagram's corner controls do. Primary text is near white, muted text is
  clearly muted, and body text, labels and port names each have a level of
  their own. Light mode is the same in reverse; the `ink()` contrast tests
  hold.
- **TRUE glows, FALSE is flat.** One look for each on wires, block
  chips, I/O cards, lamps and status text (a lamp's FALSE is red: below;
  a Trend lane takes its own colour: "Signals pane" below). TRUE is green at full brightness with a glow (two wide faint
  under-strokes, about 5x width at 8% and 2.5x at 18%, under the core) and
  slow even dots flowing source to sink along a live TRUE wire. FALSE is a
  thin flat muted grey: no glow, no motion. A chip eases or flashes briefly
  when its value flips. On the light page a glow does not read: TRUE is a
  heavier stroke in saturated green, the dots stay. Motion runs only while
  the program runs and the page is visible (repaints gated on both);
  off-screen wires are culled before the glow is drawn.
- **TRUE is green, never yellow.** Yellow is brand, selection and focus
  only (the wordmark, the active tab, Deploy, a selected item), never a
  signal state. The one exception is a Trend lane, which takes its own
  lane colour whatever that is ("Signals pane" below). Green is also
  "running" and a lamp on. TRUE and FALSE are
  told apart by glow, weight and motion as well as hue; a fault on a wire,
  if ever shown, is dashed as well as red.
- **Lamps are green on, red off** (Nick, 2026-11-27): a lamp (an output's
  card in the I/O tab, a lamp on the Monitor) is green when TRUE and red
  when FALSE, whatever its name says (a lamp named `yellow` is green when
  on). Lit on a soft disc when on, dimmed when off. Everything else that is
  FALSE stays flat grey, except a Trend lane.
- **An I/O card at rest is its point** (Nick, 2026-11-27): icon, name and
  value on one line. Its three glyphs (code, diagram, Trend) show while the
  pointer is over the card or it is open, drawn over the right end of the
  first line on a backdrop of the card's fill (a soft fade at its left
  edge). The head's layout never depends on hover: a switch or a number box
  keeps its width as the pointer enters, and a click on a glyph goes to the
  glyph, not to the control under it. A simulated input's
  icon is lit when on and dimmed when off, as an output's is.
- **A BOOL's glyph shows its state in its shape too** (Nick, 2026-12-02):
  in the I/O tab, in the list and in the grid, an input drawn as a switch
  or a selector is thrown to one side when on and to the other when off
  or unknown; a lamp has its rays only when on and is a bare disc when off
  or unknown. Pinned by `ui_tests::io_glyph_state`.
- **A dot grid** on the canvas, panned and zoomed with the diagram, one or
  two levels above the ground, fading out as the zoom gets small.
- **Signals pane.** Thin lane separators and gridlines; a gradient under
  each trace (alpha about 0.25 to 0). Every lane is its own colour, the
  palette colour picked for it or the one its place gives (Nick,
  2026-12-01): a BOOL lane too, not the green and grey of a wire. Its
  name, its head and the value beside the head are that colour; TRUE is a
  filled step in it, FALSE a flat thin line in a muted shade of it. Its axis
  reads TRUE/FALSE or is unlabelled, not 1.0/0.0. The pane is no taller than it
  needs to be.
- **Restraint.** Motion on live TRUE wires and value flips only: no ambient
  animation, no animated chrome.
- **Finish.**
  1. Nothing is clipped: blocks size to their content, the Signals label
     column sizes to its longest name, and anything that must be cut shows
     its whole text on hover.
  2. Nothing collides: value badges clear of wires, no stacked ghost
     outlines behind blocks, and Fit leaves room for the floating controls.
  3. A counter is coloured only when it is not zero (no red ⊗ 0).
  4. No stock egui widgets show through: the collapsing triangle, the
     slider thumb and the checkbox are painted to match the glyphs.
  5. One voice per role: mono for code and live values only, Inter for
     everything else; live numbers have a fixed width.
  6. Numbers: decimals chosen per signal, units where known, numeric
     columns right-aligned.
  7. Alignment: spacing on a 4/8 pt grid; hairlines and rect edges snapped
     to physical pixels; a pane's controls share one left edge and width.
  8. Port labels read clearly or are not drawn.
  9. Icons share one stroke weight, size and baseline; Stop is neutral
     with its glyph alone (red is a state, not a button colour).
  10. Hover and press ease over about 80 to 120 ms; keyboard focus shows a
      visible ring.
  11. No empty space that reads as broken: an empty area collapses or says
      in one line what goes there.
- **Held by tests, not taste** (`ui_tests`): no glyph clipped by its widget
  or block; no text rect overlapping another block or label on the canvas;
  no error or warning colour on a zero count; no YELLOW on a signal-state
  draw path.

## Editor (desktop and tablet; a phone opens the Monitor)

- **One header row (48 pt, in a card with 8 pt above and below it, so
  the row's middle is the card's middle):** on the left the brand wordmark (the
  stencil encoder mark and "Helmsman", a link to the site; the name is in
  the canvas's own text face until the brand's face is bundled) and one
  menu, a three-line glyph (Nick, 2026-11-23): File (New project, Copy
  project, Save, Deploy, Upload, Download),
  Edit (Undo, Redo, Go to definition, Cross references), View (Editor /
  Monitor, Structured Text, Files, Devices, the right pane, Tab to the right, the Agent's tabs, Trend,
  Zoom to fit, the layout items, Scan detail for an engineer, and Light
  mode: dark by default, the choice kept per browser with the layout) and Help
  (Help and Keyboard shortcuts on the site, About Helmsman: version,
  build, licence, and on a box its certificate fingerprint) are its
  submenus, on a desk as on a phone (hooks `bar menu`, then `bar file`,
  `bar edit`, `bar view`, `bar help` once it is open).. After them
  the program's state, green running, red stopped or faulted (a box: its
  link). On the right the project's name, its edited mark, a "n waiting"
  badge when proposals wait, the Editor | Monitor toggle (a glyph a
  side since 2026-11-13, `< >` and a screen; a click on either side
  flips it), Sign in on a box, and ? in the very corner (help
  on the site). Proposals and "Simulate in this browser / Back to this
  box" are View items. A fault, a deploy under way or a stale file shows
  on a line under the header only while it lasts. Below the narrow width
  (a phone) the wordmark, the state and the "simulation" tag are hidden,
  the project's name is truncated, so the two groups
  never overlap (2026-11-08).
- **Glyphs over the diagram's top-right corner:** run/stop, step and
  restart (the simulation), then save, upload, download. Strokes in the
  brand colours; each tells its key on hover.
- **Bottom panel**, the whole bottom strip from the far left, under both
  side panes, collapsible and resizable (View › Trend, Alt 2), always the
  Trend (Nick, 2026-11-23: no tabs). Each lane is drawn as an EKG: a
  write head sweeps left to right, the newest sample a bright point at
  the head with its number beside it, the trace behind fading with age,
  and at the right edge the head wraps to the left over the oldest trace
  with a small blank ahead of it. One Window slider, logarithmic from
  100 ms to 10 min, sets how long a sweep takes (Nick, 2026-11-02); a
  stopped program leaves the head still and asks for no redraws. The
  inputs and outputs a described change adds are pinned at the bottom
  and their lanes pop for a second and a half; at the cap of six the
  oldest pin nobody chose makes room, and the engineer's own stay. It
  opens 320 pt tall (the diagram keeps about 430 pt at 1280x800). The
  signals to pin start folded into one button a device, then Simulated
  and Other, with how many are on, as on the box page (Nick, 2026-12-14:
  "I want them to be collapsed so they don't take up so much room";
  `signal_picker::designated_groups`); a click opens a device's signals.
- **Log**, the bottom panel's second tab beside the trend (Nick,
  2026-11-26: they are historic and run long; under the left pane's tabs
  from 2026-11-23), the two tab glyphs stacked at the panel's left, the
  tab shown kept per browser. The standing notices sit above either tab.
  They hold the last 200 things the page had to say, filtered by level
  with the counts on the filters: info, warnings,
  errors, with the error count beside the tab; every level is listed to
  start (2026-11-26; errors only before, which left Nick with counts and
  no rows). The tab goes red while an error stands or one came in unread,
  and a shut bottom panel opens on them when an error arrives; so a
  fault or a refused deploy is still there to read after the line under
  the header has gone. An Agent outcome is one short line there, its
  whole text on hover and in Copy all; Copy all and Clear are icons
  beside the filters, Clear emptying the log and its counts.
- **One pane of tabs, on the left, the Agent first** (Nick, 2026-11-13:
  two side panels by default was too many; one keeps the diagram wide and
  the focus where it is most of the time). All six tabs start there:
  Agent (shown), Code, I/O, Devices, Files, History. A tab's glyph
  dragged to the window's right edge (96 pt, lit while a tab is dragged)
  docks it in a right pane (236 pt) that exists only while it holds a
  tab; dragged back onto the left pane it returns. Alt Shift 5 sends the
  left pane's tab to the right and shows the one under it on the left.
  The tabs shrink to share one row with the chevron (24 pt at the least,
  then they wrap). Kept per browser (`dock=2` in the layout text; a
  layout from before is read with its panes reset).
- **Tabs reorder, hide, and the arrangement saves by name** (Nick,
  2026-11-15; `pane_layout.rs`). A tab's glyph dragged along a row of
  tabs takes the place marked there (in its own pane a reorder, in the
  other pane a dock at that place). A tab's right-click menu hides it
  (`hidden=` in the layout text); its View item, or anything that opens
  the tab, brings it back at the end of the left pane. View › Pane
  layouts… lists four ready-made layouts (Default, Programming,
  Commissioning, Monitoring) and the browser's own (at most 32, names up
  to 40 characters, `helmsman-canvas/pane-layouts`): each is where every
  tab sits, which tab each side shows, which panes are open, the bottom
  panel's tab, and the three pane sizes. Light mode, word wrap, trend
  colours and the diagram's arrangement are not part of one. Export
  downloads the browser's own as `helmsman-pane-layouts.json`
  (`helmsman-pane-layouts 1`); Import reads such a file as hostile (64 KB
  at most, unknown tabs dropped, sizes held to 120..1600 pt, a name
  already kept replaced, a ready-made layout's name taken in as "NAME
  (imported)"). Names match without regard to the case of ASCII letters.
  On a box's page the popup has a third list, On this box: the layouts
  the box keeps (`GET /api/pane-layouts`, read when the popup opens and
  after each change, and read as a file is), so any browser that opens
  the box offers them. An engineer puts one of their own there with To
  box and deletes one with Delete; for anyone else both are greyed and
  say why.
- **Panes collapse** from their chevron, their Alt key, or a double click
  on any of their tabs (Nick, 2026-11-07), on either side.
- **The tabs (left pane 320 pt):** Files (a heading naming where the
  projects are kept, "Files in this browser" or "Files on the box", then
  the projects in two sections that fold with a click and are
  remembered, My Files and Examples, none on a box; the
  open one expanded with its files under it, Nick 2026-11-13: no
  separate files section and no program tree, the diagram's crumbs
  reach the POUs; a right-click on a project offers Copy, Rename,
  Delete and, on the open one, Paste, on a file Copy, Paste, Duplicate, Rename and
  Delete with an app-wide clipboard so a file pastes into any open
  project, and on the blank space New project and Paste; New project and
  Copy project are also the File menu's first items (a new project opens
  on a saved `main.st` holding the playground's starter, Nick 2026-11-24); the Delete key
  deletes the row last clicked, a double click on a file opens the Code
  tab, every delete is confirmed in a modal at the screen's centre, and
  the earlier iterations of the program, `vN.st`, fold under one
  "earlier (n)" row with `main.st` marked as the one running; the running
  program, open, carries a → that deploys it again with the latest edits
  (Nick 2026-11-08); the Code tab's header has Deploy at its right end as
  a filled green button with a black arrow, bigger than the glyphs, a
  magnifier beside the file's name for Find, Replace and Replace all, and
  no compile status while the code compiles: a red ✖ with the count when
  it does not, which goes to the first error's line (Nick 2026-11-23).
  Ctrl F is the program's find even with the keyboard off the canvas
  (loading/loading.js hands the key over),
  In the Code tab's editor a list of the project's names drops down under
  the caret as a word is typed (two characters, matched anywhere in the
  name; Tab or a click takes the highlighted one, Up and Down choose, Esc
  closes it, Enter stays a new line; Nick, 2026-12-13, `crate::complete`, the Describe tab's
  rules above). Closed, Tab indents and Enter breaks the line as before.
  Devices (Nick, 2026-11-02: the I/O map's devices as a tree like the file
  system's, each with its points under it, live values and the link's
  state, which on a box says the protocol a device by its profile is
  reached over and whether the link is slow (2026-11-12); on a box the
  open project's `io.map`, else the map the box runs; under the map's
  devices, **Scan for Device** lists what answers and a click adds one by
  its name (Nick, 2026-11-26; a **+** that opened the New device form for
  a few hours before that, and before it "On the
  network", Scan, Scan and add, the IP address Ask and Advanced are gone;
  until then Scan listed what answered, `POST /api/devices/discover`, and
  Add by click wrote a library device as `device NAME device:PROFILE
  IDENTITY`).
  No signal is written and no protocol, address, byte order or cycle
  time is asked. **A device's I/O is added one point at a time**
  (`device_io.rs`, Nick, 2026-11-15: every channel is available, and
  none shows in the project until it is added). Under a device's name a
  row offers **+ Add I/O** with the count of channels left, known from
  the profile the project holds (or the form's catalog for an E1213 on a
  typed protocol). The picker lists them as Inputs and Outputs, narrowed
  by a search field (every word in the channel's name, direction or
  type); a click writes one `ch:` signal after the device's lines, named
  `NAME_channel`, and declares that variable in the program, and the
  picker stays open. "For" gives the next channel to a program variable
  that is on no device or on the box's own channels (its old line goes).
  A device nobody knows the channels of, and any device under Advanced,
  takes a point by its address. A point's right-click has Remove… (asks;
  the variable stays). A device with signals the program has no variable
  for (every channel, as Add wrote them until 2026-11-15) offers Remove N
  unused, which asks first. The New device and Edit forms hold settings
  only: Edit is the name and the address (2026-11-26), and Save writes
  the device's signals back as they were. The agent's listing in the
  playground names the channels not added (`device_io::describe_free`);
  the box's `list_devices` does not yet. The New device form
  has, on a box with an agent, **From the vendor's file…** (on a found
  device the library did not know until 2026-11-26) (`device_vendor.rs`, Nick,
  2026-11-15). It picks the vendor's file (an EDS, an IODD, a PDF manual
  or a text file: text up to 1 MB, a PDF up to 2 MB), posts it to the box
  as a drop-in (`POST /api/dropins`, the file name cut to `A-Z a-z 0-9 . _ -`
  and 100 characters, read as prose or as a PDF) and, once the box has
  answered 201 with the drop-in's id, sends the agent one chat message
  asking for a device profile with `dropins: [id]` (`POST /api/chat`, a
  new conversation). The message names the drop-in by its id and kind and
  the device by its numbers and address, never by the file's name or the
  name the device sent. Every refusal is said in words beside the button
  (too large, wrong type, not UTF-8, 401, 403, no answer) and says that
  nothing was sent to the agent; the button is offered to an engineer or
  integrator on a box whose agent can be asked, and everyone else reads
  why it is not. While the agent works the note says so, and when its turn
  ends the note carries what it said or why it failed. The profile it
  proposes appears in the section below. After that profile is saved, the
  found device's row offers **Add** with it (the project's own file, its
  channels listed in the same form as a library device's); the match is
  the device the file was sent for, kept for the page's session.
  **A profile the agent proposed**
  (`device_proposal.rs`): while the box holds one (`GET
  /api/device-profile/proposal`, read every 3 s while someone is signed in
  and the tab is open), a section at the top of the tab shows the device's
  maker and model, its name, Save profile and Discard, the agent's summary
  and the channels (name, direction, type, unit, safe value; each point on
  each protocol in the hover). The device's name and every channel's name
  are edited in place. Save sends the id it read, the open project, the
  name when changed and the renames (`POST .../accept`); the box reads the
  renamed text again and writes `NAME.device` as a new file, never over
  one that exists. The tab then reads the project again and lists the
  saved file's channels as the project holds them. A refusal is shown
  where it belongs: a problem at a line beside the channel on that line, a
  bad or taken name beside the name, the rest above the buttons; a newer
  proposal (409, or a different id on a read) replaces the one shown and
  keeps the names typed where the channel remains. Only an engineer is
  offered Save and Discard. **Device configuration**
  (2026-11-13, `devconf-canvas`, `device_config.rs`): under an open
  device whose profile has `configure moxa-e1200`, a Configuration section
  reads first, in words: the firmware, what the outputs do if the box stops
  (the device's watchdog), which outputs switch on at power-up, whether
  EtherNet/IP and the RESTful interface are on, and how many settings differ
  from the project's saved `ID.devconf` (the lines on demand). One Actions
  control holds the engineer's work: Save a snapshot; Change a setting (the
  watchdog and its time, each output's safe value, EtherNet/IP, RESTful),
  staged on the device and marked "Staged, not applied yet" until Apply;
  Apply (restart), which says first that the device is offline for about
  21 s and, when the box answers 409, names the modules it would interrupt
  and asks again; Restore from snapshot (the IP address stays as it is);
  the stored console password (write-only, the field never shows a value)
  and Change the console's password. Everyone else sees the controls
  disabled with the reason as the tooltip. Errors are the box's own words.
  A
  right-click on the blank space adds a device as a file is added: a
  form in the centre, name, protocol (Modbus TCP, EtherNet/IP), address
  and settings, written as one `device` line of `io.map`; Import device…
  takes a vendor's EDS, which joins the project as `NAME.eds` and fills
  the form in (EtherNet/IP, `eds=NAME.eds`); the box reads the file from
  the project when the map loads (2026-11-02, `device-import`); and Use
  this device on a found one, the form filled in by identity
  (`cip=V:P:S`) with the library's name and profile (2026-11-02,
  `devices-repo`); the same listing, network
  included, is the context the agent gets, in the page and as the box's
  `list_devices` tool; under that, "Plant states" (2026-11-02,
  `sim-feedback-devices`): the quantities the project's plant model
  keeps, marked `{state [unit=U] [measured_by=NAME]}` on their VAR line
  (the IEC pragma the compiler skips), each with the simulation's value,
  the map `in` signal that measures it on the real machine (found by
  name: the state's, `NAME_in`, `NAME_raw`, the name without its unit
  suffix, or the attribute) or, unmeasured, the sensor kind that would
  (level transmitter, pressure transducer, RTD, encoder, flow meter,
  load cell, counter input, a switch); a right-click on an unmeasured
  state offers Add a sensor…, a form in the centre (signal name, the
  map's device, point, unit) that appends the `in` line; a measuring
  signal that is one of the program's inputs, in the state's unit and
  not a `_raw` count, stands in for the model's variable in the
  simulation (it is written into each instance before every scan, so
  the model runs from the sensor, set in the I/O tab); the agent's
  context carries the same list, so it can suggest and reason about
  what the machine does not measure yet) and Code (the Structured Text
  editor). One width
  for every tab (320 pt since 2026-11-10, so the Code tab holds 27
  characters a row); Alt Shift 0, Alt Shift 4 and Alt Shift 1 open the
  pane on its tab, or shut it when that tab shows.
- **More tabs:** I/O
  (values; inputs the diagram does not show) and Agent. A Palette tab of
  the glyph library's pieces to drag onto the diagram was there from
  2026-11-12 to 2026-11-14 (Nick: it goes against the agent-first
  design; it may come back for fine tuning or a hint to the Agent). (The Requirements
  tab of 2026-11-05, a list of requirements in plain words with the agent
  writing the test behind each, is archived since 2026-11-08 under
  `crates/helmsman-canvas/archive/requirements/`: the scenarios the Agent
  writes with each change are the tests. `test_NAME.st` files still run,
  after every build change and before Deploy and "Use this code" in the
  page, when a project opens, after each save and before a deploy on a
  box; a red one refuses neither: it is said with the deploy as a
  warning that names the test. Test files stay out of
  the Files list.) Agent (Nick, 2026-11-05, `crate::instruct`, the
  same on the page and on a box: no conversation. The tab is an
  instruction box, Send or Stop, Undo, and after an answer a status line
  and the Agent's one-sentence reason. In the simulation the box is on
  top, one row growing to four and scrolling inside past that, eased over
  0.1 s; its buttons under it; then the answer area down to the bottom of
  the tab (Nick, 2026-11-23 evening. That morning he asked for the box at
  the bottom growing upward; tried, the answer area sat where the box had
  been and took no click, and he could not find where to type). A click on
  the answer area puts the keyboard in the box. A question is a card in
  the accent colour between the buttons and the answer area, never a row
  inside the answer. A question that has arrived stays until the engineer
  answers it, sends a new instruction (its card replaces this one) or opens
  another project (Nick, 2026-12-01: "the user should always have the
  opportunity to answer a mandatory question"). Stop, a failed run, a
  refusal or a held change do not remove it, and one that arrives after the
  run has ended is shown. While the instruction is not under way the card
  says the question can still be answered; the answer then sends the
  instruction again with it, as a new run (a change held for Apply stays
  held until the new one takes its place; Apply or Discard of that change
  closes a question nobody answered). The first answer is the one to
  take: it wears the Enter symbol, and a new press of Enter (no modifier,
  not a repeat, the key up before it; a key that was already down is not) picks it while
  the box is empty or holds only the instruction put back after a failed
  run, untouched. Who had the keyboard when the frame began decides (another
  field's Enter is its own; no menu open), the key must have been seen up
  since the window gained focus and since the question opened, and Enter
  does nothing at all for 0.5 s after the question shows. The press that
  sent the instruction never answers a question that comes after it; with
  text in the box Enter sends the text. A question whose instruction ended
  with a reply or a failure is not answered by itself: a reply in words or
  a failure leaves it open, and one more click or Enter sends the
  instruction with the answer. No example prompts in the empty tab (he found them
  confusing). The output can be selected. The arrows restore the prompt and the output of the step
  shown and log nothing; the clock after them turns the answer area into
  the searchable list of versions. No "Stop and reset" checkbox: a
  described change runs at once in the simulation unless View › Reset
  after a described change is on. Shift
  or Ctrl Enter goes on with a list (`- `, `* `, `1. `, ending it on an
  empty item) and Tab indents; while the Agent works the box shows the
  instruction sent, greyed.
  **Names as you type** (Nick, 2026-12-13, `crate::complete`; the Code
  tab's editor has the same): the word before the caret, from two
  characters, is looked for inside the names of the open project and the
  I/O (anywhere in a name, not only its start, any case); up to eight show
  over the caret (under it when there is no room above; under it in the
  editor) and follow it, exact match first, then those that start with
  it, then the rest, each with its kind (`BOOL input`, `TON`), in the
  spelling the program declares. The list opens only while typing, never
  with the caret inside a name and never in a read-only editor; a name
  taken in the editor is an edit like any other.
  The list is drawn on its own layer, so a panel never widens for it. Up and Down
  choose, Tab or a click puts the name in place of the word, Esc closes it
  until the word changes (the field keeps the keyboard). Enter is never
  the list's (decided 2026-12-13): it sends, answers or deploys exactly as
  before, and closes the list. While the list is open its Tab is taken, so
  it indents nothing. Closed, every key does what it did. "Design a machine…" takes the description and, in the same window, pasted
  text or `.md` and `.txt` files (`crate::documents`, Nick, 2026-11-23: one
  entry, not a second "From a spec" button), with the total against the cap.
  "Design a machine…" (`crate::design_step`, `crate::design_ui`;
  card `design-step-canvas`) asks a strong model for a whole machine's
  control system design: a window takes the description, the tab shows
  the elapsed time and the model's thinking summary while the turns come
  (minutes; Stop keeps nothing, a stream that stops early offers Carry
  on), then a card (parts, requirements, build steps, what stops the
  Agent building from it) and a window that reads the design a section at
  a time. Keep puts it in the project as `design.md`; the tab then offers
  Build steps 1 to 6 of 19, the next six on the next press, each step
  asked with the design's own brief. On a box it posts to `/api/design`;
  in the simulation it asks the relay's design entry and shows the
  entry only while that says it is open (and says when it is closed or
  the hour's allowance is used). A change that lands
  runs at once and is seen on the canvas, marked, with nothing written in
  the tab (its reason goes to the Log). One that does not is an
  error in the Log (their red count, and they open), the box is
  outlined red, and one red line opens the Log. Undo is Before /
  After there: the file swaps at once between the version before the
  change and the change, compiled and running, each marked green and red
  against the other; nothing is saved (Save keeps the version shown), and
  an edit ends the swap. On a box the tab keeps Undo and the three-row
  box: a box's change goes through a deploy. Send updates the open file: one
  request carries the whole file in its scope, the program and its
  errors, and the last 5 instructions carried out on that file, read back
  from its History revisions. `verify::check` runs the answer on a copy
  with its scenarios and the requirement tests; a red one goes back with
  what failed, up to `verify::RETRIES` times, and if it is still red
  nothing is written and the tab says why. Green is written into the file
  as one revision whose History entry records the instruction, the
  reason, the scenarios and the failed attempts; the scenarios are kept
  as test files, and Undo restores the revision before. On a box (card
  `agent-on-box`) the same message goes to `POST /api/chat` with the
  session cookie, a new conversation per instruction; the change is a
  PUT, Undo the box's restore, and a proposal the box stores instead is
  offered for review under Proposals with nothing written. A line on top
  says whether the box's agent is online, offline or not configured;
  signed out, Send stays off. The agent edits only what is in focus (Nick 2026-11-01,
  interview 2026-11-02, card `agent-scoped-edits`): the open file by
  default, the lines selected in the Code tab or the block picked in the
  diagram (its statement, while the diagram is of the editor's text) when
  there is one; a line above the instruction says which ("Editing: main.st",
  "Editing: lines 12–30 of main.st", "Editing: block Motor1") and by which
  rule, with Whole file to drop the selection or pick. The scope goes to
  the model in an `<edit_scope>` envelope (`scope.rs`, `apply`): another
  file, lines outside the selection, a block's neighbour, several code
  blocks, the envelope markers or no change at all are refused, saying
  what it tried to touch, and nothing outside the scope changes, byte for
  byte. With a built-in example open (read-only) the scope is a new
  project: the first answer asks for the program's name in a popup
  ("Use this code") and lands in that project as `main.st`). On a Pi the Trend opens with
  the box's history of each pinned signal (the last 10 minutes), then
  streams; pins are the signed-in person's, kept by the box across
  restarts (history is not), or the browser's when signed out.
- **NOT is a bubble** on the pin it feeds (or the output it inverts), the
  FBD convention, not a block of its own. Display only.
- **Icons on blocks:** one character at the header's left, from the
  project's `icons.map` (`WHAT = ICON` a line: a block type, a name, or a
  prefix with `*`; the project's rules over the built-in ones for the
  standard blocks: T for timers, # for counters, ↑ ↓ for the edges, S R
  for the bistables, ~ for `BLINK_PATTERN`). Zoomed out past where the
  label is drawn, the icon stands alone at a readable size.
- **A fit never goes below a legible zoom** (0.75, about 9 px type): a
  diagram too big for the view at that zoom shows its left part and you
  pan, instead of shrinking to one-letter labels. Controls on blocks cut
  their text instead of wrapping it.
- **Selecting blocks (Nick, 2026-11-16).** Drag on empty space to draw a
  box; the blocks it touches are selected (Shift or Ctrl/Cmd adds). Shift
  or Ctrl/Cmd and a click toggles one block. A plain click on a block
  selects that block alone; a click on empty space, a click anywhere off
  the diagram (the Describe tab aside, where the selection is used) or Esc
  deselects (Nick, 2026-11-17). Only a released click changes the
  selection: while the button is down the highlights stay, and a box
  being drawn shows what it touches. The proposal review's diagram takes
  the same gestures. The selected blocks are outlined blue and are the
  Agent's focus: they show as chips after the collected ones (an x
  deselects), go with the next instruction, and say how many more are
  selected than the eight an instruction carries. Dragging empty space no
  longer pans the diagram: Space and a drag, or the middle button, do; the
  arrow keys too, and the wheel zooms (no W A S D since 2026-11-26: those
  letters are view keys). Hovering empty space says nothing.
- **Find on the diagram (Nick, 2026-12-14: "a search feature that allows
  the user to find instances of a node/variable/IO point whatever on the
  canvas like you can do with the Find and Replace feature on the code ...
  quickly jump to points of interest, when highlighted it will show parent
  and children connections like when you click on them now").** Ctrl F
  opens it when the diagram has the keyboard or the pointer (the Code
  tab's find when the editor has it), and so does a magnifier left of the
  corner controls. A box over the diagram's top right: the query, "3 of 7"
  or "No matches", next and previous, a whole-words toggle (off at first,
  unlike the code's), close, and under it a scrolling list of the matches,
  each row the name and what it is (input, output, variable, block
  instance). Names only, as drawn (not block types, literals or comments),
  anywhere in the name, any case; each place a name is drawn is one match,
  in reading order, in the scope on screen only. Enter / Shift Enter step,
  a click on a row jumps, Esc closes with the current match left selected.
  The current match is picked as a click on its block picks it (what drives
  it and what it feeds lit, the rest dimmed) and the view eases to it, no
  closer than the current zoom; the others are outlined in violet
  (`Theme::find`). `st_find.rs`; hit names `diagram find` (box), `diagram
  find box`, `... next`, `... previous`, `... whole`, `... close`, `...
  row N`, `diagram find magnifier`.
- **The zoom only scales (Nick, 2026-11-26).** The zoom ladder of
  2026-11-23 (cards per statement, section and program, a rung picker,
  clicks that flew in) was removed: it was broken, and the diagram is
  always drawn as its blocks and wires. Folds the reader makes (a double
  click, the tabs, the CASE and interlock tables) work as before. In the
  diagram's bottom-right corner: a hand (while on, a drag on empty space
  moves the view instead of drawing a box; off by default, not saved with
  the project), zoom in and zoom out (one step about the middle, the
  wheel's limits) and fit, each a 44 pt glyph with a tooltip.
- **The box link's status counts down:** "reconnecting (retry in 2s)",
  ticking each second; every retry waits 2 s (it was 5 s, too slow:
  Nick, 2026-11-13).
- **What happens to the box is said in the middle of the screen**
  (`box_popup`, Nick, 2026-11-13). A first look that takes over 0.4 s
  shows "Connecting to the box"; a box that answered and went away shows
  "Reconnecting to the box" with the countdown (Hide, and Simulate in this
  browser once it is unreachable). Both are a window that leaves the page
  usable, so the last diagram can still be read. A page no box answers
  falls back to the simulation on the first failed look, not the third,
  and says so in a modal; once the simulation is up a second look goes
  in the background, one module list read, and a box that answers then
  is offered in a modal: Connect to the box, or Keep simulating. Nothing
  answers the second look: the modal says so, and no third look goes
  until View › Back to this box.
- **Why is the diagram itself:** tapping an output highlights the blocks and
  wires that drive it and dims the rest; tapping empty space clears it. No
  Why tab or panel.
- **I/O as cards (2026-11-16, `io_cards.rs`):** every input and output
  in the I/O tab is one card, not a fold on the diagram (an output's logic
  is spread over statements that are not next to each other). Nick,
  2026-11-16: "You just need to know their name, what triggers them in the
  real-world, and what the influence in the control scheme." So a card has
  the point, one line for what is wired to it, and one line for the first
  thing that drives it or that it affects, with "…" when there are more.
  A double-click opens the rest in place. The `< >` glyph finds the point
  in the code and steps through its uses; the diagram glyph lights and
  frames its blocks, running or not. A tap on an output lights the path
  that sets it, framed as the Q/E jump frames, no closer than the current
  zoom. List or tiles at the top; Inputs and Outputs fold behind their
  arrows. The diagram stays in source order. (Nick, 2026-11-23: a quick
  snapshot, minimal.) A row gives its long lines the room they need
  (a name, the wired line and the part in the scheme wrap inside the
  column instead of ending in an ellipsis; an input's button grows to a
  second line); a tile is flat (one thin outline, the same fill open or
  not, no growth under the pointer) and still cuts a name to its width.
  "Describe a start state" is an input to Helmsman: the values it finds
  are a proposal, and a rename it offers is a button that renames the
  point in every file on a click. Where the relay cannot answer it, the
  field says "Not available here" and its send glyph says why.
- **Assign to device I/O (2026-11-15, `assign.rs`, `assign_ui.rs`):** a
  program's inputs and outputs start on simulated or on-screen I/O
  (`in start bool box di:0`, `out speed int screen speed safe=0`). A device
  is added alone, and its channels join the project one at a time under
  + Add I/O (`device_io.rs`); the box binds a program port to the map signal
  of the same name. So assigning a port to a channel is a change of io.map
  lines, and every other line stays as typed. A channel with no line yet
  (one the device has and + Add I/O still lists) gets its line from the
  same code the picker's *For* uses (`device_io::add`: the options of that
  channel, its place after the device's other lines), named for the port,
  and the port's simulated line is removed. A channel that has a line no
  port is named after (a point added earlier under a generated name) is
  renamed to the port's name, keeping its type, point, options and comment.
  Three places, in the simulation and on a box alike. (1) The I/O tab: a
  right-click on a program input's or output's row offers *Assign to device
  I/O…*, which lists the free channels of that direction and type, those
  with a line and those without. (2) The diagram: a right-click on the Read
  block of an input or the Write block of an output offers the same item,
  whatever the diagram's edit gate says: it changes io.map and not the
  code, so on a box, or while the code is ahead of the diagram, the menu
  holds only it and says why the code's own items are off. On an input's
  block the click reaches the menu through the switch (or the box's force
  button) drawn over it. (3) The Devices tab: a right-click on a point
  already in the project offers *Assign to program input…* or *…output…*,
  which lists the unassigned ports (no map line, or one on the box or the
  screen) of its direction and type. A channel without a line is not on
  that tab, so there the picker's *For* is the way and this item is for the
  point that is. A port that is on a device offers *Back to simulated I/O*
  (also on the point that feeds it): as Remove does, the channel's line goes
  out of io.map and the channel is under + Add I/O again, and the port gets a
  box line as a new project's map writes it at the end of the file (a bool
  the box's next free `di:N` or `do:N`, an output of another type a `screen`
  line). An int or real input gets no line: a box accepts none for a
  simulated one, and the simulation shows its control. An item that cannot
  work is shown off with the reason in its tooltip: no free channel (add a
  device in the Devices tab first), the port or channel already assigned, a
  read-only example, or no engineer signed in on a box. A refusal that is
  reached anyway is a sentence in the notice and changes nothing. In the
  simulation the new text goes into the project's io.map and the project is
  unsaved; on a box into the open project's io.map buffer, which goes to the
  box with Save or Deploy. An I/O tab row's tooltip says where the point is:
  "On rio, DI-04" or "Simulated: not assigned to a device yet".
- **Simulated is one entry in the Devices tab** (Nick, 2026-12-05: "All
  of the simulated variables should be under their own Simulated device
  so that they can be organized easier"; `devices::group_simulated`).
  The map's points on `box`, `screen` and `sim`, then the program's
  inputs and outputs io.map has no line for, are listed under
  **Simulated**, last, with no Edit, Delete or + Add I/O. A right-click
  on one offers *Assign to device I/O…* (the I/O tab's item); a point
  with a line keeps Remove, Rename and What is wired here. The agent's
  text of the devices (`devices::describe`) keeps the map's own ids.
- **Inputs on the diagram:** in the simulation, an input's block switches
  or presses it, or takes a typed number (written on Enter). On a Pi, the same click **forces** the input, for an
  engineer only: the block shows FORCED in the warning colour, a banner
  lists every force with "release all", and forces end on logout or deploy.
  In the simulation a BOOL input named like a run permissive (`run`, `enable`,
  `en`, `auto`, `permit`, `allow`, or with one of them as a `_` part; `ready`
  only as the whole name, since `part_ready` is a sensor)
  starts on when its declaration gives no initial value (2026-12-13); `:= FALSE`
  keeps it off, and the push-button names (`start`, `stop`) are never on.

## Show Changes (Nick, 2026-11-27)

"When a change is deployed things can go absolutely haywire … We really
need to ensure the user knows EXACTLY what they're doing before making
changes and that the changes aren't supposed to be huge." Progress is
incremental: one small, understood step at a time, the start of written,
staged and slowly implemented specs.

- **A described change is held, never written on arrival.** A green answer
  (checked by `verify::check` as before) becomes the pending change:
  nothing is written, saved, run or deployed. The Agent tab shows its
  reason, its size ("3 blocks, 12 lines") and every output whose logic it
  changes by name ("switches MOTOR, LAMP"), then Show Changes and
  Discard (the green arrow by Send applies it; the Apply tick shows only
  where the arrow cannot, deploy off or refused). Send stays on while a change is pending, and its tip says that
  a new change will replace it (Nick, 2026-11-29: "add on top", not
  "throwing it all away"): the new instruction goes with what the pending
  change was (its instruction, that it was proposed and not applied, and
  every line of its warning and refusal) so the next answer can build on
  it. The pending change stays, and Apply still writes it, until an answer
  brings a new change to hold; after Stop, a failed request, a refused
  answer or a reply that is only words, it is still pending and the reply
  is shown. A pending change lives in the page; a reload drops it.
- **Speak instead of typing** (Nick, 2026-12-12: "simply describe
  what's happening"; `crate::dictate`). Where the browser recognises
  speech on the device itself, a microphone is the first button at the
  left of the Describe tab's row. A press listens (a red ring breathes
  round the button while the microphone is open), the next press stops.
  The words are typed at the end of the box as they are heard, the ones
  the recogniser may still change replaced as it settles on them; the
  box can be edited meanwhile. Speaking sends nothing: Send or Enter
  does, as for typed text, and that stops the listening (so does a note
  sent while the Agent works, and a question that takes the box, whose
  answer comes first). On-device only (Nick, the same day): the
  recogniser is asked for with `processLocally`, and a browser that
  cannot promise it (no `SpeechRecognition.available`, no
  `processLocally`, a page that is not a secure context such as a
  Skipper's) gets no microphone and no word about one. Whether the
  browser has a speech pack for its language (else for en-US) is asked
  at the first press and never at load: a headless Chromium 145 lost
  its whole page to that question (2026-12-13), so a page nobody
  speaks to does not ask it. While it is asked, and while a pack that
  is not installed yet downloads, the button is off; then it listens,
  or after a download the next press does. A browser that answers it
  has no pack loses the microphone and says so once. A press that ends in no words
  says why in plain words (microphone refused, none found, nothing
  heard, pack not downloaded), that nothing was added or sent, and what
  to check: on a red line of its own above the answer, which stays as
  it was with its offers (a microphone that failed is no outcome of an
  instruction), in the button's tip, and in Messages; the line goes at
  the next press or Send. A wait that runs out says it timed out and
  gives the button back: 15 s for the browser's answer, 5 minutes for
  a pack. The words the recogniser may still change are taken back only
  where the engineer's edits left them whole (typing after them leaves
  them in place, typing before them moves them), so the same words
  typed elsewhere are never removed, and nothing is taken back from a
  box the page itself refilled. Any send closes the microphone, by
  Send, an offer or a plan's button. The
  microphone closes when the Describe tab is not on show, since nothing
  would say that it listens. Reading the Agent's questions aloud is
  a later card (TODO.md `describe-read-aloud`).
- **Enter for the instruction, Enter for the answer, Enter for the
  deployment** (Nick, 2026-12-03: "Buttery smooth"). **One button** sits
  at the right end of the Describe tab's row (Nick, 2026-12-05: "even
  having 2 to me is tacky"): Stop while the Agent works with the box
  empty, and Send once something is typed in it, which adds a note to
  steer the run (Nick, 2026-12-05: "type up another response or an
  addendum that I can send while it's working"; `Instruct::add_note`):
  Enter or the button sends it, clearing the box brings Stop back. The
  box shows the instruction as its hint while it works. Nothing in flight
  is thrown away: every request after the note carries it (a plan's next
  step, a fix of what failed, a split), and an answer that would end the
  run and arrived after the note is held and asked again with it, a
  reply of words only (a question) and the answer to the request for a
  plan included. A note sent while a box plan's last step is being saved
  is not asked again (decided 2026-12-12): the plan ends as it would have,
  and its outcome lists the note as not sent. A plan is under way until it ends, the
  moment a step is being saved included: text typed then is a note too,
  which the next step carries, and a new instruction is Stop, then Send;
  the instruction put back unedited (Up) is no note, and Stop stays.
  Between steps the tab shows the wait line and the notes, not the
  step's outcome. On a box the note goes with every turn after it in the
  box's conversation. While the question card waits for its answer the
  box takes no note and its tip says to answer first; while the
  question is being asked, and once it is answered, it takes notes. A
  note is one line. A note is sent once a request carrying it got an
  answer from the service, an error status of its own included; a
  request that never reached it sent nothing (`Instruct::carried` at
  send, `Instruct::heard` on the answer). The tab lists each note as
  "You added: ..."; the change's History entry keeps the sent ones; a
  run that ends by any path, a plan on a copy that ends early included
  (held, named or applied), lists every note with its outcome and says
  which were not sent; those lines always show and are never counted as
  checks that did not pass. Up to
  8 a run. The green arrow
  (the Code header's black arrow on a solid green button at Send's
  height, `glyphs::deploy_wide`, "agent deploy") when the box is empty or
  holds only the instruction put back, and a change is held or an
  applied one waits for a deploy; Send otherwise. The arrow always
  breathes. With a change held, one press applies it as a version in
  History and goes on to deploy it ("run" in the page, `Act::ApplyDeploy`),
  so the held change has no Apply tick of its own while the arrow can do
  it. A plan with steps still to come shows no arrow: its steps write
  themselves. Re-deploying what already runs is the Code header's Deploy,
  not this button. Enter with the box empty is that button: a new press,
  never a repeat, not for 0.5 s after there first was something to
  deploy, not while a question is open (Enter is the answer's), a menu is
  open or the Agent works. Tab to the button, then Enter or Space,
  follows the same rule. In the page the deploy happens at once. On a
  box the press opens "What changes on the machine", after the applied
  change has been saved, and Enter there deploys once the sheet has been
  up 0.5 s (a new press again; with the keyboard on Cancel, Enter
  cancels); its Deploy button is green too.
- **A change with checks that did not pass reads as a warning, and says
  it can be deployed** (Nick, 2026-12-03). The held change lists them
  under "Warning: N check(s) did not pass. You can still apply and deploy
  this change." in the warning ink; after Apply the status line starts
  "Warning: the change is in the program and can be deployed, but …". A
  refusal stays red and is never deployable.
- **Show Changes** puts the proposed version on screen without running it:
  the Code tab shows the proposed file read-only with its lines marked as a
  diff draws (`+` green tint, `−` red tint), and the canvas shows the
  proposed diagram with blocks marked as Proposals marks them (added,
  changed, removed), with no live values, since it is not running. A
  banner over the canvas says "Proposed change, not applied: the machine
  runs the current program", with Show current, Apply and Discard, and
  beside its Apply the warning for an output the instruction does not
  name, as the Agent tab shows it. The machine (the simulation or the
  box) keeps running the current program the whole time.
- **One step is small.** The Agent is told to make the smallest change that
  does the one thing asked. One step adds, changes or removes at most 8
  blocks or 30 lines. An answer over that is not refused and nothing is
  typed again (Nick, 2026-12-02): the Agent plans the change in steps
  and each step that passes its checks is written by itself as a
  version in History and the next step asked for (Nick, 2026-12-05: "I
  don't want them to have to hit enter a million times"), until the
  last, whose outcome reads "All 3 steps applied. Step 3 of 3: ...". The
  marks (`agent_marks::PlanFrom`) compare every step with the file and
  diagram before step 1, so they grow as the steps come and end on the
  whole plan. A step Apply would refuse (a change that cannot be worked
  out, Apply off on a box) stays held, saying why. A step that is itself
  over the size is split once by the Agent; if no smaller steps come
  back (Stop aside) it is written as it is, and the outcome keeps "Step
  k: This step is bigger than usual: ... applied as it came. Look it
  over." to the end, as it keeps a step's warning for an output the
  instruction does not name. A step that fails its checks, or whose
  answer ran out of room and cannot be split, is tried again by itself
  once (Nick, 2026-12-05: "you should automatically try this step again
  and if it fails find a way to deploy what's been done with notes";
  `Instruct::retry_or_end`). Failing again, the plan ends there: the
  steps written are kept and run (on a box the arrow deploys them), and
  the outcome says which step was not done and why, with a "Not done:
  step k: ..." line for it and each step after it. Only a design's batch
  and a new project still run every step on a copy and write once; one
  that ends this way writes the steps it finished, with the same notes.
  A change of the logic
  of an output the instruction does not name is shown with a warning that
  names the output, and Apply stays on (Nick, 2026-11-29). The
  instruction names an output by its name (any case, `_` or space), by a
  plural or -ed/-ing form of it ("enabled" names ENABLE), by the name of
  the device the output belongs to in the project's io.map or, on a
  Skipper's page, the Skipper's I/O list ("turn on the motor" names the
  motor's ENABLE), or by the block in focus. A longer identifier is
  another name: `motor_speed_limit` does not name MOTOR_SPEED, nor
  `motor_2` the device `motor`. io.map's reserved words (box, screen, sim,
  module) are not devices and name nothing ("when the box starts" names
  no output on `box`), and neither does a device token that is no device
  name. Only -s, -es, -ed, -d and -ing count as forms of a name: "runner",
  "faster", "stopped" are other words.
- **Apply** writes it as before: in the simulation one revision that runs
  at once; on a box the project's file (a PUT), which runs only once
  deployed. Apply refuses if the file changed since Send. Discard drops it
  and changes nothing. Undo after Apply stays as it is. While an
  instruction sent over a pending change is waiting for its answer, Apply
  is off in the Agent tab and on the banner, and its tip says it waits
  for the answer (Nick's review, 2026-11-29: an Apply then threw the
  answer away); Discard stays on and leaves the request alone. Once the
  answer comes or Stop is pressed, Apply is on again for whatever is
  pending. Discard, or Apply refused for a moved file, puts the pending
  change's own instruction back in the empty box. A pending change goes
  only with instructions in its own project. With another project open,
  Apply for it is off in the tab and on the banner, and its tip names the
  project to open; Send in the other project is refused with a reason
  that names the pending change's project, since the page holds one
  pending change and a new one would replace it unseen; Discard still
  discards it and leaves the open project's box as it is (Nick's review,
  2026-11-29).
- **A change can become discard-only.** A change is made for a project by
  its name, and a name can be taken by another project. When this page asks
  to rename, delete or replace a project (a Replace of an upload, or a
  rename to or from its name), or a plain upload takes its name while the page still listed it, a change
  held for that name can never be shown or applied again, even if the
  request is refused, never answered, or the name is given back. Show
  Changes and Apply go off, the change stays held, and Discard still works;
  the tip on both says what happened and what to do: "This change is for
  MOTOR. This page asked to rename MOTOR to OLD after it was made: it can
  only be discarded. Discard it and describe the change again." (an
  upload says "A project named MOTOR was uploaded after it was made"). An
  instruction under way in that project ends the same way, with the same
  reason in its outcome, and nothing of it is held or written. A rename the
  page can see will fail (to the project's own name, or to a name the list
  shows as taken) is refused before anything is sent, with a note. While
  the box has not answered a rename, delete or Replace of the open
  project, Send and a kept design's Build are off and say to try again when
  it has answered. A new project of the same name afterwards works as any
  other.
- **Build waits for a pending change.** With a change pending, Build on a
  kept design is off on both pages, and its tip says to apply or discard
  the pending change first, so a build never drops it; with nothing
  pending Build is as before.
- **Deploy on a box opens "What changes on the machine"** and never deploys
  straight from the button or Ctrl Shift Enter. The sheet compares the
  project with the program the box runs now: each file's diff, the
  diagram diff with its counts, every output whose logic changes by name,
  the checks and, where the policy needs one, the replay's result (run
  before the sheet shows), the tier and who may apply it. Deploy on the
  sheet sends it; Cancel sends nothing to the machine. When nothing differs it says
  the box already runs this program and Deploy is off. Deploy in the
  simulation (the page's own program) is unchanged.
- **Later, not now:** running the proposed program in a trial simulation
  beside the live one before it is applied.

## Projects

- A project is a folder of free-form `.st` files that compile together; one
  or more PROGRAMs in it run as tasks.
- On a Pi: `/var/lib/helmsman-plc/projects/<name>/`. Many stored, one
  running. Opening or editing another project never disturbs the running
  one.
- **Save** writes the edited files (a draft; a file someone else saved
  since it was read is refused, and the page offers to reload it). Every
  save, upload, import and restore is a **revision** of the project on
  the box (Nick 2026-11-01, project-history; interview 2026-11-02:
  revisions, not git): the files as they were, who, when, what, and the
  Agent page the change came from when there was one. The left pane's
  **History** tab (a clock, Nick 2026-11-13) lists them newest first,
  each as one line saying what changed (the Agent's reason when it
  made the change, else what the save said), under Newer and Older that
  step through them (the Up and Down keys too). In the simulation a pick
  runs that version at once, its files in place and marked green and
  red against the version before it, as the Agent's changes are;
  nothing is saved (Save keeps it as the newest) and the newest is a
  step away. A double click opens the revision in the centre with a line
  diff against the project as it is and Restore (an engineer's, a new
  revision); on a box a pick opens that, since a version runs there
  only once deployed. The simulation keeps the newest twenty in the browser's
  storage the same way. Deploy snapshots in the store are untouched.
  **Deploy** saves first, compiles the open project, records a snapshot in
  the store (history and rollback keep working) and hot-swaps it in
  between scans; compile errors list file and line, and a click goes
  there. A revision's diff and a proposal's source diff draw as GitHub
  does: `+` on a green tint, `−` on a red tint, the row the pane's width.
- **Who:** only an engineer login edits, saves, deploys or forces. Anyone
  else watches: the ST is read-only and the write controls are disabled,
  saying why. Sign in and out from the header.
- **Download:** a `.zip` of the project folder (its `.st` files, the I/O map,
  settings). **Upload:** that `.zip` back, or single `.st`, PLCopen XML or
  L5X files into the open project (XML and L5X ladder converted to ST).
- In the browser simulation, projects persist in the browser's storage, with
  the same Upload and Download (the box's `.zip`). The built-in examples are
  read-only starter projects: Save keeps your own copy. Typing only checks:
  errors are marked after a pause, and what runs is unchanged, as on a box.
  Deploy compiles and runs the project in the page; one that does not
  compile is refused and the old program keeps running. A browser that
  keeps nothing (a private window) still works; the projects last until
  the page closes.
- **Glyph library** (Nick, 2026-11-12: "the app shouldn't even need
  words"). The panels' action buttons are glyphs too (2026-11-13,
  `glyphs::action`): Send and Ask for help a yellow paper plane, Stop a
  red square, Undo a hooked arrow; the Editor | Monitor switch `< >` and
  a screen. Words stay where they are the safeguard or the content:
  menus, form labels, dialog confirmations (OK, Cancel, Restore this
  revision, Use this code), Release on a forced input, Sign in, and the
  Devices tab's buttons until the device configuration work lands. One SVG a glyph in `crates/helmsman-canvas/assets/glyphs/`,
  rasterized to alpha masks by the crate's build script and tinted in the
  theme's colours when drawn (`glyph_lib`); redrawing one is replacing
  its file. Placeholders in the spirit of emoji until Nick draws the set.
  Today a glyph stands beside every point in the I/O tab, the box's
  signal list, the outputs list and the Devices tree: by the words of the
  point's name (`start_pb` a push button, `e_stop` an emergency stop,
  `mode_sel` a selector, a colour or `lamp` a pilot lamp, `alarm`,
  `interlock`, `phase`/`step`, `hmi`, `timer`, `count`, `latch`, `edge`),
  else a switch for a BOOL input, a pilot lamp for a BOOL output, a gauge
  for a number; a device by its driver (the box, the screen, an I/O
  module). The standard blocks on the diagram carry theirs in the
  header (timer, counter, latch, edge; `Icons::glyph`), where a rule of
  the project's `icons.map` naming the block or its type still puts its
  character instead.
- **Lamps** (Nick, 2026-11-12: the first screen should speak without
  words). An output named after a colour (`red`, `lamp_green`, `amber`,
  `blue`, `white`) takes that colour in the I/O tab's output text when on,
  and on both trends until a palette colour is picked for it. The fixture
  of lamps in the diagram's bottom-right corner (a traffic light, a row of
  pilot lamps) was removed 2026-11-26: the I/O tab shows the same.
- **Examples** (Nick, 2026-11-05). Six programs from the first chapters
  of a Structured Text book, a few lines each: Traffic light (first, Nick,
  2026-11-12), Blink, Read and write, Logic (AND, OR, NOT), Start/stop
  latch, Counter (`playground::EXAMPLES`).
  The worked machines and templates are gone. A click on an example asks
  for the program's name (prefilled, made unique) and opens the person's
  own copy; the example itself never opens for editing (a first visit
  shows the traffic light running). On a box the same list sends the copy as a `.zip`
  with an `io.map` made from the example's own ports, BOOL inputs on the
  box's `di` channels and outputs on its `do` channels, so it deploys with
  nothing wired; nothing else changes what the box holds, and a first
  install still seeds `line` alone, undeployed.

## Keyboard

CODESYS's default keys where the browser leaves them alone (its
"Shortcuts" help page, checked 2026-11-01); nothing on a key the browser
owns, checked on 2026-11-08 against Chrome, Edge, Firefox and Safari
(Ctrl D bookmarks, Ctrl B is Firefox's bookmarks sidebar, F10 the
toolbar on Windows, Alt 1 to 9 Firefox's tabs, Ctrl ] Forward); the
editor's own conventions stay (Ctrl S, Ctrl Z, Ctrl Shift Z, Ctrl F,
Ctrl G), as in every editor on the web. `hotkeys::BROWSER` holds the
browsers' chords and a test keeps the table off them. The page keeps the
browser's default off our keys. Ctrl is ⌘ on a Mac.
Save, Deploy, Upload, Download, Force, Release all, Undo, Redo, Go to
definition, Cross references, the step chords and Breakpoint act only on
the Editor screen; on the Monitor or Proposals they do nothing (Deploy's
key there used to deploy the hidden project). Ctrl Z and Ctrl Y go to the
focused text field alone, never to the editor's history as well
(2026-11-08).

| key | does | CODESYS command on that key |
|---|---|---|
| Ctrl S | Save | Save Project |
| Ctrl Shift Enter | Deploy | (Download has no key; Ctrl D is the browser's bookmark) |
| Ctrl Enter | Run / Stop the simulation | (Start is F5, the browser's) |
| Shift F8 | Stop the simulation | Stop |
| F8 | Step one scan (stopped); from a breakpoint, the rest of the scan | Step Into (Step Over is F10, the browser's toolbar on Windows) |
| Alt F8 | Sign in (box) | Login |
| Ctrl F8 | Sign out (box) | Logout |
| Ctrl Z, Ctrl Shift Z; Ctrl Y off a Mac | Undo, Redo in the ST editor | Undo, Restore |
| Alt Shift 0 | The Files tab | Devices view (Alt 1 to 9 are Firefox's tabs on Windows and Linux) |
| Alt Shift 1 | The Code tab (the Structured Text) | POUs view |
| Alt Shift 2 | Trend along the bottom | Modules view |
| Alt Shift 3 | The right pane, once a tab is docked there | Messages view |
| Alt Shift 4 | The Devices tab | |
| Alt Shift 5 | The left pane's tab to the right pane, the next one shown on the left | |
| Alt Shift D | Go to definition: the picked block's variable, at its VAR line | Go to Definition (Ctrl Shift D bookmarks every tab) |
| Alt Shift X | Cross references: every read and write of it lit, until the next click | Display Cross References (Ctrl Shift X is Firefox's text direction) |
| Shift F9 | Breakpoint on the picked block (simulation): the scan stops before it, framed in orange; Ctrl Enter goes on to the next stop | (Toggle Breakpoint is F9, Edge's reader; Ctrl B is Firefox's bookmarks) |
| Alt Shift F | Force the picked input: a switch flips, a number's field opens (on a box an engineer's audited force) | (Ctrl Shift F is Firefox's full screen on a Mac) |
| Alt Shift U | Release every force (box, engineer) | (Ctrl Shift U is Edge's Read aloud) |
| Alt ] | Into the picked block instance's diagram; a stopped simulation steps one scan | (Ctrl ] is Forward) |
| Alt [ | Out to the caller's diagram, the instance left picked; a stopped simulation steps one scan | (Ctrl [ is Back) |
| Ctrl F | Find: on the diagram when it has the keyboard or the pointer (names, outlined; a list; Enter / Shift Enter next / previous), else in the ST: every match marked, the current one brighter and scrolled to; Esc closes with the match selected | |
| Ctrl G, Ctrl Shift G | Next / previous match | |
| Alt ↑ | Up one level in the diagram | |
| . , | The next or the previous function block call, IF, CASE or loop on the diagram, zoomed in and framed (pointer over the diagram, nothing typed in) | (keys of our own; E and Q until 2026-11-26) |

Each menu item prints its key. Reserved, not built (TODO card
`hotkey-agent-reserved`): F2 / Shift F2 the Agent.

## Monitor (phone to wall TV; replaces Andon)

- **Why it was redone (Nick, 2026-12-05):** "Let's talk about the
  monitor, it is TRASH... it just looks bad... just fix it so that it
  looks professional, well-organized/thought-out, and something that's
  designed to be helpful for the layman that just wants to know if
  everything is ok and if not why". The first question is "is everything
  OK, and if not, why", so the page answers it before it shows anything
  else. Top to bottom:
- **Verdict (hit `monitor health`).** One full-width card: a coloured
  stripe, a large status mark (a tick, !, an X or a ? in a circle,
  painted, not a font glyph), the level in words (All good, Needs
  attention, Problem, No data) and a headline ("Everything is running
  normally"). Under it, at every level, the counts the page knows ("2
  programs running · 3 devices connected · updated just now"): a program
  with no current data is counted apart ("1 program with no current
  data"), never as not running, and under No data the line gives only
  how old the data is. Colour is never the only carrier: the word says it
  too. Up to three issues follow as rows (`monitor issue {i}`): what
  happened in plain words, then what to check in muted text, with no
  prefix; "+N more" opens the rest. The verdict is
  `monitor_health::health`, a pure function of the feed, so it is tested
  without a screen. Its sources: the box link (No data, grey: stale data
  is never green; the old red NO DATA banner is this card, hit
  `monitor banner` kept); each program (a fault is a Problem, stopped,
  held and starting need attention, no new data is No data); a Stop sent
  and not confirmed (a Problem; the red alarm under the toolbar stays);
  each device (not answering or lost is a Problem; slow, not reported
  yet, and restarting on purpose need attention: a restart the controller
  makes for the device's configuration, `restarting` in `/api/devices`,
  gives no wiring advice);
  signals set by hand and signals with no reading (need attention); an
  overrun in the last minute (needs attention: "once is harmless; if it
  repeats, the controller is too busy"). The worst level wins, a Problem over
  No data over Needs attention. The simulation adds a neutral chip that
  says it runs in this browser with no machine connected.
- **No data stays in view (hit `monitor no data`).** While the verdict
  is No data or the controller cannot be reached, and the verdict card
  is not on screen (a level down, or scrolled past its first line), one
  line over the scroll says "No data" and why.
- **Summary cards (`monitor card programs|devices|signals|scan`).** Three
  or four equal cards under the verdict, two or one to a row on a narrow
  screen: Programs ("2 of 2 running"), Devices ("3 of 3 connected"; in the
  simulation "Simulated", neutral), Signals (a box only: "none set by
  hand" or "2 set by hand") and Scan ("on time" or "ran late 20 s ago").
  Each has a lamp and a word; its tooltip lists the detail. A program
  with no current data is counted apart ("1 running · 1 no current
  data"). The engineer's "Scan detail" numbers (scan time, jitter,
  overruns; card `monitor-scan-time`) are, with the toggle on, in the Scan
  card's tooltip and its detail line; an operator never sees them (an
  overrun in the last minute shows for everyone).
- **Toolbar.** Crumbs on the left (the top one reads "All programs"), the
  transport right after them in one framed group, then "Scan detail" (an
  engineer's): the same controls, keys and tooltips as before. On a phone
  it goes under the crumbs.
- **Devices (box only; `monitor device {name}`), last on the page.** One
  row per device: lamp, name, Connected, Slow, Restarting, Checking or
  Not answering, and under it, in plain
  words, what to check (wiring, power, address) for a device that does
  not answer, or where the controller found it. What the controller
  reported (the driver's or the system's own words) is only in the row's
  tooltip, after "What the controller reported:". The reconnect notice is
  a wrapped row of the page, never a window over it, and says
  "controller". It is the first row, above the verdict, except on a
  Monitor with Controls, where it sits under them so no control moves
  when the link comes back (2026-12-16).
- **Watch more signals.** The picker, then the tile of the points picked.
  Nick asked on 2026-11-26 for the picker at the top; health is the first
  question now, so it sits right after the verdict and the summary cards,
  and before Outputs; the device list comes after the outputs.
- **Outputs.** A tile per program (its own outputs) and one per top-level
  instance with its key outputs, in a grid of tiles 280 to 420 pt wide,
  never one across the whole page. A BOOL is a lamp, green for TRUE and
  red for FALSE (card `monitor-lamp-polarity`), and the row says ON or OFF
  in words as well; a number shows its value. A tile's second line is the
  instance's type, or nothing; at the top level with more than one
  program it also names the program ("station in line"), since two
  programs can have an instance of the same name. The program's state also stays in the
  app's header: each program's name with its state's lamp (green running,
  red faulted, yellow held, grey stopped or stale) and the state in a
  word, its tooltip with the fault, who stopped it and the scan load.
- **Bottom:** the Editor's own Log and Trend panel, one open or
  shut state and one tab between the two screens.
- **Tap a tile:** the same tiles one level down (that instance's instances
  and outputs). The breadcrumbs go up; there is no Back button and no
  "Open diagram" (the header's Editor | Monitor switch is the way out).
- **Watch only, but for an engineer's Stop and Restart.** In the
  simulation the header carries the transport (run or stop, step,
  restart) and the same keys as the Editor (Nick, 2026-11-01). On a box,
  an engineer signed in gets Stop or Run and Restart there (no step):
  they act on the program shown, or on every program at the top level,
  through the box's audited routes (card `monitor-box-run-stop`, Nick
  2026-11-06). A stopped program's header says STOPPED, and its tooltip
  "not scanning" and who stopped it (it said "outputs at safe values"
  until 2026-11-30: a reply does not say what the outputs are, card
  `stop-press-page`). For anyone else the Monitor writes
  nothing. The Editor's glyph strip carries the same Stop or Run and
  Restart for what the Monitor's act on. Space asks first on a box
  (Nick, 2026-11-26); no other key does it.
- **Space over a side pane (Nick, 2026-12-01).** "Spacebar to snap the
  active pane to match the max width of the item inside the container."
  With the pointer over an open left or right pane, a Space (pressed and
  released with no modifier, no drag and no field holding the keyboard)
  sets that pane's width to its shown tab's widest row in view on one
  line, plus the pane's padding, never under 120 pt and never past the
  page less 40 pt (less the other pane too, so the diagram keeps 40 pt).
  Prose counts for at most 480 pt, and a name cut inside a fixed-width
  grid tile does not count. It neither runs nor stops. A second Space
  while the pane still has that width, on that tab, puts back the width
  it had, also when the snap moved the pane's edge out from under a
  pointer that has since moved no more than 4 pt; a drag of the edge or
  another tab makes the next Space snap again. The width is saved like a
  dragged one. Elsewhere Space runs or stops as before. The row's width
  is read from the text the tab drew that frame, laid out again with no
  width to wrap or cut at (`editor::natural_right`), so it does not
  follow the width the pane has. With Show hotkeys on, an open pane wears
  a Space badge.
- **Stop (card `stop-press-page`, 2026-11-30).** Beside Run/Stop, on both
  screens, is a control that is always Stop and never moves: what the
  page knows of a machine can be old, and a person at the machine can
  see that it runs. It is neutral like the rest (red is a state). Stop
  is sent as the press begins, not on a click (which egui drops after
  0.8 s or 6 pt), and only when the control is the top thing under the
  pointer: a menu or window lying over it has the press. On the Editor
  it sits in the glyph strip between Run/Stop and Restart; on the
  Monitor, in the header row after the crumb. For two seconds after the
  last Stop press, and until the Stop has settled, Run/Stop shows Stop
  and Restart is held. While a Stop is not confirmed a red alarm
  (`stop alarm`) under the strip says so, names the programs and the box
  or Skipper, says to use the machine's own stop and why, and that Run
  stays off for every program until a read shows each of these stopped.
  Its tooltips (the Monitor's Restart too) on a Skipper page say Skipper,
  not "the box", and claim no audit. It is drawn whatever the page shows,
  the simulation too; it covers no run control, and no program in it is
  called STOPPED anywhere on the page. A program gone from the list
  keeps its line, with the one button there is ("Checked at the
  machine"). docs/FEATURES.md has the rules.

As built (step 3): a group per PROGRAM (a module on a box), its status
in the header (RUNNING, FAULTED with the fault, HELD, STOPPED; the scan
period and count only while an engineer is signed in and this browser's
"Scan detail" is on, kept with the Editor's layout), a tile of the PROGRAM's own outputs (`VAR_OUTPUT`s
and located `%Q` variables), then a tile per user function block
instance in declaration order (standard blocks such as TON are not
tiles). Stale data is never a colour: a program with no new scan for 3 s,
or every program while the box is out of reach, goes grey with its age
("No new data from line for 12 s"), and the verdict says No data; a
stopped simulation is grey too.

Scan load (card `scan-stats`): on a box, "Scan detail" also puts three
lines in the program's header tooltip and the Scan card's, each saying what it means and
what is normal: the scan time (average and peak over the module's last
1000 scans; the tooltip adds the p99 and the shortest), the jitter (how
late each scan started after its deadline, the same way), and the
overruns with how long ago the last one was. An overrun in the last
minute shows for everyone, Scan detail or not: the Scan card says
"ran late" and the verdict lists it.
The simulation runs in the page on no real clock and shows none of
these.
Phones (under 600 points wide), `?monitor` and the old `?andon` open on
it; the header switches either way. Tiles are at least a finger wide,
one column on a phone, and grow with the screen up to 4K.

## Elsewhere

- **Proposals** (agent changes approved with a PIN) sit behind the ⋯ menu
  until they get a home.
- **Agent** (the tab) on a Pi goes through the relay and proposes; in the simulation
  it uses the visitor's key, as the playground does today.
- **Site** (every box on the network) is gone for now; it returns with a
  fleet view.

## Build order (one PR each)

1. Clean-up: remove Lab, Why, Site, Demo and the Andon mode; the always-on
   header; collapsible sidebars; NOT bubbles; the highlighted path.
2. Projects on the Pi: folders, API, Save and Deploy, upload and download
   with import, the engineer gate, forcing.
3. The Monitor.
