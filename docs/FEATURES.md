# Features

Every surface a user reaches, under the feature it belongs to, with the
journey that shows the feature works. `make ship` walks every journey on
the candidate (the dev tips) and on live, and reports any feature that
works on one and not the other (docs/PARITY.md).

The table is held to the code both ways. helmsman-plc
`tests/features.rs` reads the box's own route list (`GET /api`) and the
`--relay-*-agent` flags of its `--help`; helmsman-canvas
`features_tests.rs` reads the pane and bottom tabs. A route, tab or
agent profile with no row here fails the test, and so does a row that
names one the code no longer has. When you add a surface, add it to the
feature it belongs to, or give it a new row and a journey
(crates/helmsman-compat `parity`).

How a surface is written: `METHOD PATH` exactly as the box's route list
writes it (query included); `tab:KEY`, the key the tab saves in a layout;
`profile:ROLE`, the box's `--relay-ROLE-agent` flag (`--relay-agent` is
`chat`).

| Feature | Journey | Surfaces |
|---|---|---|
| Box is up | `health` | `GET /api/health`, `GET /api/running` |
| Sign in | `sign-in` | `GET /api/login`, `POST /api/login`, `POST /api/logout`, `GET /api/session`, `GET /api/policy` |
| Live values | `live-values` | `GET /api/signals`, `GET /api/signals/{name}`, `GET /api/outputs`, `GET /api/events`, `tab:io` |
| Run and stop a program | `module-control` | `GET /api/modules`, `GET /api/modules/{name}`, `POST /api/modules/{name}/stop`, `POST /api/modules/{name}/run`, `POST /api/modules/{name}/restart`, `GET /api/settings/open-hmi`, `PUT /api/settings/open-hmi`, `GET /api/hmi`, `PUT /api/hmi/values/{module}/{param}`, `POST /api/hmi/stop`, `POST /api/hmi/modules/{name}/stop` |
| Why is it in this state | `explain` | `GET /api/modules/{name}/trace`, `GET /api/modules/{name}/trace/events`, `GET /api/traces/events`, `POST /api/explain`, `profile:explain` |
| Projects and files | `projects` | `GET /api/projects`, `POST /api/projects`, `GET /api/projects/{p}`, `DELETE /api/projects/{p}`, `POST /api/projects/{p}/rename`, `GET /api/projects/{p}/files/{f}`, `PUT /api/projects/{p}/files/{f}`, `DELETE /api/projects/{p}/files/{f}`, `GET /api/projects/{p}/zip`, `POST /api/projects/{p}/zip?replace=true`, `POST /api/projects/{p}/import?file=F&replace=true`, `tab:files`, `tab:code` |
| Check and deploy | `deploy` | `POST /api/projects/{p}/check`, `POST /api/projects/{p}/replay`, `POST /api/projects/{p}/deploy` |
| Requirements and tests | `requirements` | `POST /api/projects/{p}/tests`, `POST /api/projects/{p}/requirements`, `profile:tests` |
| Proposals and approval | `proposals` | `GET /api/proposals`, `GET /api/proposals/{id}`, `POST /api/proposals`, `POST /api/proposals/check`, `POST /api/proposals/replay`, `POST /api/proposals/{id}/replay`, `POST /api/proposals/{id}/apply` |
| History and rollback | `history` | `GET /api/snapshots`, `GET /api/snapshots/head`, `GET /api/snapshots/{id}`, `GET /api/snapshots/{a}/diff/{b}`, `POST /api/snapshots/{id}/replay`, `POST /api/snapshots/{id}/rollback`, `GET /api/replays/{n}` |
| Bundles and the marketplace | `bundles` | `GET /api/snapshots/{id}/bundle`, `POST /api/bundles`, `POST /api/market/list`, `POST /api/market/install`, `profile:review` |
| Audit trail | `audit` | `GET /api/audit?after=N&limit=M`, `tab:messages` |
| Agent chat | `chat` | `POST /api/chat`, `GET /api/chat/status`, `POST /api/dropins?name=N&kind=K`, `GET /api/dropins`, `GET /api/dropins/{id}?chunk=K`, `GET /api/dropins/{id}/plc?view=V&name=N&offset=O`, `profile:chat`, `tab:claude` |
| Design step | `design` | `POST /api/design`, `profile:design` |
| Help and issues | `help` | `POST /api/help`, `profile:help`, `tab:help` |
| Devices and the I/O map | `devices` | `GET /api/devices`, `GET /api/adapter`, `GET /api/io_map`, `GET /api/dhcp`, `POST /api/devices/{name}/browse`, `tab:devices` |
| Device settings | `device-config` | `GET /api/devices/{id}/config`, `PUT /api/devices/{id}/config/password`, `DELETE /api/devices/{id}/config/password`, `POST /api/devices/{id}/config/set`, `POST /api/devices/{id}/config/restart`, `POST /api/devices/{id}/config/import`, `POST /api/devices/{id}/config/password`, `POST /api/devices/{id}/config/snapshot` |
| Device profiles | `device-profile` | `GET /api/device-profile/proposal`, `POST /api/device-profile/proposal`, `POST /api/device-profile/proposal/accept`, `DELETE /api/device-profile/proposal`, `POST /api/device-profile/publish`, `profile:publish` |
| Forces | `forces` | `GET /api/forces`, `POST /api/forces`, `DELETE /api/forces/{id}`, `DELETE /api/forces` |
| Placeholder (sim) points | `sim-points` | `PUT /api/signals/{name}` |
| Trends | `trends` | `GET /api/trends?signals=a,b`, `GET /api/trends/pins`, `PUT /api/trends/pins`, `tab:trend` |
| Desk and layouts | `layout` | `GET /api/desk`, `PUT /api/desk`, `GET /api/pane-layouts`, `PUT /api/pane-layouts`, `DELETE /api/pane-layouts/{name}` |
| Drivers | `drivers` | `GET /api/drivers`, `PUT /api/drivers/{name}`, `DELETE /api/drivers/{name}` |
| Site view | `site` | `GET /api/site` |
| Agent tools for your own client | `mcp` | `POST /mcp` |

## A start option of the box

No route or tab of its own: it is read by the Device settings row above and
walked by its journey (`device-config`). Tests: helmsman-plc
`tests/devconf_console_port.rs`.

- **A console on this machine, on another port (for test runs).**
  `helmsman-plc --devconf-console-port PORT` (1 to 65535) names the port of
  a device's web console. It is for test runs with a console on this same
  machine, such as the console simulator the parity run starts on a port the
  OS gave, and is not for a unit on a network. It applies only when both
  the host in the map's endpoint and the address the link found are
  loopback (127.0.0.0/8, `::1`, or a name whose every address is
  loopback). For any other host the box uses port 80, whatever the option
  says, and without the option it uses port 80 for every host. A value that
  is not a port (0, 65536, a negative number, text, nothing at all) and the
  option given twice stop the box at start, with a message that names the
  option and says a port is 1 to 65535. A console that cannot be reached is
  reported with the address and port the box tried. No request, I/O map,
  project or deploy can change the port: there is no `console=` key in
  io.map, and a request that carries a port or a host is refused or
  ignored, never obeyed. A restart or an import through the option is not
  supported: the box then waits for the unit on its Modbus port, not on the
  console's. The journey starts the simulator before the box and starts the
  box with the option, only when the box's `--help` lists it; on a box that
  does not (an older one), the journey is reported as not run. It deploys a
  device whose map names no default protocol port (not 502 or 44818), reads
  the unit's settings, sets a harmless one (`MOD_LOC`), takes a snapshot
  and reads again with no drift. It fails when any step is skipped.

## Open control from a screen (card `hmi-box-open-controls`)

Under Run and stop a program above, walked by its journey
(`module-control`) until open control has a journey of its own. Tests:
helmsman-plc `tests/open_hmi.rs`. The API is built; the Monitor read
signed out and the switch in the page's settings are not.

- **Off until an engineer turns it on.** A new box answers 403 with
  `open: false` and the reason on every `/api/hmi` path, and changes
  nothing. `PUT /api/settings/open-hmi` `{"open": true}` from an engineer's
  login session (the policy's `output-affecting` role) turns it on; the box
  token and an operator are refused with 403. Each change is in the audit
  with who made it, and the box keeps it across a restart
  (`<state-dir>/open-hmi.json`; a file it cannot read is off).
- **On, with no sign-in.** `GET /api/hmi` lists each running program's
  params (value, type, range, `write: "open"`, or `null` when the policy
  keeps params to the engineer) and each program's status. `PUT
  /api/hmi/values/{module}/{param}` `{"value": V}` changes one param inside
  its range: the program runs it, the history has it as a snapshot, and a
  restart keeps it. Outside the range is 422 naming the limits, the wrong
  kind 400, an unknown value 404, a policy-locked one 403. `POST
  /api/hmi/stop` stops every program and `POST
  /api/hmi/modules/{name}/stop` one. Run, Restart and deploys are not
  there (404), and every route outside `/api/hmi` still needs a sign-in.
- **Limits.** 20 audited open requests a minute, then 429 with
  `Retry-After: 60`; Stop is never refused for it. A screen or a script
  reaches open control by the box's address (such as `https://192.168.1.20:8080`,
  or `localhost` on the box itself), never by a name: a request whose
  `Host` is a name, another address or missing is refused with 403 and
  "Use the box's address", and reads and changes nothing. A request from
  a web page must also come from the box's own page (its `Origin` and the
  `X-Helmsman-Request` header); a script that sends no `Origin` or
  `Referer` is not asked for them. Every write, Stop and refusal of a real
  value is audited with the screen's address.

## On the page alone

What follows is page state with no route, tab or profile of its own, so
it has no row above and no journey: the box's side of it is the rows it
uses (`deploy`, `health`, `history`, `projects`). The canvas's own tests
walk it through the page (docs/UI.md "Show Changes", Nick 2026-11-27).

- **Find a name on the diagram** (Nick, 2026-12-14; the playground and the
  box's page both). Ctrl F (Cmd F on a Mac) with the pointer over the
  diagram and no text field holding the keyboard, or the magnifier left of
  the diagram's corner controls, opens a find box over the diagram's top
  right; in the Code tab's editor, in the Describe box, with the pointer on
  the code or off the page, Ctrl F is the code's Find as before, and in the
  diagram's find box it keeps the keyboard there. It looks for names only: a
  variable, an input, an output or a function block instance, in any case and
  anywhere in the name; a block's type, a literal and a comment never match,
  and neither does a name inside a function block's own diagram (only the
  diagram on screen is searched). "ab" switches to whole words (off to
  begin with). The box says "N of M", or "No matches" with nothing moved;
  under it a short list of the matches, each with its kind (input, output,
  variable, block instance), in program order. Typing a query, Enter or
  Shift Enter (next, previous, wrapping), the arrow buttons and a click on a
  row make a match current: its view glides until it is in frame (never
  closer than the zoom it had), it is picked and lit exactly as a click on
  that block lights it (what drives it and what it feeds; the rest dimmed),
  and the other matches are outlined faintly. Esc, or the close button,
  shuts the box and leaves the current match picked. Tab reaches the
  magnifier and every control of the box, and Enter or Space presses it;
  Enter in the box steps and never presses a row or button the mouse last
  clicked. The box stays on the diagram and the panels keep their width.
  Tests: helmsman-canvas `ui_tests/diagram_find.rs` (the routing of Ctrl F,
  the magnifier, what matches, the count and the steps, the pick and its
  light against a click, the framing, the marks, Esc, the list rows, the
  keyboard path to each control, the panels' width, and the box's page) and
  `ui_tests/multi_select.rs` (`escape_belongs_to_a_menu_or_the_find_box_first`).
- **Names as you type** (Nick, 2026-12-13). Describe tab: click the box
  and type two or more letters of a name in the project (`he` for
  `heater`, `lim` for `heat_limit`): a list of the names that hold those
  letters anywhere, in any case, opens above the caret and follows it as
  you type (up to 8 rows, the exact name first, then the ones that start
  with it). Up and Down move the highlight, Tab or a click on a row puts
  the highlighted name in place of the typed word with the caret after
  it, Esc closes the list and the box keeps the keyboard. Enter keeps its
  meaning (send, answer, deploy) and closes the list for that word.
  The list opens only while typing: moving the caret with the arrow keys
  or a click opens none, and none opens when the character after the
  caret is part of a name, or in an editor that is read-only. The Code
  tab's editor does the same with its list below the caret; there Enter
  is a newline and Tab indents while no list is open. A name taken in the
  editor is an edit like any typed one. Neither list widens a side panel.

- **The playground's trend folds its signals by device, as the box's
  does** (Nick, 2026-12-14: "I want them to be collapsed so they don't
  take up so much room"). The simulation's Trend (`tab:trend`, the
  bottom panel): above the lanes, after the "Signals" heading, the
  program's inputs and outputs start folded into one button a group
  (`trend group <device>`, the device lowercased): one per device of the
  project's io.map with a point of the program on it, in io.map's
  device order, then Simulated (no line, the box's own channels, the
  screen, `sim`), then Other (another module's output). A device with
  no point of the program has no button. A button reads `▸ zeta 2`, and
  `(n on)` after the count when n of its signals are pinned (`▾` while
  open). A click opens the group and shows its signals as chips (`pin
  <name>`), and only its own; a click on a chip pins it to the trend or
  takes it off, at most six, the engineer's own pins kept at the cap; a
  second click on the button folds it again and leaves the lanes. A
  point assigned to a device's channel leaves Simulated for that
  device's group. Folded, a 40-signal program's picker is one row. The
  picker never takes more than a third of the panel, open or folded, as
  the old row of chips did (decided 2026-12-14: Nick asked for less
  room). With a group open, the row of device buttons is its first row;
  the signals that do not fit in the whole rows left are reached by
  scrolling the picker (`trend signals`), and a chip is never cut. The
  panel and the side panels keep their size, and the plot never has
  less than the old rows of chips left it (104.2 pt at the default
  size). The box page's Trend and Monitor use
  the same picker on the box's signals. Tests: helmsman-canvas
  `ui_tests/sim_trend.rs`, `ui_tests/sim_trend_groups.rs` (the grouping,
  `signal_picker::designated_groups`, with a property test),
  `ui_tests/assign.rs`
  `the_trend_picker_moves_an_assigned_point_from_simulated_to_its_device`,
  and the box's in `ui_tests/box_trend.rs`.

- **A described change is held.** Describe tab, type an instruction,
  Send (Enter). A checked answer is not written: the tab shows the
  pending change (`agent pending`), its size in blocks and lines (`agent
  pending size`), the outputs it switches by name (`agent pending
  outputs`), and Show Changes, Apply, Discard (`agent show changes`,
  `agent apply`, `agent discard`). Nothing is written, saved, run or
  deployed until Apply. Send stays on while a change is held, its tip
  saying that a new change will replace it: the request carries the held
  change's instruction, that it was proposed and not applied, and every
  line of its warning and refusal. The held change stays held, and
  Apply still writes it, until an answer brings a new change to hold;
  after Stop, a failed request, a refused answer or a reply that is only
  words, it is still held and the reply is shown. While that request is
  in flight, Apply for the held change is off in the tab and on the
  banner, its tip saying it waits for the answer; Discard stays on and
  leaves the request alone; after the answer or Stop, Apply is on again
  for whatever is held. Discard, and Apply refused for a moved file, put
  the held change's own instruction back in the empty box. A held change
  goes only with its own project's instructions: with another project
  open, Apply for it is off in the tab and on the banner, its tip naming
  the project to open; Send there is refused with a reason naming that
  project (the page holds one change); Discard still discards and leaves
  the open project's box as it is. With a change held,
  Build on a kept design (`design build`) is off, its tip saying to apply
  or discard the change first. An empty or over-long instruction is
  refused as before and keeps the held change; a second Send while one is
  in flight is refused as busy.
  Apply writes it as before (the simulation runs it at once; on a box it
  is the file's PUT, deployed only from the sheet below); Discard changes
  nothing; Apply refuses when the file changed since Send. One step is at
  most 8 blocks or 30 lines: an instruction's checked answer over that
  goes on in steps (next row) and is not held with Apply off. A design
  batch's one final write over the cap is still held with Apply off,
  `agent pending refusal` saying why; a new project is not held at any
  size. A change whose size cannot be read is refused, `agent pending
  refusal` saying why. An output the instruction does not name (by its name
  in any case, `_` or space, a plural or -ed/-ing form of it, the name of
  its device in the project's io.map or the Skipper's I/O list, or the
  block in focus; io.map's reserved words box, screen, sim and module,
  and a token that is no device name, name nothing) is a warning,
  `agent pending warning`, inside the panel's width, and Apply stays on. A current file that does not
  compile is held to the line cap, with `agent pending note`; over it,
  it goes on in steps. A new
  program from an example is not held. Tests: `ui_tests::show_changes`,
  `instruct_tests::a_held_change_*`, `box_projects_tests::on_a_box_*`,
  `box_projects_tests::on_a_skippers_page_a_device_*`.
- **A request that fails says why in plain words** (CLAUDE.md "Errors a
  user meets", Nick 2026-12-04). Describe tab, Send an instruction whose
  request fails; the tab says `<file> is unchanged: <why>.` and nothing is
  written. In the I/O tab's start values the same why follows `No
  answer: ` on the line under the field, whole up to 240 characters, so
  its advice is never cut off. The why says what happened and what to
  check or do next, and never names the model vendor, an error type or
  "API". It reads right on the free chat, where the engineer's computer
  holds no key: a 401 says the service did not accept this page's access,
  a 403 that it would not let this page's access use what it asked for,
  and both say to check this computer's key if it is set up with one of
  its own. Too many requests (429, or a rate-limit error in the answer)
  says to wait a minute; a busy service (529, or an overloaded error in
  the answer) says to try again in a moment; an address not found (404
  with no error kind) says to check the local proxy. Any other 4xx says
  the service did not accept the request, with the status, that sending
  it again as it is will not help, and to say it another way or report
  it if it keeps happening (words that fit the start values as well as
  Describe); any other 5xx says the service
  failed while answering, with the status, and to try again in a moment.
  No answer at all says to check this computer's network connection,
  that the service may also be down, and to try again in a moment. An
  answer that breaks off with another error says to try again, one cut
  off before its end says it stopped before it was finished and to try
  again, one that cannot be read says it came back garbled, and one the
  model would not give says to say it another way. The service's own
  message, or the reason there was no answer, follows as `(details:
  ...)` only when it has words: not when it is empty or blank, not when
  it names the vendor (any case), never a bare error kind in its place;
  control characters in it become spaces and runs of white space one
  space, and a long one is clipped with `…`. A body that is not JSON
  leaves one short line of printable text. The free chat's closed notice
  is word for word "The free chat is closed for now.", and the run-out-
  of-room texts are as before. Tests:
  `playground_tests::http_errors_say_what_to_do`,
  `playground_tests::a_4xx_says_the_same_request_will_not_help_and_a_5xx_says_try_again`,
  `playground_tests::details_never_name_the_vendor_or_show_a_bare_error_type`,
  `playground_tests::control_characters_in_details_become_single_spaces`,
  `playground_tests::stream_errors_refusals_and_cut_offs_fail_the_answer`,
  `playground_tests::a_stream_that_breaks_off_says_why_in_plain_words`,
  `playground_tests::request_failures_never_name_the_vendor_or_the_api`,
  `playground_tests::a_hostile_error_body_leaves_one_short_plain_line`,
  `playground_tests::a_blank_reason_adds_no_empty_details`,
  `playground_tests::a_closed_free_chat_still_says_so_word_for_word`,
  `instruct_tests::a_request_that_fails_says_the_file_is_unchanged_and_what_to_do`,
  `ui_tests::start_state::a_failed_request_keeps_its_advice_on_the_start_line`.
- **A change over one step goes on in steps** (docs/UI.md "One step is
  small", Nick 2026-12-02). Describe tab, Send an instruction whose
  checked answer is over 8 blocks or 30 lines, or one that runs out of
  room, or a big ask: nothing is typed again. A big ask (280 characters
  or more, four or more parts of three words or more, or a file of 150
  lines or more where the Agent does not answer in edits) is planned as
  soon as Send or Enter sends it, with nothing to pick: no notice, no
  "Split into steps" or "Send in one go", and no way to send it in one go
  (Nick, 2026-12-13: "it should always do it in steps rather than giving
  the user an option. Doing it at once doesn't seem to be able to pass
  all of the tests."). Text sent while its plan is asked is a note, no
  new request; an empty or over-long one is refused and sends nothing.
  The page asks for a plan by
  itself and asks for step 1 with no click; while a step is asked for or
  split the plan's steps are not listed (next row), and a paused plan
  lists them all (`agent plan steps`, `agent step {k}`, the done ones
  marked passed). Each step is checked, and a step that passes is
  written at once as Apply would write it, with nothing pressed (Nick,
  2026-12-05: "When it goes through the steps it should just
  automatically add them and show them to the user with highlights as
  they come and at the end all of the new ones should be highlighted. I
  don't want them to have to hit enter a million times."): its own
  version in History that runs at once on the playground, its own save
  (a PUT, nothing deployed) on a box, and only once that save lands is
  the next step asked for. Nothing is held between steps: no Apply, no
  Discard, and the row's one button is Stop while steps are to come,
  never the green arrow. The outcome reads "Step {k} of {n}: Updated
  ...", and after the last "All {n} steps applied. Step {n} of {n}:
  Updated ..."; nothing more is asked. The code's line marks and the
  diagram's marks are against the file and diagram as they were before
  step 1, so they grow step by step and after the last step show
  everything the plan added; a change that is no plan's step marks
  against its own before. Stop while a step is asked keeps the steps
  written and drops the rest ("Step 1 of 3 applied; step 2 was not done
  and changed nothing: stopped."), and a late answer changes nothing.
  A change that is no plan's step (one go) is still held for the
  engineer. A step that runs out of room or is
  over the size is split once by the Agent. A step's checked answer over
  the size is kept while the step is split (Nick, 2026-12-04): when the
  split comes back as fewer than two steps, or the split request runs
  out of room, cannot be sent, fails (an error answer, a dropped or
  timed-out connection) or ends any other way than a finished answer,
  or a part's checked answer is over the size again, the step is written
  whole like any step, never paused or thrown away, on the
  playground page and on a box alike, and the next step is asked. Stop
  pressed while the split is asked writes nothing: the plan stops as
  before ("Step 1 of 3 applied; step 2 was not done and changed nothing:
  stopped."), and an answer arriving after it is ignored. The plan's
  outcome carries a note for each step written whole, "Step {k}: This
  step is bigger than usual: {size} (a step is usually at most 8 blocks
  or 30 lines). It could not be made smaller and was applied as it came.
  Look it over." When the request to split it failed (it ran out of
  room, could not be sent, failed or ended unfinished), the note says
  what happened instead (round 5, "Errors a user meets"): "Step {k}:
  This step is bigger than usual: {size} (a step is usually at most 8
  blocks or 30 lines). The request to split it into smaller steps
  failed: {why}. It was applied as it came. Look it over.", {why} the
  failure's own words (the error with its status, "timed out", and
  for an answer that ran out of room, on either page, "the answer ran
  out of room before it was finished", never a raw stop code; another
  stop on a box reads "the answer stopped ({stop})" unless the box gave
  its own why) with their last period trimmed, never telling the
  engineer to ask for a part. The reason belongs to that step: a later
  step written whole for another cause says only that it could not be
  made smaller. An output the instruction does not name warns as
  "Step {k}: {warning}" on the outcome. The notes of every step stay on
  the outcome together to the end of the plan, however it ends, laid
  out inside the right panel at its default width. A
  split into two or more steps drops the kept answer for good. An
  ordinary change over the size that is not such a step is still
  refused, and a change that cannot be worked out is refused either
  way. A step that runs out of room (no checked answer) whose split
  fails, or a step that fails its checks after its retries, is asked for
  again by itself at once, once per step of each run (the same
  instruction sent again, after a Stop, an error, an Undo or in another
  project, gets its own retry), with nothing pressed and no pause (Nick, 2026-12-05: "you should automatically try this step again
  and if it fails find a way to deploy what's been done with notes");
  nothing of the failed answer is written. Failing again, the plan ends
  there: the steps already written stay applied (on a box the green
  arrow offers their deploy; nothing deploys by itself), nothing is held,
  and the outcome names the step not done and why (never asking the
  engineer for a part), says "changed nothing" once, says the steps
  applied are kept (on a box, that the green arrow deploys them; the
  playground, with no box and no arrow, never mentions either) and what
  to do next ("Send the instruction again for the rest"), e.g. "Step 1
  of 3 applied; step 2 was not done and changed nothing, after two
  tries. Step 2 is too big for one answer and could not be split. The
  steps applied are kept: the green arrow deploys them. Send the
  instruction again for the rest." on a box, keeps the notes of the steps written, and adds
  "Not done: step {k}: {the step}" for it and each step after it. No
  "Try this step again" or other way to retry is left on the page, by
  pointer or keyboard. Stop while the retry is out keeps the steps
  applied and drops the rest, as Stop's tooltip says, and its late
  answer changes nothing. On a box a step whose answer runs out of room
  (the box says `budget` or `max_tokens`) goes the page's way: it is
  asked to be split first, its parts saved as they come when it splits,
  and when it cannot be split it is retried the same way. A
  plan request answered with code, with prose that has no numbered
  steps, or with a one-step plan ends there: nothing more is asked, and
  the engineer reads that the change is bigger than one step, no plan of
  smaller steps came back and nothing was changed, never that it "did
  not fit". A design's batch and a new project still run every step on
  a copy and write once: their plan's tooltip does not say to apply each
  step. One whose step fails twice writes the steps it finished, with the
  same notes, in one version whose record in History keeps them. A
  design batch's end is held for Apply like any built batch (decided
  2026-12-06), and only the steps it finished count as built: the next
  Build starts at the step not done, and its notes use the design's own
  step numbers ("Not done: step 5: ..." in a batch of steps 4 to 6). A new
  project's step that fails its checks is written with the failed check
  flagged, as before, and is not retried; while its name is asked, the
  page says the plan stopped at step k and which steps were not done, and
  a Cancel keeps that in the outcome with the fact that no project was
  made. With no step finished nothing is written
  and nothing promises steps already applied, as its Stop tooltip says. On a box, a step whose save is
  refused (a version conflict) says the step was not saved and the plan
  stopped; a project switched while a step saves ends the plan with an
  outcome saying it stopped, that the project is no longer open, that it
  is not known whether the box saved that step, and to look at History
  before sending the instruction again, never that the step was saved
  or applied. Text sent while a step saves is a note (decided
  2026-12-12): no new run starts, the plan goes on, and once the save
  lands the next step is asked once, carrying it; each step is saved
  once, in order. A new instruction is Stop, then Send (the save
  moment included, where Stop is the button with the box empty): the
  plan ends with the steps saved kept, the new instruction goes out
  with none of the old plan's steps or notes, and the old plan's next
  step is never asked for. Tests: `ui_tests::too_big_steps`,
  `ui_tests::too_big_steps::a_big_ask_sent_once_by_send_or_enter_is_planned_with_nothing_to_pick`,
  `ui_tests::too_big_steps::a_big_ask_sent_again_while_the_plan_is_asked_sends_no_request`,
  `ui_tests::too_big_steps::an_over_long_big_ask_is_refused_on_the_page_and_sends_nothing`,
  `steps_tests::one_send_of_a_big_ask_asks_for_its_plan_at_once`,
  `steps_tests::a_small_ask_goes_at_once_as_one_request`,
  `box_projects_tests::too_big_steps_tests`, `steps_tests`,
  `design_page_tests::a_design_batch_*`,
  `ui_tests::show_changes::exactly_eight_*`,
  `ui_tests::show_changes::past_the_cap_*`.
- **Describe and deploy messages say what happened** (the cards of
  2026-12-14, CLAUDE.md "Errors a user meets"). Describe tab, on a box:
  a Stop that lands after the plan's last step was applied ends the plan
  like a normal finish ("All 3 steps applied. Step 3 of 3: ...", not
  red, the instruction not put back in the box); a Stop earlier says the
  steps after it were not asked for, and the step just written keeps its
  Undo (refused, as Undo always is, once the file was edited since). Only
  a Stop keeps it: a plan that ends because the open project changed or
  went away offers none. A reason cut for the head ends in one ellipsis,
  never an ellipsis and a period. A step or an instruction that
  reaches the box's limit of turns says "It reached the most
  back-and-forth one answer may take (24 rounds) before it was
  finished." (never "relay" or "model turns"); one instruction that
  reaches the time limit says "{file} is unchanged: it timed out: the
  answer reached the time limit before it was finished. Send the
  instruction again." (never the box's "send another message"). Under
  a head ending "N checks did not pass:" only the failed checks are
  listed; the "Not done: step k" lines are in Messages and counted in
  "more". A plan's per-step end whose reason is long keeps its advice
  ("The steps applied are kept... Send the instruction again for the
  rest."); the whole reason is in Messages as "Why step k was not done:
  ...". Deploy: a program whose OUTPUT has no signal is refused by the
  box as "output port o: no signal of that name" and the page says
  "Output o has no signal on this box: assign each to a device output
  channel (Assign to device I/O in the I/O tab), or check that the name
  matches its io.map row, then deploy again."; an input says "Input"
  as before, and a refusal naming both says each in its own sentence.
  Send with an instruction the page refuses (over 2000 characters, and
  the other refusals but an empty box) is gray but takes a click, by
  pointer, Enter in the box, or Tab to Send then Enter or Space; it says
  why in the tab ("An instruction is at most 2000 characters (2001
  now).") and sends and changes nothing. Tests:
  `box_projects_tests::describe_wording_tests`,
  `ui_tests::send_states::a_click_on_send_with_an_instruction_over_2000_*`,
  `ui_tests::send_states::enter_in_the_box_with_an_instruction_over_2000_*`,
  `ui_tests::send_states::tab_onto_send_then_enter_or_space_*`,
  `ui_tests::send_states::an_instruction_of_exactly_2000_*`,
  `helmsman-plc` `tests/signals.rs` (an unbound output is
  `BindError::UnknownOutput`).
- **The wait is one line and the most it should take** (Nick,
  2026-12-04: "The user purely is curious as to how long its currently
  expected to take ... a high end pessimistic view"). Describe tab, Send
  an instruction: while the Agent works the tab shows one line
  (`agent working`), a spinner and words, never a list of steps: an
  inspired line in one go (Nick, 2026-12-05: "The 'Working on it' text is
  boring. Give the user divine inspiration and make it seem like you're
  moving heaven and earth bringing machines to life"): one of 16 lines
  ("Moving heaven and earth", "Breathing life into the machine", ...), a
  new one every 4 s of waiting, starting at a place the instruction text
  picks (the same instruction starts on the same line every run), no
  "agent", vendor or ladder words; "{line}, step {k} of {n}" for a plan's
  step; "Working out the steps" while a plan is asked for, "Building step {k} of
  {t} of the design" for a design's batch, "Splitting step {k} of {n}
  into smaller steps" for a split, and "Fixing what failed, try {k} of
  3" for a retry ("Fixing what failed in step {k} of {n}, try ..." inside
  a plan, in the design's own numbers for a batch). After it, the clock:
  the seconds since the wait began and "up to" the most it should take
  (`4 s · up to 30 s`), or "longer than the {bound} expected" once past
  it; minutes from two minutes (`2 min 5 s`), and a bound of two minutes
  or more in whole minutes, rounded up. The bound is the time the wait
  has taken plus the request in flight at the figure for the file's size
  and every request still to come at half that figure, counted on the
  high side so it does not jump up when a plan arrives (a plan asked for
  on a file counts step 1 after it; a new project's, as many steps as a
  plan may have); a retry does not move it. A new project in steps and a
  design's batch are written once, so their wait is the whole plan: the
  clock does not start again at the next step, the figure is that of the
  plan's own copy of the file, never less than a new project's for a new
  project. An answer over the size cap asked for again in steps keeps
  the wait's clock, and step 1 follows the plan in the same wait. The
  clock starts again on Send, on Apply's next step of a plan applied a
  step at a time, and when a design's batch starts (the automatic retry
  of a failed step may keep it or start it again). The same holds on a box's Describe tab (Nick, 2026-12-04):
  open a project on a box, Send, and the one line carries the clock and
  the bound as above; a retry and the requests a plan makes by itself
  keep its clock, Send and Apply's next step start it again, and nothing of it shows once no instruction runs. Tests:
  `instruct_tests::the_clock_*`,
  `instruct_tests::the_bound_of_a_wait_*`,
  `instruct_tests::a_bound_beyond_reason_*`,
  `instruct_tests::the_waiting_line_*`,
  `instruct_tests::the_requests_still_to_come_*`,
  `ui_tests::too_big_steps::a_running_plan_*`,
  `ui_tests::too_big_steps::the_automatic_retry_*`,
  `ui_tests::too_big_steps::a_plan_written_by_step_*`,
  `ui_tests::too_big_steps::an_answer_over_the_cap_asked_again_*`,
  `ui_tests::too_big_steps::a_new_projects_bound_never_rises_*`,
  `ui_tests::design::a_design_batchs_clock_*`,
  `box_projects_tests::wait_line_tests::on_a_box_*`.
- **Enter for the instruction, Enter for the answer, Enter for the
  deployment** (docs/UI.md, Nick 2026-12-03). Describe tab: type an
  instruction, Enter sends it; a question's card takes the next Enter as
  its answer; with the checked change held, the next Enter in the empty
  box applies it as a version in History and deploys it. The green
  arrow (`agent deploy`) is a solid green button at Send's height in
  Send's place, at the right end of the Describe row; the buttons of
  the row never overlap or widen the pane at its default width. With
  nothing to deploy the row shows Send alone. A click or a tap on the
  arrow does the same as that Enter. The deploying Enter is a new press only: never a
  repeat or a key held from the Send or the answer, not within 0.5 s of
  the change arriving, not with text typed in the box (that is sent), a
  question open, a menu open or the Agent at work; Tab onto `agent
  deploy` then Enter or Space follows the same rule. With the file edited
  by hand since Send, the press applies nothing and deploys nothing (the
  tab says nothing was applied, the hand edit stays and is not run).
  One button, not two (Nick, 2026-12-05: "The verify button at the
  bottom should also be rolled into the green arrow by the chat bar, and
  even having 2 to me is tacky"): the row's right end holds exactly one
  of Stop (`agent stop`, while the Agent works), the arrow (`agent
  deploy`) or Send (`agent send`). The arrow shows with the box empty
  and either a checked change held that it can apply and deploy (its tip
  starts "Apply and run (Enter)" on the page, "Apply and deploy (Enter)"
  on a box) or a version waiting to run or deploy ("Run (Enter)",
  "Deploy (Enter)"); typing anything turns it back into Send, and
  clearing the box brings it back. Under a held change the arrow can
  apply there are Show Changes and Discard only, no Apply tick; the tick
  (`agent apply`) shows, with its why in the tip, only where the arrow
  cannot apply the change (another project open, the project renamed,
  a deploy under way, Apply off). A plan with steps to come shows no
  arrow (its steps write themselves, previous row), and a paused plan
  shows none. A held change whose
  checks did not pass shows `agent pending checks` ("Warning: N check(s)
  did not pass. You can still apply and deploy this change.", in the
  warning ink, never red) with the checks under the buttons (`agent
  pending check list`), the arrow still in view, and deploys by the
  arrow or Enter; after Apply the status starts "Warning: the change is
  in the program and can be deployed". A refused change stays red and is
  not deployable. On a box the press saves the change once and opens
  "What changes on the machine" once that file is saved, whatever other
  file has unsaved edits; a project opened before the save answers gets
  no sheet, and a save the box refuses opens none and says the save
  failed. On a box a version that already runs, with nothing waiting,
  shows Send, not the arrow; re-deploying it is the Code header's
  Deploy, which opens the sheet (a click, or Tab onto it then a new
  Enter or Space; repeats do not). The sheet's Deploy (`deploy sheet deploy`,
  green) is pressed by a click at once, by a new Enter only once the
  sheet has been up 0.5 s; Enter with the keyboard on Cancel (`deploy
  sheet cancel`) or Esc cancels and sends nothing. The Code header's
  Deploy (`code deploy`) is green with an edit to deploy, typed or not,
  and gray when the files are what runs, its tip saying there is nothing
  new and naming Ctrl Shift Enter. Tests:
  `ui_tests::enter_deploy`, `box_projects_tests::enter_deploy_tests`,
  `ui_tests::polish::the_agent_tab_is_a_tall_box_*`.
- **A note steers a run** (docs/UI.md "One button", Nick 2026-12-05:
  "type up another response or an addendum that I can send while it's
  working"). Describe tab, Send an instruction, then type in the box
  while the Agent works: the row's one button turns from Stop
  (`agent stop`) to Send (`agent send`, tip "Send (Enter): adds this
  note. ...") and back to Stop when the box is cleared, never both.
  Enter, a click on Send, or Tab onto Send then Enter or Space adds the
  note: the box empties, nothing in flight is thrown away and nothing is
  sent at once, and the tab lists "You added: <note>" (a long note
  wraps; the panels keep their width). Every request the run sends
  after it (a fix, a plan's next step, a split, the automatic retry)
  carries every note, in the order typed; an answer that would end the
  run and came after a note (a reply of words only, a question,
  included) is asked again with it, and the outcome is the second
  answer's. A failed request is not asked again: its outcome lists the
  notes and says when one was not sent. A note counts as sent once a
  request carrying it was answered, an error status included; one whose
  request never reached the service (connection refused) was not sent.
  However a run ends (Stop, a failure, a limit, a plan ended early, a
  plan on a copy held, named or applied) its outcome lists every note
  as "You added: ..." and says "Your note was not sent ..." (or "notes
  were") for those no answered request carried; those lines are never
  counted as checks that did not pass. A run takes 8 notes: the ninth is refused, what
  was typed stays and Send's tip says so. A blank note is no note; a
  note with line breaks or that imitates the list stays one note. A new
  run, or one after Stop, starts with none. The applied change's History
  record keeps only the notes a request of that change carried, a
  stopped or failed run's never reach a later change. On a box the same,
  step requests and the moment a step is being saved included: the next
  step carries a note typed then; a note typed while the last step is
  being saved comes too late, so the plan ends as it would have ("All 3
  steps applied", nothing more asked, step 3 saved once) and the
  outcome lists the note as not sent. While a question card waits for
  its answer the box takes no note and its tip says to answer first.
  Tests: `ui_tests::steer_notes`, `ui_tests::steer_notes_lost`,
  `box_projects_tests::steer_notes_tests`,
  `box_projects_tests::steer_notes_lost_tests`.
- **Speak instead of typing** (docs/UI.md "Speak instead of typing",
  Nick 2026-12-12; docs/help/agent.md "You can also say it."). Describe
  tab, page or box, in a browser that recognises speech on the device
  itself: the microphone (`agent microphone`) is the first button at the
  left of the row. A press listens (a red ring breathes round it), the
  next stops. What is said is typed at the end of the box, after a
  space, as one line; the words the recogniser may still change are
  replaced as it settles on them, never typed twice, and what the
  engineer typed or edited meanwhile stays: unsettled words are taken
  back only where they were put, so the same words typed by hand or
  put in the box by an arrow are never removed. Speaking sends nothing,
  line breaks heard included: Send or Enter does, and stops the
  listening, as does a note sent while the Agent works; words heard
  after that do not land in the emptied box. A question card that
  waits for its answer stops the listening and the microphone is off
  (no click, no Tab) until it is answered. Tab onto the microphone then
  Enter or Space toggles it and never sends, deploys a held change or
  answers. Where the page has the speech API the button is drawn and
  nothing is asked of the browser until the first press (never at
  load): that press asks, the button off meanwhile, a second press
  starting nothing. The answer goes on with it: it listens with no
  second press; or, where the speech pack is not installed, it
  downloads it, the button off, and the next press listens (a
  download that fails says so and changes nothing); or, where the
  browser cannot recognise speech on the device, the microphone goes
  and the tab says so once. An answer that comes after Send, a cut or
  a question that took the box opens nothing, nor does one that comes
  after the wait ran out: no answer in 15 s, or no pack in 5 minutes,
  says it timed out on the problem line and gives the button back
  (before then the button stays off and nothing is said). A start
  refused with `service-not-allowed` asks the browser again at the
  next press. A press that ends in no words (microphone refused, none
  found, nothing heard, pack not downloaded, speech not available)
  says why, that nothing was added or sent and what to check (for a
  pack: the connection, and that the browser was not told to refuse
  the download): on a red line of its own above the answer (`agent
  microphone problem`), in the button's tip, and once in Messages as
  an error, page and box alike. The answer on show, its offers and a
  held checked change stay exactly as they were (Show Changes there,
  Apply still applies it); no instruction is marked as failed; an open
  question card says what it said; a run under way is not ended or
  changed. The line goes at the next press and at Send. The microphone
  closes when the Describe tab is not on show (another tab, a collapsed
  pane), a press waiting for the browser's answer is dropped the same
  way, and words reported meanwhile do not land. A browser without the
  means for on-device recognition (no `processLocally`, or a page that
  is not a secure context) gets no microphone and the row is as
  before. With the row at its fullest (page and box: clock, arrows,
  microphone, Send or Deploy) the panels keep their default width.
  Tests: `ui_tests::dictation` (the browser's reports injected, into
  the tab's own pass; the wasm half, `SpeechRecognition` itself, is
  not reached by the native suite and has no automated test).
- **Show Changes.** `agent show changes` with a change held: the Code tab
  shows the proposed file read-only (`st proposed`, `changes code note`)
  and the canvas the proposed diagram under the banner "Proposed change,
  not applied: the machine runs the current program" (`changes banner`),
  with Show current, Apply, Discard (`changes show current`, `changes
  apply`, `changes discard`), and beside the banner's Apply the same
  warning as the tab's for an output the instruction does not name
  (`changes warning`), inside the banner. The simulation or the box runs
  the current program the whole time. The diagram outlines as new, and
  draws as gone, only the blocks of the lines the change touches: a
  block of an unchanged line that reads the same variable is not marked.
  With another project open than the one the change is held for (a
  project is told by its name, and on a box no project open counts as
  another), Show Changes does not draw it as that project's file or
  diagram: its control is off, with a tip naming the project to open,
  inside the panel's default width, and a click does nothing; Apply is off
  the same way and writes nothing, by click or by key; Discard drops the
  change and writes nothing. Back in its own project it is held as it was,
  with the same size and cap, and works again. A change held for a project
  that was renamed or deleted is for a name nobody has open and is off the
  same way. A project is known by its name, which another project can
  take (renamed to it, uploaded under it, made after a delete). The page
  counts, for each name, the times it asked the box to rename (both names),
  delete or replace (a Replace upload) the project, and the replies to
  those, whatever their status. A change made for an older count, or while
  such a request has no reply yet, is off for good: it is not drawn, not
  applied, not written, not sent along with an instruction, and it can only
  be discarded. The tip says what the page asked for, not that it happened.
  An instruction running for that name ends at its answer or at the
  request's reply, whichever comes first, with nothing held or written, its
  retries, question card, check and fallback included; one sent while such a
  request waits ends the same way. Once the reply is in and the new project
  is open, a new instruction in it works as usual. While such a request has
  no reply, Send and Build are off for that project, with a reason the
  engineer can read, and nothing goes to the Agent; they come back with the
  reply. A request the page can refuse for itself is refused before it
  asks, on a box too: a rename to the name the project already has (the
  dialog starts with it, so Enter sends it) or to a name the page already
  knows is taken, or to a name the box cannot accept (not 1 to 48 of a-z 0-9 _ -, so a space, a capital, a leading dash, a dot or an empty name), and says why. It changes nothing: the held change keeps working and a
  running instruction keeps running. A refusal by the box itself, which the
  page could not know in advance, still makes the change discard-only, and
  so does a plain upload that finds the name free on the box though the page
  listed it (the tip then says a project with that name was uploaded, not that a
  request was asked). A plain zip upload that gets a 409 because the name exists
  changes nothing: the held change still works. Acts on another project, a
  file imported into the open one and going back in History leave a held
  change alone. A name stays blocked until the request ends or the page is
  reloaded (a held change is lost with the reload, and the waiting text says
  so); the page sets no time limit.
  An answer that arrives after a Replace, or a delete and an upload, of the
  project it was asked in is not held: that run ends (card
  `held-summary-wrong-project`, real when a different project ends up with
  the same name).
  Not shown to be safe, known gaps for the card `project-ids` (no test
  covers them): a lost reply to a request the box carried out (the page
  reads nothing again, so a new instruction is built from the old project's
  files); a new program whose remembered name another project took
  (simulation); a name taken again by an upload, a copy or a new project
  (only a plain upload that finds the name still listed raises it); an Apply
  followed by a delete or a Replace that the box carries out in the other
  order (the page refuses a rename while a save is on its way, not those
  two); a late history summary written into the project that took the name
  (simulation); an old rename offer, which acts on whichever project is
  open; an old "Offer: instead", which can go to whichever project is open;
  and an Apply whose main file save the box refuses while its test file is
  still saved, into the other project, with the page saying "Applied".
  Tests:
  `ui_tests::show_changes`, `ui_tests::held_change`, `ask_tests::page`,
  `box_projects_tests::on_a_box_the_banner_shows_the_warning_beside_its_apply`,
  `box_projects_tests::on_a_box_a_*`,
  `box_projects_tests::on_a_box_an_*`,
  `box_projects_tests::on_a_box_show_changes_is_off_*`,
  `box_projects_tests::on_a_box_with_no_project_open_*`,
  `box_projects_tests::on_a_box_replace_*`,
  `box_projects_tests::on_a_box_after_discard_*`,
  `box_projects_tests::on_a_box_acts_*`, `box_design_tests::on_a_box_build_is_off_*`.
  A reconnect while a request waits
  and a request that never gets a reply are each covered by one box test
  (`on_a_box_a_reconnect_*`, `on_a_box_a_request_that_never_*`); the
  reconnect is simulated by failing and opening the values stream, not a
  real dropped connection.
- **The Agent's question stays answerable, and Enter takes the first
  answer** (Nick, 2026-12-01). In the simulation, a small model may ask
  one question with two or three answers while the Agent works (card
  `agent card`: `agent question`, `agent answer 0`, `agent answer 1`,
  `agent answer 2`; a box page has no such card). A question that has
  been shown stays, open, until the engineer picks an answer, sends a new
  instruction, opens another project, or Applies or Discards the held
  change without answering, whatever the run does meanwhile:
  it fails, is refused or used up its retries, is stopped, finishes with a
  change held, or the question arrives after it ended. Picking an answer
  after the run ended sends the instruction again with the answer in it,
  and no failure is left on the page beside a run that is going again. A
  note under the open question (`agent card note`) says so once the run
  has ended. After a failed run the instruction is back in the field: Enter
  answers while the field is empty or holds just that instruction, and
  sends the text once it is edited or replaced.
  The first answer is the one Enter takes, and wears an Enter symbol
  (`agent answer enter`) whose tooltip says so; the others have none. An
  Enter takes it when it is a new press (not a held or repeating key,
  and never the press that sent the instruction), with no modifier, the
  instruction field empty and no other field, menu or dialog holding the
  keyboard. With text in the field Enter sends the text as it always did
  and answers nothing. Enter answers only when the keyboard was not in
  another field or menu at the start of the frame (also one in another
  pane or opened later in the frame), not in the first half second after
  the question shows (a click answers at any time), and not for a key
  that has been down since before the question (a held or auto-repeating
  Enter never answers, however long and with however long an initial
  delay before the first repeat, also across a change of focus; the
  next press after it is released does). A second key-down with no
  release seen since the first is a held key and answers nothing, at any
  gap; if a release was truly never delivered and the focus never
  changed, the next press may be ignored and the one after it answers. A
  fresh press after the window regained the focus, or the focus moved
  between the canvas and a text field, answers the first time, when no
  Enter key-down was seen in the 0.25 s before it (a release that is
  seen ends the earlier press at once, so Enter, Enter, Enter answers
  each time once the card is armed). An answer button the keyboard is on
  (Shift+Tab onto it) obeys the same rule for Enter and Space: nothing in
  the first half second, never on a repeat or a held key, once for a
  fresh press after; a pointer click on it answers at once. A new program
  named after a question is written and reported applied, never failed;
  renaming the open project keeps its question, which stays answerable
  and whose answer goes to the renamed project; opening another project
  by hand, or deleting or replacing the open one, closes the question and
  the page says why in plain words on a line of its own, whatever the
  outcome on screen before (the Agent's own words, applied, undone or
  failed): "The question was closed because mine was deleted." (or "was
  replaced", or "because another project was opened"), said once when the
  outcome already says the open project changed; a question closed by the
  engineer's own switch with no outcome yet is not shown as a failure; and
  a reply or a change that came in is not turned into a failure when the
  project is lost afterwards. An answer picked while the Agent was writing, when
  the run then ends with no change (a reply in words, a refusal, a failed
  relay), reopens the question and sends nothing by itself.
  A question belongs to the project it was asked in, at the generation
  of that name: once the page replaces or deletes that project
  (also when another project takes its name), the question goes, the page
  says why, and no click or Enter sends anything into whatever has the
  name now, whether its text is the same or not. A resend
  carries the first request's chips, and chips collected since wait for
  the next instruction. The card and its symbol stay inside the panel at
  its default width, with answers of 80 characters, and at a phone's
  width. Tests: `ask_tests::page::*` (the run's ends, Stop, a held
  change, a new instruction, a project switch) and `ui_tests::ask_enter`.
- **What changes on the machine.** On a box, the Code header's deploy
  arrow, File › Deploy, a file's right-click Deploy and Ctrl/⌘ Shift Enter
  open the sheet (`deploy sheet`) and deploy nothing. It shows each file's
  diff against the running program (`deploy sheet diff <file>`), the
  counts (`deploy sheet counts`), the outputs whose logic changes (`deploy
  sheet outputs`), the check, the tier and who may apply, the replay
  (`deploy sheet check`, `deploy sheet tier`, `deploy sheet replay`) and
  the first changed module's diagram (`deploy sheet diagram`). Deploy on
  the sheet (`deploy sheet deploy`) sends one deploy; Cancel (`deploy
  sheet cancel`) sends none, also while the check or replay is out; when
  the box already runs the project it says so (`deploy sheet same`) and
  Deploy is off. Deploy in the simulation is unchanged, with no sheet.
  Tests: `box_projects_tests` (`every_way_to_deploy_*`, `cancel_while_*`,
  `deploy_on_the_sheet_*`, `the_sheet_names_*`).
- **Devices on a Skipper's page keep the project's names.** A page a box
  served, watching a Skipper, with a project open. With no io.map in the
  project the Devices tab shows the Skipper's list; the first edit there
  (a device renamed with its pencil, `edit device <name>`, or added from
  the blank space's New device…; a point renamed, removed, or added with
  + Add I/O) makes io.map from that list with the edit applied: the
  Skipper's devices and their points, without its `sim` placeholders or
  their header (a new project does not inherit another program's
  placeholders; the ports nothing backs get theirs at deploy). An io.map
  that is there but empty is the user's and stays so. Deploy and an
  applied Describe change never write the Skipper's names over the
  project's io.map: the map sent to the Skipper uses the project's
  device and point names where a project device is one of the Skipper's
  devices (the same device, as "A deploy to a Skipper never reaches
  another device's point" below says) or a project point is on a Skipper
  point's channel (the Skipper's other points on that device go under
  the project's device name), and the deploy is not refused for it or
  told to use the Skipper's name. Where the project's name for one of
  the Skipper's devices is the Skipper's name for another, the deploy is
  refused (the same feature). A project point on a channel the unit does
  not have is refused by name; one on a Skipper device's channel the
  Skipper lists no point for is as that feature says. A project point is
  the Skipper's point of that name only on the same device, direction
  and channel (a `ch:` one by its profile); anywhere else the deploy is
  refused naming both, also when a rename in the same map would free the
  name. A `sim` point of the project under the name of a real point on
  the Skipper's list now (input or output, in any case, one an earlier
  deploy added too, and a name this deploy's renames would free) is
  refused, naming the point and the Skipper's device and channel: rename
  it, or delete its line to use the real one. A placeholder the program
  no longer uses is taken out first and refuses nothing. The Skipper's
  own `sim` points stop nothing. Names apart only in case go under one
  spelling. A device of the project with a Skipper device's name at
  another address is refused, as that feature says.
- **A deploy to a Skipper sends what was replayed, or nothing.** A page
  a box served, watching a Skipper. Deploy fixes the project, its
  program, the map to send and the Skipper list that map was made from
  when it starts, and nothing goes to the Skipper (no map check, no map,
  no program) before its list has been read and the box has replayed
  exactly that, whether or not the box's policy wants a replay. The
  replay (`POST /api/projects/{p}/replay`) always has the map to be sent
  as `io_map`, with no io.map in the project too, used for that replay
  alone and never stored. The real inputs a module reads that the
  recording lacks, or has as another type or role, are simulated at
  FALSE, 0 or 0.0. A recorded value counts only where the box's running
  map has that point on a real device which gave it a value and nobody
  forced it in the recording. The 201 gives `io_map_sha256`, the hash of
  the map replayed (`null` with none), `stand_ins`, the inputs
  simulated, `recorded_inputs`, those that used the recording (each
  sorted, `[]` for none), and `every_module_ran` (each one scanned at
  least once). Nothing is sent unless it is a 201 of that map in which
  every module ran and none faulted; a fault is named with its module
  and every simulated input, and a box whose answer lacks one of these
  needs updating. The sheet (`deploy sheet replay`) names the inputs
  "simulated at 0 or FALSE", says that conditions needing them at
  another value may not have run, and names the inputs that used the
  box's recording. A Skipper never gets project.settings: a project that
  sets a parameter of its program is refused before anything is sent,
  naming the parameters (put the value in the program, under `VAR`; a
  `VAR_INPUT` would get a placeholder at 0). Other settings stop
  nothing, and the sheet gives the Skipper's scan time and the replay's
  when they differ. The sheet says when the Skipper's I/O list changes,
  its own placeholders dropped among the changes, and "The box already
  runs this program" never turns Deploy off for a Skipper. Until the new
  I/O list is saved on the Skipper, any edit or save of the open project
  (typed, or applied from Describe; typed back too) stops the deploy,
  which says the project changed; another project opened, the page
  started over or the Skipper's list read as changed ends it with the
  reason, at once for the first two. Once the list is saved the program
  replayed with it still goes. The list is saved only when it differs
  from the Skipper's, and a late answer from another deploy drives
  nothing. With no `io_map` a replay is as it was (an input the
  recording lacks holds its module). A project replay's body is empty,
  `{}`, `{"replay": null}` (or a number, which does nothing) or a string
  `io_map`; anything else is 400, as any `io_map` is to a proposal's or
  a snapshot's replay. A replay with any stand-in is never evidence for
  a deploy or rollback on the box (428), though its content id is the
  same. The audit line of a replay on a given map has its hash and none
  of its text. A box deploy (no Skipper) is unchanged. Tests:
  `skipper_map_tests`, `box_projects_tests::skipper_names`,
  `box_projects_tests::skipper_frozen_tests`, `node_api_tests`,
  helmsman-plc `tests/projects.rs` (`*replay*`).
- **+ Add I/O from the device library.** A device whose map line names
  a library entry (by its EtherNet/IP identity, `cip=VENDOR:PRODUCT:...`,
  or by `device:STEM` with its profile in the project) lists that entry's
  named points under + Add I/O (`add io <device>`, `io add <channel>`),
  with "N more available" on its row; only a device nothing knows asks
  for an address (`io custom point`). Tests:
  `box_projects_tests::skipper_names::a_device_the_library_knows_*`,
  `ui_tests::device_io`.
- **Rename a point with its pencil.** Each point row in the Devices tab
  has a pencil (`rename point <name>`), enabled whenever the project can
  be written (as a double click and the menu's Rename are, even on a row
  whose device pencil is greyed), that opens the rename question a double
  click opens (`rename form`); where the project cannot be written it is
  greyed and its tooltip says why. A name typed with spaces is saved with
  `_`. The pane keeps its default width. Tests: `ui_tests::device_rename`.
- **A deploy to a Skipper never reaches another device's point** (card
  `skipper-wrong-unit`, 2026-11-30). On a Skipper's page, Deploy and Deploy
  on the sheet compare the project's io.map with the Skipper's I/O list
  before anything goes to the Skipper. A device is its transport, host,
  port and unit (or EtherNet/IP connection), defaults filled in, numbers
  compared as numbers; a profile's device is what its profile resolves to.
  - An exact match is looked for first: that device merges under the
    project's names (the feature above; until 2026-12-12 it merged under
    the Skipper's names, with "(the same channel): use X, not Y"), and
    nothing says to use the Skipper's name for a point.
    A device with no exact match, at the host of a Skipper's device, or
    under its name (whenever it has lines in the project, used by the
    program or not, or its address is not known), is refused before
    anything is sent or written. The refusal names both, says what
    differs and says "do not use" the other's points; under a Skipper
    device's name at another address it says the device is not the
    Skipper's of that name and to give the project's device another name.
    One named by an identity is scanned for first.
  - A project device that is one of the Skipper's under another name,
    beside a different Skipper device of the project's name, is refused;
    the refusal names both as they are written (the project's name, the
    Skipper's name for the device it is), says the Skipper has a different
    device of the project's name, and to give the project's device
    another name.
  - A point under the name of a real Skipper point, in any case, is
    refused unless it is that point (device, direction, channel and
    format); the refusal names both with their devices and channels. A
    `sim` point under such a name, a saved placeholder too, is refused,
    and the refusal says to rename it or delete its line to use the real
    one. So is a name io.map gives two points.
  - A program port with no line in io.map binds to the Skipper's point of
    its name, and the placeholders the page adds are not refused.
  - A point on one of the Skipper's own devices, on a channel the Skipper
    has no point on: when the program uses it, refused, naming the point,
    its device and channel, and saying to add that line to the Skipper's
    own I/O list first (which restarts the Skipper). Not used: left out
    with a note, its line kept in io.map as it was. The page never turns a
    project's real line into a `sim` line (Deploy or a Describe Apply).
  - A hand-written EtherNet/IP device line with `profile=moxa-e1213`
    (not only a library `device:` line) is checked against that profile
    before a deploy to a Skipper (Nick, 2026-12-13, card
    `handwritten-profile-channel-check`): an input at `di:12` or beyond
    and an output at `do:8` or beyond (`di:0` to `di:11`, `do:0` to
    `do:7` are the E1213's) is refused by name, naming the point, its
    device and channel and the last one the profile has, on one of the
    Skipper's own devices and on a new one of the project, used or not;
    a `profile=` there is not (`moxa-e12l3`) is refused naming the
    device and the one built in, saying nothing was sent and to fix the
    `profile=` on the device line. Nothing is sent, io.map is as it was,
    and a project saved with such a typo still opens (the refusal comes
    at Deploy). A line with no profile (raw assembly, Modbus) is not
    checked against one. The box and a Skipper refuse the same lines on
    their own. Tests: the last nine in `skipper_map_tests` (from
    `a_point_past_the_profiles_channels_is_refused_by_name_on_either_layout`),
    `wrong_device_tests::profile_channel_tests`, and the stand-in's
    `deploy_with_list`.
  - A program with a located address (`%QX0.0`, `%IX0.0`, with or without
    AT; not in a comment or a string) is refused, naming the address, when
    the list to send lays out the project's points otherwise than its own
    list. With no io.map, or io.map the Skipper's own list, as before.
  - Deploy before the page has read the Skipper's I/O list is refused ("the
    Skipper's I/O list has not been read yet") and sends nothing, not even
    the check; the list arriving deploys nothing until Deploy is pressed
    again. A Describe Apply then rewrites no io.map.
  - The Skipper's list is read again before each write (the check, the
    list, the program); if it changed since the comparison, the deploy
    stops there. A write goes only when that read answered 2xx with the
    list this deploy compared (or, before the program, the list it just
    saved): an error, no answer, a body that does not parse or another
    list stops the deploy, says so, and sends nothing more. The one
    exception: no answer right after this deploy's own list save (the
    Skipper restarting) is read again. When the Skipper then never
    answers, the deploy ends and says the new I/O list was saved and the
    new program was not sent, so the Skipper has its stored program on
    the new list, stopped (a Skipper never starts its program by itself,
    below). A later deploy compares for itself and never goes on an
    earlier one's comparison.
  - A point left out and kept in io.map keeps its device line with it:
    the io.map saved still loads, means the same devices, and deploying
    it again ends as the first time did: the same io.map and Skipper
    list, the program sent again, and no list sent when the Skipper
    already has the one the first deploy sent.
  - The program sent is the program checked: an edit in the editor or a
    Describe Apply while the deploy is under way is never sent unchecked
    (the deploy sends the program it checked, or stops and says the
    program changed).
  - A program that does not build counts as using every point left out
    for its channel: refused as above, nothing sent or written.
  - Channels are compared as the Skipper reads them (`coil:05` is
    `coil:5`; on the E1213 by its EtherNet/IP profile `in:0.0` is `di:0`).
    Refusals say "input" and "output"; a located refusal names the point
    at the address in the project's list and in the list to send; a
    profile the page could not read, at a Skipper device's host, is said
    to be that. A line `in x bool SIM` is a sim, as `sim` is.
  - Deploy on the Run question (Run on a program the Skipper does not
    run) goes to the Skipper through every check above, as the Code
    header's Deploy does.
  - Refused: nothing is sent to the Skipper, io.map is not rewritten on the
    page or the box, and neither the page nor what Describe gives the model
    says to use the other point or that Describe can make the change; the
    model is told of the clash. An Apply on Describe keeps to this too. A
    program that does not build changes none of it, and while the page has
    not read io.map nothing goes to the Skipper.
  - The bench (press-5's list of 2026-11-30, with or without its two
    placeholder lines, and with the drive named `motor` at its address)
    deploys as it did, the drive named `motor` going under that name.
  Tests: `skipper_map_tests` (the merge, and the property
  `any_merge_not_refused_*`),
  `box_projects_tests::skipper_running_tests::wrong_device_tests` (the page;
  round 2 in its `what_was_checked_tests`, round 3 in its
  `round_three_tests`).
- **What the Skipper runs.** A box-served page watching a Skipper, a
  project open: the canvas draws the program the Skipper runs. When its
  source differs from the open project's program (leading and trailing
  whitespace aside), a line on the canvas (`skipper mismatch`) says so and
  names the project ("The Skipper is running a different program, not
  first_time."); with the same program there is no line. "<project> has
  not run yet. Deploy it to see it here." is said only when the Skipper
  runs nothing (Nick's recording, 2026-11-29). Tests:
  `box_projects_tests::skipper_running_tests`.
- **A Skipper never starts its program by itself.** After any restart (a
  power-on, a save or an update that restarts it, a crash, a watchdog, a
  dip in the supply, the reset button) the stored program is loaded and
  shown as stopped until someone presses Run (Nick, 2026-11-30). So a
  Stop holds over every restart. Its record still says whether the
  program was left running: Stop, a fault, a stored program that does
  not compile and a deploy that ran but did not fit in flash are recorded
  as stopped; Run, Restart and a deploy that is kept are recorded as
  running before the program starts, and are refused, with the program
  left stopped, when that fails. A restart the Skipper plans itself
  records "stopped" first, and any boot that finds "running" writes
  "stopped" before it compiles the program. The newest record counts only
  with the one before it whole beside it, so a first save is written
  twice; a record in doubt is rewritten as stopped. Two records that both
  fail their check are never written over by anything but a deploy: not
  at a boot, by a Stop, by a settings save or by an update. The Stop turns
  the outputs off and says it is not saved; the settings save and the
  update are refused, saying so, and restart nothing. A list save is
  refused there too, by the Skipper's flash (a list with no program is
  not written over them; not covered by a host test). A deploy whose own
  record is written and read back makes them readable again, and from
  then on a Stop is saved and a settings save restarts; one whose record
  fails leaves them as they were (tests: `sequence`,
  `*unreadable_slots*`). A program that starts
  by itself when the power comes back (autostart, approved by an engineer)
  is card `skipper-autostart`, not built.
  - **A list save is taken only when flash holds what runs** (card
    `skipper-list-save-stateless-rule`, Nick, 2026-12-13). `PUT
    /api/io_map` is taken when flash holds the loaded program (same name
    and source) on the list the node booted with; or holds no program and
    only has to keep that list; or nothing is stored and nothing is
    loaded; or the stored program did not compile at boot (the node came
    up with nothing loaded), so the save is the way out. A repeated write
    of the same list is let through only as a retry of the same save.
    Otherwise it is 500 with `{"error": "the list was not saved
    and nothing was changed: the stored program is not the one this node
    is running, since a deploy did not fit or a save could not be
    confirmed. Deploy a program that fits, or restart the node, then save
    the list again"}`, nothing is written, and nothing stops: the program
    keeps running. So a list save after a deploy that ran but did not fit
    is refused, and after a save that landed unconfirmed too; a restart
    (which loads what is stored) or a deploy that is kept lifts it. The
    page shows the whole advice ("The Skipper did not take the map (HTTP
    500): ..."). Tests: `helmsman-nodecore/tests/list_save_allowed.rs`,
    `helmsman-nodesim` stand_in `list_save_rule::*` and
    `control_port::a_save_that_landed_but_was_not_confirmed_is_said_and_holds_off_the_next_save`,
    `node_map_tests::a_list_save_refused_for_the_stored_program_shows_all_its_advice`.
    A save that landed unconfirmed (500, "it is there now") is not shown
    as refused: the page says the list is saved and the Skipper's program
    stopped, and to turn the Skipper off and on before the next deploy,
    which would put the earlier list back. Tests:
    `node_map_tests::a_list_saved_but_not_confirmed_is_not_called_refused`,
    `skipper_frozen_tests::a_list_saved_but_not_confirmed_says_to_restart_the_skipper_first`.
  - `GET /api/node` says why a program is stopped and whether that is
    `saved` (`stopped`: `why` is `asked`, `fault`, `unexpected_restart`,
    `recorded`, `doubt`, `map`, `not_loaded`, `save_failed` or
    `no_program`; `null` while it is not). `unexpected_restart`: it was
    running and the Skipper restarted without planning to (a power cut or
    a crash). After a save or an update it is `recorded`. After the next
    restart the reason is `recorded`: the record holds no reason.
  - **One-step deploy with its I/O list** (`POST /api/deploy`, the token):
    `name`, `source`, `io_map` and `base_io_map_sha256`, the SHA-256 of
    the list the page last read (`GET /api/io_map` gives it as `sha256`).
    If the Skipper's list has changed since, it is a 412 with the list's
    `io_map_sha256` now, and nothing changes. With the same list it is
    the deploy of `PUT /api/modules/{name}`. With another list, that list
    is held to what `PUT /api/io_map` holds a list to (422, 409 for one
    not checked), program and list must fit one record (413), and a
    program that does not compile is the deploy's 422; each changes
    nothing on a Skipper that was stopped (for one that was running, see
    the next row). Otherwise the answer is 202 (`restarting`, `status.state`
    "stopped", the new `io_map_sha256`): the outputs are turned off,
    program and list are saved in one record as stopped, and the Skipper
    restarts with both loaded and stopped until Run. A Stop or a power
    cut on the way leaves the old program with the old list, or the new
    with the new, never one with the other's. 400 for anything but that
    object, a body that names any key twice among them (however the key
    is spelt with escapes). An empty program on a new list is a 400 too,
    after the 412. The checks come in that order, and a request that
    fails two gets the first one's answer: the token (401, 403) before
    the body is read, then 400, then 412 before the list or the program
    is looked at, then the list's own refusal, then 413.
  - A deploy whose program does not compile, on a Skipper whose program
    was running, says what it changed (main session, 2026-12-12): with a
    new list (`POST /api/deploy`) the program that ran is left stopped;
    a plain deploy restarts the program that ran from its start, its
    outputs turned off and its memory cleared. The 422 then carries
    `module`, `status.state` as it is after (`stopped`, or `running`),
    the checker's `errors`, and an `error` that says the program was
    stopped, or restarted, and differs from the 422 of a Skipper where
    nothing changed. When the program that ran cannot be loaded again,
    nothing is loaded: the 422 has `status.state` `stopped` and no
    `module`, and says no program is loaded and that a deploy brings
    one. Tests: `deploy_refused_reply`.
  - A program that faults before the answer to its Run, Restart or
    deploy has gone is never answered as running, and its fault is
    recorded as a stop.
  - The scan loop gives way after every scan, at least 1 ms, also when a
    scan takes longer than its period: a late scan skips the ticks it
    missed (counted in `overruns`), so requests, a Stop and the devices
    are never shut out. One scan is bounded by the interpreter's
    instruction budget; a Stop waits for the scan under way.
  - Stop turns the outputs off first, gives every device a short time to
    be sent that, and then saves the stop. The answer says whether it is
    `saved` (if not, the program is stopped now and a restart could start
    it) and, under `outputs`, what is known for each device: `answered`,
    `sent` (nothing says it arrived), `not_sent`, `link_down` or
    `no_outputs`. None of these says that a machine has stopped moving.
  - A Stop needs no token (Nick, 2026-12-13: Stop open, Run guarded):
    with none, a wrong one, or on a Skipper that has none set, it stops
    what is loaded, whatever name it is sent to, and its answer names that
    program, and it calls off a Run, a Restart or a first deploy still
    under way. Run and Restart still need the token (401 without it). A
    Stop with no token sent by a web page (it names the page's `Origin`)
    is taken only with the header Helmsman's page sends
    (`X-Helmsman-Request: 1`); a form or link on another page is a 403,
    and the program runs on. With no program it is a 404
    that claims no stop, and still calls off a first deploy on its way.
    Run and Restart need the program's own name.
  - A Stop is always taken, also while the Skipper saves, updates or is
    about to restart, and calls off a start that has not happened yet.
    Meanwhile Run, Restart and Deploy are refused (503). Starts that
    write to flash, repeated too fast, are refused (429); a Stop never
    is.
  - **A firmware update needs the program stopped.** While one runs `POST
    /api/firmware` is a 409 that says to stop it first; it is taken when
    the program is stopped or faulted, or there is none. The Skipper
    comes back stopped. If the stop cannot be saved the new image is not
    selected, and however an update fails the program is still stopped.
    The new firmware can be confirmed without a program having run on it.
  - After a stop, a fault, a deploy or a restart of the program, no output
    or shared value left over in the outputs is sent. A deploy and Restart
    also clear the program's `%M` memory. Run goes on where the program
    left off, with its variables and `%M`, and can turn an output on at
    once; only Restart begins again. A refused deploy of a running program
    puts the one before it back from its initial values.
  - The outputs are sent as soon as they are turned off, also to an
    EtherNet/IP device with a long RPI, and to a Modbus device before
    anything more is read from it.
  - A stored I/O list that does not read, or is not for this board, is
    not used, and nor is the factory list in its place. The program is
    loaded and stopped, and Run, Restart and Deploy are refused (409,
    naming the I/O list) until one that can be used is saved. Stop, a
    save and an update still work. `GET /api/io_map` gives the saved
    text, and why it is not used in `error` (`null` if it is). While it
    is not used the Skipper knows no device, so it cannot send zeros
    either.
    An empty list is still the factory list. A bench build puts its own
    program only on a Skipper that never had one, and leaves it stopped.
  - `GET /api/node` says whether a Skipper does all this (`keeps_stop`).
    The page takes a Skipper as one that does not when the field is
    missing or `false`, or when the answer is not a whole node info (no
    `uptime_ms` count in it), whatever that answer says. An answer that
    is not a 200 changes nothing: the page goes by the last node info
    it read, until it stops watching that Skipper.
  - Not covered:
    - A crash or a power cut after Stop and before the answer says
      `saved` leaves "running" on flash. No boot starts it now; autostart,
      when it is built, must not either.
    - Which program is loaded after the newest record was lost: it is the
      one before it, with its own I/O list, stopped. A first deploy cut
      off after the first of its two writes comes back with the new
      program, stopped, `why` `doubt`. `why` is `doubt` only
      until the next restart, and then `recorded`. Run starts that older
      program, so compare it with the project first.
    - A Skipper that hangs. No watchdog runs, so it stays as it is, with
      its devices' outputs, until someone resets it or cuts its power.
    - Firmware from before this, also after an update falls back to it,
      starts a stopped program, and clears the stop when it saves a
      program or an I/O list. It does the first update to this firmware,
      and takes it with the program running and its outputs on; this
      firmware then comes up stopped.
    - The outputs between a crash and the zeros that follow it: the
      devices can keep their last outputs until the links are back. A
      drive that keeps turning when its controller goes quiet (the MDrive
      does) is not stopped by a restart, a crash or a power cut of the
      Skipper: it needs a stop of its own.
    - How long one scan can hold up a Stop on a board (the instruction
      budget's time there) has not been measured.
  - Tests: helmsman-nodecore `tests/sequence.rs`, `tests/runstate.rs`,
    `tests/restart_cause.rs`, `tests/deploy_with_list.rs`,
    `tests/pace.rs`, `tests/program_select.rs`,
    `tests/boot_map.rs`, `tests/outputs.rs`, `tests/zeros.rs`,
    `tests/stop_reply.rs`, `tests/stop_and_update_routes.rs`,
    `tests/stop_record.rs`, `tests/program_flag_frames.rs`,
    `tests/keeps_stop.rs`, and the canvas's `node_api_tests`.
- **An HMI reads the Skipper, and changes only what the I/O list lets
  it** (Nick, 2026-12-13; docs/EDGE.md "Guarding what an HMI may change,
  and the register list"). Skipper routes, `GET /registers`,
  `GET /api/registers`, `GET /api/registers.csv` and
  `PUT /api/registers/{name}`: the table above is
  held to the box's route list, so a Skipper's routes are written here, as
  `GET /api/node` and `POST /api/deploy` are. Journey: put `share` lines in
  the Skipper's I/O list, with options after the address
  (`share fill_weight real hr:20:f32 unit=g min=50 max=500 decimals=1`,
  `share recipe int hr:30 locked`), and deploy a program that takes
  `fill_weight` as an input and writes `recipe` as an output. Open
  `http://SKIPPER/registers` with no sign-in: a row a shared value, in the
  list's order, with its
  table, 0-based address, number (the address plus one), count (2 for a
  32-bit value), type, format, unit, limits, decimals, access (`read`,
  `read/write` for a coil or holding register the program takes as an
  input, `locked`) and the function codes that read and write it.
  `/api/registers.csv` is the same list to import (a header row, CRLF line
  ends, a field quoted when it holds a comma or a quote) and
  `/api/registers` is it as JSON with `modbus_port` (502, or null while
  nothing is shared), and for each value `value`, what it holds now, and
  `write`: `open`, `token` for a locked value the program takes as an
  input, or null for one that is only read (an `ir` or `di`, or not an
  input of the loaded program). The page gives the word order of a 32-bit value
  (high word first, low first for an `sw` format) and the exceptions a
  refused write answers with; when the saved I/O list does not read, it
  says so and that nothing was changed, where an empty list says it shares
  no values yet. `GET /api/io_map` gives `locked` as a locked share's
  access, as the list does. From an HMI on the plant network: a write to
  `recipe` (FC 6 or 16) answers exception 02 and changes nothing, while
  the program's own writes to it show as it runs. A locked share the
  program takes as an input reads 0 until it is written over the API
  with the Skipper's token (below). A `fill_weight` of 500 is taken and 500.1 answers exception 03; an FC 16
  with one value out of its limits writes none of its values. A list
  without the options reads as it did; a bad option (`locked` on a `di` or
  an `ir`, a limit on a bool, `min=` not below `max=`, a word or key the
  line does not know, a unit that is empty, over 16 characters or not
  printable) is refused with its line number. The box keeps the
  options as written when it saves the list. From a screen that is no
  Modbus master (a phone, a web panel), `PUT
  http://SKIPPER/api/registers/fill_weight` with `{"value": 120.5}` and no sign-in answers 200 `{"name":
  "fill_weight", "written": true}`, and the program reads it on its next
  scan (also one written while it is stopped, when it runs). The same
  guards hold: 999 is a 422 that names the limits, `level` (an `ir`) or
  a value the program does not take is a 409, a name the list does not
  share is a 404, and a body that is not `{"value": ...}` of the value's
  kind or does not fit its format (a 1.5 or a 65536 for a `u16`, 1e60
  for a real) is a 400, never wrapped. A whole number may be sent as
  `12`, `12.0` or `1.2e1`; `12.5`, or `-1.0` for an unsigned value, is a
  400 that gives the range. The name is matched whatever its case and is
  not percent-decoded; a body that repeats `value` is read as its last;
  one longer than the Skipper reads is a 413, not logged. A write with no
  token from another web page (an `Origin` and no `X-Helmsman-Request`
  header) is a 403 and writes nothing; with the header or the token it
  meets the guards above. A real reads back in the list as written
  (60.1 reads 60.1). With a saved list that does not read, a write is a
  409 that says to check the list. `recipe`, locked, takes the write
  only with the Skipper's token as a bearer: without it, or with a wrong
  one, 401; on a Skipper with no token set, 403. Every refusal says what
  was refused and ends "Nothing was changed.". Not covered: none of this
  has run on a board or against a real HMI. Tests: helmsman-nodecore
  `tests/share_options.rs`, `tests/share_write_props.rs`,
  `tests/registers.rs`; helmsman-io `tests/node_share_guards.rs` (the
  box's own Modbus client against the Skipper's server) and
  `tests/text.rs`; helmsman-nodesim `tests/stand_in/share_writes.rs`
  (the write over the API, end to end).
- **A Skipper keeps a list of pages that may change its open values without sign-in**
  (card `skipper-open-writes-from-pages`, 2026-12-13). Journey: open the
  Skipper's own page (settings), add a page's address under "Pages that
  may control this Skipper without sign-in", save (with a token set, type
  it in "Current API token"), then write an open value from that page
  with no token. Up to 4 pages, 85 characters in all (about three
  addresses like `https://192.168.33.100:8081`; a save over either is a
  422 that says so, at once, however long the body), each written as a
  browser sends an `Origin` (scheme and host, the default port and case
  dropped, no path); an address that is no page address, or one twice, is
  refused at save. An empty list, the default and what a record saved
  before the list reads as, lets no web page write. A `PUT
  /api/registers/{name}` with no valid token from a page not on the list
  is a 403 that says Nothing was changed. and how to list the page or
  sign in, before the name or body is read; it says "it carried no
  token", or "the token it carried is not this Skipper's" when a wrong
  one came; from a listed page with the `X-Helmsman-Request` header it is
  acted on. The Stop stays open to every page that sends the header,
  listed or not (without the header it is the old 403). The Skipper's
  token is acted on from any page, and a wrong token lets no unlisted
  page write. A request with no `Origin` (a panel, Modbus, a script) and
  every read are as before; the list never opens run, restart or the
  locked `recipe`. Settings saved by older firmware still load, a record
  with a list reads on older firmware, and stored list bytes that do not
  read as a list load as an empty list with the token and the other
  settings intact. Not covered: a real browser against a board. Tests:
  helmsman-nodecore `tests/page_list.rs` (fixtures
  `settings_v1_before_pages.bin`, `settings_v1_with_pages.bin`);
  helmsman-nodesim `tests/stand_in/holds.rs` and `share_writes.rs`.
- **The Skipper keeps a log of every Modbus write, written or refused**
  (docs/EDGE.md, "The write log"). Skipper routes, `GET /writes` and
  `GET /api/writes`, both open reads; `/registers` links to `/writes`
  and back. Journey: with the `share` lines and program above deployed,
  from an HMI on the plant network write `fill_weight` (FC 16) to 120.5,
  then 999, then write `recipe` (FC 6). Open `http://SKIPPER/writes`
  with no sign-in: three rows, newest first, each with when (time ago,
  `40 s ago` to `2 d 4 h ago`, or the date and time in UTC once the
  Skipper's clock was set), the address the HMI's connection came from
  (`unknown` if it never gave one), what was asked for (`fill_weight =
  120.5 g`, `run_cmd = on`; four values, then how many more; a value
  the request carried only part of shows its name alone), the table,
  first address, count and function, and the result: `written`, or
  refused with its exception and what it means here (03, outside the
  limits or not whole, so the 999 g row shows the 999 that was refused;
  02, not shared, locked or not an input of the running program; 01, a
  function the Skipper does not take, FC 22 and FC 23, an FC 23 listed
  by the range it writes). A request for no registers, or cut before its
  count, is listed with a count of 0 and no values. The same request
  with the same values from the same address and with the same result
  is one row wherever it is, counted under `Times` and moved to the top,
  so any number of panels writing the same values every cycle keep one
  row each; a value changed twice is two rows, and so are two requests
  that differ only past the eight values a row shows. Written and
  refused rows are kept apart, 64 and 32: no flood of refusals pushes
  out a write. When a half is full, a new row takes the place of the
  oldest row of the address that holds the most there (a tie goes
  against the address whose oldest row is oldest; connections with no
  address count as one), so a controller writing a changing speed every
  cycle for hours leaves a panel's one `fill_weight = 480 g` row in the
  list. Distinct writes from many addresses do push rows out, and the
  page then says older rows have gone. `/api/writes` is the same as JSON (`uptime_ms`,
  `kept`, `kept_refused`, `dropped`, `writes`, each with `names` and
  `values` side by side and `data`, the first eight values as sent).
  Reads leave nothing. A Skipper that has seen no write says nothing has
  tried to change a shared value since it started; the list starts empty
  at every start. A write over `PUT /api/registers/{name}` is listed
  too, written or refused (not a 404 or a 400), with `function` 0, `by`
  `api` (a Modbus write has `modbus`), the caller's address, the value
  asked for, and for a refusal `why` and no exception; the page says
  `web` under Function. A locked value asked for again and again without
  the token is one row for each value it asks for, counting `Times`, and no number of such refusals
  pushes out a write. helmsman-nodesim serves no Modbus and lists the
  writes that came over its API. Not covered: nothing of it has run on a board or
  against a real HMI; the P4 server's pushing of each answer into the
  log, and the peer it reads at accept, are not reached by a host test.
  Tests: helmsman-nodecore `tests/write_log.rs`; helmsman-nodesim
  `tests/stand_in/writes.rs` and `tests/stand_in/share_writes.rs`.
- **Run on a mismatch asks first.** With that line up, Run on the toolbar
  and its key (Space) send nothing: a question (`skipper run ask`) names
  the project and the Skipper's program and offers Deploy (`skipper run
  ask deploy`, the project's normal deploy), Run anyway (`skipper run ask
  anyway`, the one run of what the Skipper has) and Cancel (`skipper run
  ask cancel`, nothing sent). Enter there is not Run anyway. Stop is never
  asked; with the same program Run is sent at once. Tests:
  `box_projects_tests::skipper_running_tests`.
- **Stop is always sent.** On a page watching a box or a Skipper, signed
  in as whoever has Run/Stop (`run`), a second control is always Stop
  (`stop`): on the Editor and the Monitor, in one place whatever the page
  thinks the machine does, also while a read is out, a question is up or
  the page has lost the machine. A press on it, or on `run` while that
  shows Stop, sends one Stop to each program the control acts on (those
  listed as stopped too) as the press begins, however long or unsteady
  it is and whatever became of the ones before. It ends a Run's check
  and its questions. Space still asks first ("Stop the machine?"); its
  answer does what it asked, whatever the list says by then. Tests:
  `stop_press_tests` (P2).
- **Space asks, and a key answers only a question that was seen.** On a
  page watching a box or a Skipper, signed in as whoever has Run/Stop,
  Space on its release asks "Stop the machine?" (running) or "Start the
  machine?" (stopped) and names the programs. Only a plain Space asks: one
  pressed and let go with no modifier held at either, and no drag between
  (Space with a drag pans); nothing is left over from an earlier Space for
  a later release. Enter or Space answers the question only once it has
  been on screen for half a second and that key has been let go since it
  appeared. A key pressed sooner, a key held from before it (its repeats,
  and its first press after the window loses and regains focus), and two
  taps a slow page takes in one frame, or in the frame before the question
  was on screen, do nothing: the question stays and nothing is sent. After
  that, one new press sends one Stop, or one Run. Enter or Space with a
  modifier held (Ctrl, Alt, Shift or Command) answers nothing; the plain
  key after it does. Moving the keyboard focus onto the question's Stop
  or Start button with Tab changes none of this, and Enter or Space on its
  Cancel never sends. A page left alone with the question up (no input)
  takes the first press after the half second, also one that comes just
  after it; two taps that a slow page takes in one frame are still not an
  answer. Its buttons (Stop or Start, and Cancel) answer at once by click;
  Esc and a click outside cancel at once and send nothing. The question
  says that a key answers it once it has been up half a second. The
  page's own Stop control is never held up by it. In the simulation Space
  runs or stops at once with no question, and in a text field Space types
  a space. Tests:
  `stop_press_tests::space_confirm_tests` (Q1 to Q8),
  `box_projects_tests::space_on_a_box_*`, `ui_tests::hotkeys`.
- **A Stop press never becomes a Run.** After one, `run` shows Stop and
  is Stop, and Space asks about Stop, until the Stop has settled (a reply
  whose own state is stopped, or a read newer than the press) and two
  seconds have passed since the last Stop press. Then it shows Run, and
  a new press runs, once. A press is what the control showed as it
  began; a double click, a held key and its repeats are no new press. A
  Skipper's Restart button still only resets simulated inputs (Nick,
  2026-11-25). Tests: `stop_press_tests` (P3, P5).
- **A Stop that is not confirmed says so.** "Stopped" is said only when
  the reply's own state, or a newer read, says so, and nothing is said
  of the outputs. Any other reply, no reply, or no fresh "stopped" three
  seconds after the press puts up a red alarm (`stop alarm`) on the
  Editor and the Monitor: Stop is NOT confirmed, for each program by
  name, use the machine's own stop, and why. The page reads the state
  again and says what it found, and sends nothing again by itself. The
  alarm stays, across screens, projects, a reconnect, a lost session and
  a switch to the simulation (from the toolbar, the lost-box window or
  View), until a fresh read shows stopped; until then nothing on the
  page says stopped, the Log included. It names the box or Skipper it
  is about, and says that Run stays off for every program until a read
  shows each of these stopped. A fresh read is one the page sent after the last
  Stop's own reply or failure (or its three-second deadline, which every
  Stop press sets again, so a second Stop ends an alarm whose first Stop
  never answered): a read already on its way, or a stream frame, even
  one that comes in the same batch as a list answer and after it,
  confirms nothing; the rows of the list answer itself decide. A reply
  to an earlier Stop arriving while a later one is out neither confirms
  nor blocks, and one arriving when no Stop of that program is out (it
  was settled, or put away with "Checked at the machine", and Run may
  have followed) settles nothing: no confirmation, no alarm, no "stopped"
  in the Log. A give-up that arrives after a read confirmed the Stop
  writes no "not confirmed" note. While an alarm has a program to confirm, the page reads
  the list again about a second after the last read was answered or
  given up, and has at most one such read out (a Stop is never queued
  behind them); with only "no longer on the list" lines left it makes
  none. A control request that is not answered in 15 s is given up like
  a read, as no reply. After a confirmed Stop, a read that
  shows the program running is news, not an alarm. A reply that is not
  "stopped" is said as "its reply did not say stopped". Run and Restart
  are as honest: no "not changed" for one that may still happen, a box
  Run answered held says held, and no browser error text. Tests:
  `stop_press_tests` (P1, P4 to P6, V1, V2, V6, X1 to X3, Y1, Y2, Y4).
- **Run and Restart wait while any Stop is unconfirmed.** No Run and
  no Restart goes out within two seconds of a Stop press, or for any
  program while a Stop (which goes to every program shown) is not
  confirmed for one of the programs listed (Restart on a box). A program a
  fresh full list no longer has holds nothing: its alarm line stays and
  reads "<name> is no longer on the list. Its Stop was not confirmed:
  look at the machine.", with a "Checked at the machine" button on that
  line alone (`stop alarm checked <name>`) that removes it. No other
  line can be put away. Tests: `stop_press_tests` (V3, V4, X4).
- **A Stop that meets a lost session says how to sign in.** A 401 to a
  Stop on a box page signs the header out (Sign in, top right, shown and
  uncovered) and the alarm says in one sentence that the session ended
  and to sign in (top right), without a chain of colons; on a Skipper page it says to enter its token under Sign in
  (top right), as the deploy message does, and never "the box". Only a
  Skipper with firmware from before 2026-12-13 answers a Stop that way:
  a current one takes a Stop with no token (docs/EDGE.md, "A write over
  the Skipper's own API"). Either
  way the Stop is still not confirmed. Tests: `stop_press_tests` (V5).
- **The Stop tooltips say what the machine is.** On a Skipper page the
  Stop tooltips (Run/Stop showing Stop, and `stop`, on the Editor and the
  Monitor) name the Skipper, never "the box", and claim no audit: a
  Skipper keeps none. The Monitor's Restart tooltip on a Skipper page
  says what the press does there (resets the simulated inputs), not "the
  box", and claims no audit. Tests: `stop_press_tests` (X5, Y5).
- **Only a press on the Stop control itself is a Stop.** A press on a
  menu item, a window or a dialog button lying over `stop` (the open
  menu's View on the Monitor, the Skipper's token window on the Editor)
  is that thing's and sends nothing; on the control itself Stop goes as
  the press goes down. Tests: `stop_press_tests` (V7).
- **A refused deploy stays in front.** While the open project's last
  deploy is refused, the canvas keeps the reason by the mismatch line
  (`deploy refused`) with a sentence on what to do now and one button
  (`deploy refused help`) that opens the Help tab and asks about it. It
  goes when a deploy succeeds or another project opens. Describe's
  refusals offer the same button (`agent refused help`). Nothing opens by
  itself. Tests: `box_projects_tests::skipper_running_tests`.
- **Space over a side pane snaps it.** With the pointer over the left or
  the right pane (and not over a floating window lying on it), Space
  (pressed and let go, no drag, no modifier, no field or question holding
  the keyboard) sets that pane's width to the widest row in view at its
  natural width, plus the pane's padding and scroll bar, no narrower than
  the pane's minimum (120 pt) and no wider than leaves the diagram 40 pt
  (the window less 40 pt). A row that ends in buttons (a device with its
  edit and delete, an I/O card header, Describe's Send row) is shown in
  full with its buttons, in a pane no wider than that needs. Wrapping
  prose (Help, an answer in Describe) counts for at most a reading width
  of 480 pt. A second Space on the same pane while it is still at that
  width puts back the width it had, and when the snap narrowed the pane
  that Space is the pane's even though the pointer is now over the
  diagram, for as long as the pointer has not moved since the snap; once
  it moves, Space over the diagram runs or stops as before. Dragging the
  pane's edge or showing another tab first makes the next Space snap
  again, to the new content. A Space pressed over a pane and let go on
  another screen snaps nothing. It never runs or stops the program, never
  asks "Stop the machine?" and sends nothing to a box. Space with the
  pointer anywhere else (the diagram, the bottom panel, the header, a
  collapsed pane's strip) runs or stops as before, and moves no pane. The
  snapped width is the pane's size in a saved layout (`pane_layout`), kept
  and restored as a dragged width is. Help > Show hotkeys and the hotkey
  table (the keyboard page in Help) say both jobs of Space; with Show
  hotkeys on, the right-pane toggle's chip reads its own key
  (Alt+Shift+3) and each open pane's Space chip is an entry of its own.
  Where a pane's widest row is a row of buttons that wraps, Space fits the
  pane to that row either on one line or wrapped, depending on how wide
  the pane was. Tests:
  `ui_tests::space_snap`, `box_projects_tests::space_snap_tests`.
- **A run permissive starts on in the simulation** (Nick, 2026-12-13;
  docs/help/simulation.md "Inputs", docs/UI.md). In the simulation, a
  BOOL program input with no initial value in its declaration starts
  TRUE when its name reads as a run permissive: `run`, `enable`,
  `enabled`, `en`, `auto`, `permit`, `permissive`, `allow`, whole or as
  the first or last `_` part (`pump_run`, `auto_mode`), and `ready` only
  as the whole name, so a new program moves without a click. A push
  button name (`start`, `stop`, `reset`, `push`, `pb`, `button`, `btn`,
  `pulse`, `ack`, `trigger`, `jog` and their `_` forms), a sensor
  (`part_ready`), a permissive word beside a feedback, fault or negating
  word (`run_fb`, `run_fault`, `run_ok`, `auto_disable`), an explicit `:= FALSE` and every non-BOOL input stay
  as before. Stop and Restart do not reset an input, so a user's off
  stays off, and a hot deploy carries a user-set value over by name and
  type; an input the user never set takes the new build's start value
  on a deploy or a load. Requirement tests and boxes are unaffected. Tests:
  `playground_tests` (`a_bool_input_that_reads_as_a_run_permissive_starts_on`
  and its neighbours, `a_permissive_word_next_to_a_feedback_fault_or_negating_word_starts_off`,
  `an_untouched_permissive_takes_the_new_builds_start_value_on_deploy_and_load`), `ui_tests::io_cards::a_run_input_starts_on_so_a_new_program_moves_without_a_click`.
- **Enter stops the simulation** (Nick, 2026-12-12: "Pressing enter
  should stop the program", the playground run; docs/help/keyboard.md).
  In the simulation, on the Editor or the Monitor, with the program
  running or paused and nothing else holding the keyboard, a new plain
  Enter (no modifier, not a repeat) does what the Stop glyph (Shift+F8)
  does: the run ends, every value goes back to its initial one, the
  clock to zero. Enter never starts the program: stopped, it stays
  stopped. Ctrl/⌘ Enter is still Run or Pause and Ctrl/⌘ Shift Enter
  still Deploy; Shift or Alt Enter stops nothing. A field with the
  keyboard (Describe's, the code editor, Find, the start state, a name
  prompt) keeps Enter, also in the frame Enter makes it let the keyboard
  go; a button reached with Tab takes Enter as its click and nothing
  more; an open menu (the page's, the diagram's, a project's) or dialog
  keeps it too. Describe's Enter that sends, answers a question or
  deploys a held change does only that. A held Enter stops once, and one
  held through the window losing and regaining focus is no new press. On
  a box Enter stops nothing, asks nothing and sends nothing. Tests:
  `ui_tests::enter_stop`, `box_projects_tests::enter_stop_tests`.
- **Simulated is one entry in the Devices tab** (Nick, 2026-12-05: "All
  of the simulated variables should be under their own Simulated device
  so that they can be organized easier"; docs/UI.md). Devices tab
  (`tab:devices`, Alt+Shift+4), in the simulation and on a box, a
  project open: every simulated point is listed under one entry shown as
  Simulated (`device sim`), placed after every other device. Its points
  are the io.map signals on `box`, `screen` and `sim`, then the
  program's inputs and outputs io.map has no line for at all (in the
  simulation with their live value). There is no `box` or `screen`
  entry; `module` and an id no `device` line declares stay entries of
  their own. With nothing simulated there is no Simulated entry, and it
  goes once its last point is assigned to a device. It has no Edit,
  Delete, + Add I/O or device settings, and a click folds or unfolds it
  as it does a device. A right-click on one of its points offers Assign
  to device I/O… (`menu assign port`), the I/O tab's item and question:
  picking a channel writes the same io.map line the I/O tab writes
  (unsaved in the simulation; on a box into the open project's buffer,
  sent with Save and bound with Deploy), and the point moves under its
  device. It is off with its reason in the tooltip when no channel is
  free, in an example, and for an operator on a box. A point with an
  io.map line also keeps Remove…, Rename… and What is wired here…; a
  point with no line offers only the assignment, and a double click on
  it renames nothing. The left pane keeps its default width with the
  entry listed and its menu up. The agent's text of the devices keeps
  the map's own ids (`box`, `screen`) and is not grouped. Tests:
  `ui_tests::simulated_device`,
  `box_projects_tests::simulated_device_tests`.
- **A file Helmsman does not use stays in the project, shown and
  shut.** A box project can hold a file Helmsman has no use for
  (`pump-curves.json`, `main.st.bak`, `README.md`, a newer release's
  file). Files tab, the project open: each such file is listed under the
  project as its own row (`file NAME`) in the muted colour, and its
  tooltip says in plain words that Helmsman does not use it, that it
  stays with the project and is never built or run, that it cannot be
  opened or edited here, and that a right-click deletes it. A click or a
  double click opens nothing. A right-click offers a menu with one entry,
  Delete (`menu delete`), which asks as deleting any file does and on Yes
  removes that file from the box and the list, nothing else; the Delete
  key after a click on it deletes nothing. Deleting the file on screen
  shows `main.st` next (else another program, else a file that is not
  kept, else none), never a kept file, and typing afterwards changes no
  kept file. A draft an earlier page left for a kept file is not brought
  back: no edit is pending on it, and Save and Deploy go through. The
  programs beside it list, open, save and deploy as usual, and the kept
  files stay on the box unchanged. A project holding only kept files
  opens none of them. The Files pane keeps its default width with them
  listed and with a kept row's tooltip or menu up. The playground's Files
  tab lists an uploaded project's kept files the same way, and deleting
  the file on screen there never shows one. Tests: `box_projects_tests`
  (`kept`, `deleting_the_shown_file`), `ui_tests::files_tab`
  (`playground`).
- **The playground's account** (docs/decisions/accounts-and-orgs.md; the
  service is the relay's accounts function, its contract agent-relay's
  docs/accounts-protocol.md). A playground built with
  `HELMSMAN_ACCOUNTS_URL` (scripts/build-playground.sh; `make staging`
  and `make ship` pass the relay stack's `AccountsUrl`) asks the service
  who is signed in. A build without it behaves exactly as dev: nothing is
  asked, and no settings copy is written or applied (Simulate, Back to
  this box, light mode, reload, Simulate: light mode stays, and word
  wrap, the trend's colours and the I/O tiles do not revert).
  - *Signed out.* The header's right group shows Sign in (`account sign
    in`); it opens the site's `/account/` page in the same tab. The
    simulation, editing and the browser's projects are all there. The
    Describe tab says Describe needs sign-in (`describe sign in text`)
    with its own Sign in (`describe sign in`, the same page) and sends no
    turn. In the browser the card ends "The editor, the diagram and the
    simulation work without it."; natively it adds "With your own API
    key, Describe works without an account too." On the visitor's own key
    Describe works signed out, the turn going straight to the API on the
    key with no ticket (decisions: "Describe and the Agent need an
    account (or the visitor's own key)"); signed in, the own key wins
    (docs/demo.md "Own key wins") and no ticket is asked for. Deleting a
    project signed out says nothing about an organization.
  - *When the service cannot be used,* Describe says why by cause, sends
    nothing, and the simulation and the browser's projects are as they
    were. No answer at all: the service did not answer, check this
    computer's network connection. 429: "Too many requests went to the
    account service just now, so Describe cannot be used yet. Nothing was
    changed; wait a minute, then try again." 5xx: "The account service
    has a problem on its side, so Describe cannot be used now. Nothing was
    changed; try again in a moment." Refused: "The account service
    refused Describe for this sign-in. Nothing was changed; sign out, then
    sign in again." Refused asking who is signed in, with nobody shown
    signed in: "The account service refused this page, so Describe cannot
    be used here now. Nothing was changed, and it is not something you
    can fix from here.", and the header says signing in does not work
    here now; neither says to sign out. No status code or gateway text is
    shown.
  - *Signed in.* The badge (`account menu`) shows the person's name, or
    the address while they have none, cut short so the header and the
    panes keep their widths whatever the name holds (markup is drawn as
    text). Its menu has Account (`account page`, the `/account/` page)
    and Sign out (`account sign out`; its tooltip: "Signs you out here.
    Programs saved to your account leave this browser; one not saved
    stays, kept for you."). Each Describe turn carries the
    person's chat ticket (`x-account-ticket`). A ticket's life is counted
    from its arrival on this computer's clock (the service's expiry only
    shortens it), held between 5 and 10 minutes and renewed 2 minutes
    before it runs out, and tickets are asked for at least 30 s apart
    whatever the clocks say. A turn refused `ticket_expired` fetches one
    new ticket and goes once more; refused again, it says in plain words
    that nothing was changed and is not retried. A turn held for a ticket
    that does not come in 20 s says the wait for the account service
    timed out, the instruction was not sent, and nothing was changed.
    Until the first ticket comes Describe reads "Waiting for the account
    service to let Describe run for this sign-in…"; none in 20 s: "The
    wait for the account service timed out, so the instruction was not
    sent. Nothing was changed; try again in a moment."
    `allowance_spent` says today's turns are used up and when they come
    back, and is not retried. Every control here is reached with Tab and
    pressed with Enter or Space.
  - *Programs.* The account is the true copy and this browser a cache. A
    project made while the person is signed in is a program in their
    home space (its `.zip`), each save naming the version it started
    from; so is a conflict copy, and a project the person chose to bring
    in. Nothing else goes up by itself: at a sign-in every project found
    in this browser that is not the account's is offered (`account
    offer`), once per project per person, even to a person who answered
    an earlier offer. Bring them in (`account offer bring`) puts each in
    the account and removes nothing here; Keep them in this browser only
    (`account offer keep`) sends none and is remembered for that person.
    A change made in another browser replaces the copy here when this one
    has none of its own; a new browser signed in as the same person gets
    the programs, and a linked program whose copy here is gone comes down
    again. Changed on both sides, both are kept: the account's copy under
    its name and this browser's beside it as `<name> (conflict, <date>,
    <who>)`, here and in the account, and the page says so as information,
    naming both: the project here that now holds the account's version and
    the one holding this browser's changes. The conflict notice is logged
    once as information and neither turns the Messages tab red nor raises
    its error count. The conflict copy's account name is cut to the
    service's 120 characters (the program's name first, then the address
    to at most 60, each cut marked "…"), so a long name by a long address
    still keeps both. Two account programs whose names make the same
    local name both arrive (the second under a suffixed name that fits a
    project name) and both survive a reload. Saves made with the service
    out of reach stay here marked "not saved to your account yet" and go
    up when it answers; a gateway's garbled reply to a save does the
    same. A program deleted elsewhere keeps the copy here: a save answered
    404 says "{local} is no longer in your account. It stays in this
    browser only.", and it is not uploaded again on its own. A save that
    reached the account unanswered (after a sign-out wait gave up)
    leaves the account's copy holding these very bytes: the next sign-in
    relinks it to that version with no conflict copy and no notice. A personal program moved into an
    organization by a domain claim is followed to its new space: the next
    save lands there, nothing says it is no longer in the account, and no
    duplicate is made. Renamed while an upload is under way, it is one
    program under the new name, and its account name is the name as
    typed. In an organization's space a program's author may tick Only me
    (`account only me`), and untick it; the account then holds it as
    private, which the organization's owners and admins still see
    (decisions: "Admins still see it, and sign-in says so"), and its
    tooltip says so. A "Shared with you" row offers rename and delete
    disabled, each saying why. A program in the account the page cannot
    open is named in plain words, without file-format terms, and nothing
    here changes; it is logged once as an error, and a newer version gets
    its own entry (its detail ends "This was its version N."); a download
    never leaves the browser's store unreadable. The Files rows show a
    program by the account's own name, cut short on one line (never
    wrapped) at the panel's default width, with a tooltip giving the
    whole name and the name it is kept under here (a cut row's tooltip
    names the whole project in a build without accounts too). Program
    names from the account (up to 120 characters, any markup) arrive as
    projects whose rows stay inside the Files pane, and a name never
    becomes a path.
  - *Sign-out and an ended session.* Signing out empties the cache: every
    linked program in step with the account leaves this browser (the
    project, its link and its author's name), the person's own and an
    organization's alike. One that differs from the account gets one save
    attempt first, and sign-out waits for it, 8 s at most. From the press
    the badge is a disabled "Signing out…" (`account signing out`, tooltip
    "Your last changes are being saved to your account first, then you
    are signed out.") and a second press does nothing. The sign-out is
    remembered before the wait: a page shut or reloaded inside it sends
    `POST /signout` at once (`keepalive`, on `pagehide`), and a page that
    loads with a sign-out unfinished sends it and empties the cache as
    above before anyone is shown signed in. What still
    differs, and anything made while signed in that never reached the
    account, stays here as a project kept for that person, and the
    sign-out note names it. A kept project is never uploaded to, offered
    to or linked for anyone else: their row reads "kept for {shown}: not
    in your account". At its own person's next sign-in it is matched to
    its account program again (saved, or kept as a conflict copy), never
    duplicated. To anyone reading this browser signed out, a kept project
    looks like any other project here; a change made to it then goes to
    its person's account at their next sign-in (one programmer per
    browser). A session ended elsewhere, or one that ran out while the
    page was shut, ends the same way at the page's next look, and the
    badge is Sign in again.
  - *Settings* (light mode, word wrap and the rest of the typed record)
    follow the person. The browser's copy carries the person it was last
    in step with: for that person the newer copy wins; for anyone else
    the account's record wins when there is one, and the browser's copy
    seeds the account only when it has none. Nobody else sees them. A
    build with no accounts URL writes and applies no settings copy, and
    renaming or deleting a project there writes nothing for accounts. A
    kind of slip the Agent calls a habit (said three times) is written to
    the account, where only the person sees it and clears it (the site's
    `/account/` page); a habit the account already holds counts on the
    next page. No test reaches this yet: which slips have a kind is not
    written down here.
  Tests: `ui_tests::accounts` (each starts its own `agent-relay-local`
  from `HELMSMAN_ACCOUNTS_RELAY_BIN` and is skipped without it: the proof
  of the wire), `ui_tests::accounts_offline` (no relay and no network:
  the same rules against replies shaped after docs/accounts-protocol.md,
  run in CI); in the browser, `scripts/playground-accounts-smoke.py`.

- **The Monitor changes a Skipper's shared values, asking first**
  (card `hmi-monitor-controls`, Nick 2026-12-13: a phone on the plant
  network in place of a physical HMI). Journey: put the `share` lines of
  the HMI row above in a Skipper's I/O list (`fill_weight` 50 to 500 g,
  `run_cmd` a coil, `recipe` locked) with a program that takes them as
  inputs, and open the page on the Skipper (`?box=ORIGIN&monitor`) on a
  phone. While the Monitor shows the Skipper, the page reads `GET
  /api/registers` about once a second, and never off the Monitor or on a
  box that is not a Skipper. Under Controls, a value the Skipper lets the
  page write (`write` `open`, or `token` with the token held) is a row
  (`hmi {name}`): a BOOL has Turn on or Turn off (`hmi act {name}`), a
  number a field (`hmi field {name}`) and Set (`hmi act {name}`). A value
  the program writes, or one of a kind other than BOOL, INT and REAL, is
  no control. Nothing is sent by a tap or a key on
  them: each asks ("Turn run_cmd on?", "Set fill_weight to 120.5 g?"),
  and only Yes (`hmi yes`) sends `PUT /api/registers/{name}` with the
  value asked about, once. Yes takes no tap or key until the question
  has been up 0.6 s, so a double or triple tap on Set or Turn on never
  answers its own question; Cancel (`hmi no`) works at once and sends
  nothing, and the question closes by itself after 30 s and sends
  nothing. The question's words take the control's place, at least as
  tall as it was, and Yes and Cancel are on the line below, so a tap
  repeated where Set or Turn on was, at any pace, never lands on Yes;
  when that line is past the bottom of the screen it comes into view by
  itself. A Turn on or off question closes when the value changes under
  it; a number's does not. The number sent is the one the question
  shows: typed with more places than the value's `decimals`, it is
  rounded to them first (120.57 asks "Set fill_weight to 120.6 g?" and
  sends 120.6), and without `decimals` it is the 32-bit value's shortest
  text; the limits are judged on that number. A number outside the
  row's limits, not a number, or one 32 bits cannot hold is refused on
  the page ("Enter a number from 50.0 to 500.0 g.") and nothing is sent;
  the line goes when the field's text changes. Without
  the token, a locked value says "The engineer changes this, signed in
  with the Skipper's token (Sign in, top right)." and offers no way to
  change it. The answer is drawn in the value's row: "{name} was
  changed."; no answer says the Skipper did not answer and that it is
  not known whether the value changed, never that nothing changed. A
  change still unanswered after 10 s ("Sending…", the controls off until
  then) is given up: "The Skipper did not answer in 10 seconds, so it is
  not known whether {name} was changed. Check its value here before you
  try again.", the controls come back and the list is read again. A
  change given up on is remembered until its own answer comes: that
  answer never ends the wait of a change sent since (which keeps its
  "Sending…", its controls off and its own 10 s), and when it says the
  value was changed and nothing else is on its way for that value, the
  line says so; when it is the Skipper's refusal (a 401's locked words,
  a 409 or 422 in the Skipper's own words) the line says that instead,
  and a late no-answer leaves "not known". A phone that sleeps after
  Yes ends on the refusal it finds queued. Until that answer comes, or
  10 s after the give-up at the latest, that value's control takes no
  tap or key (other values' controls work) and its row says "Waiting
  for the Skipper's answer to the last change.", so a second try is never confused with the first: its
  200 reads "{name} was changed." and the first's late answer is never
  shown as its result; an answer to the latest change replaces its line with
  what happened. A refused
  token says the value is locked and to enter the token under Sign in;
  any other 4xx shows the Skipper's own words; any other status says
  "The Skipper answered with an error (HTTP {status}), so it is not
  known whether {name} was changed. Check its value here before you try
  again." One tap or
  key press never both asks and answers, and Tab with Enter or Space
  reaches every button. The rows fit a 390 pt phone and the desk, with
  taps of 44 pt and text of 16 pt, and leave the side panels their
  width. Registers that stop arriving are asked for again within 15 s,
  and an old value never looks live: when the Skipper stops answering,
  or its register list was last answered more than 5 s ago, the Controls
  say the values are old, an open question closes and nothing is sent;
  they come back once the list is answered again. Leaving the Monitor
  drops the list: back on it, no Controls show until a list is
  answered. A field keeps its focus and text when a row above it comes
  or goes. Not covered: light mode, and a real phone against a board. Tests: `box_projects_tests::hmi_controls_tests`
  (the page against a running `helmsman-nodesim`).

## The Account page (the site)

A page of the site (docs/account/, reached from the Account entry of the
site menu once accounts are switched on, below), the browser client of the accounts service. It has no route of
the box, tab or profile, so it has no row above and no parity journey: the
walk is `make account-smoke` (scripts/account-smoke.py), which drives it in
headless Chromium against a real accounts server given by
`HELMSMAN_ACCOUNTS_RELAY_BIN` and is skipped, with a printed line, without
it. What needs no browser is helmsman-canvas `tests/account_page.rs`: the
menus, Voice, the Content-Security-Policy, the script's markup rules and
scripts/account-page.sh.

- **The accounts switch.** `window.HELMSMAN_ACCOUNTS` in docs/site.js is the
  one switch, and the committed site has it `false`. Off: no Account entry in
  any site menu or footer (home, programming, skipper, security, account), and
  /account/ sends no request to any service and shows one line, "Accounts are
  not available on this site.", with no form and no status, roadmap or
  "coming soon". On: `scripts/account-page.sh <docs dir> <https url>` (run on
  the copy that is published) points the page at the service and sets the line
  to `true`, and every site page then lists Account beside Docs in its menu
  and its footer, with `aria-current="page"` on the account page's entry. A
  page served from localhost with `?accounts=http://127.0.0.1:<port>` points
  the account page itself at that service and nothing else: the menus and
  footers follow the switch in site.js alone, so on a committed (off) site no
  page gains an Account entry. The script run again with the same address changes nothing,
  and if it cannot do all of it (no site.js, no switch line, no meta tag, no
  matching connect-src) it exits non-zero and leaves both files as they were.
- **Sign in.** Account in the menu, type an address, Send code (or Enter),
  type the eight-digit code from the email, Sign in. A code that is not
  eight digits is refused by the page itself, with nothing sent. A wrong code
  says how many tries are left. A code works only in the browser that asked for it: the
  emailed link (`#email=&code=`) fills the two fields and waits, sending
  nothing until Sign in is pressed, and leaves nothing of itself in the
  address bar. Opened in another browser, with someone else's address and
  code, it does not sign anyone in and says the code was asked for in a
  different browser, with Send a new code as the way on. An address such as
  `o'brien@acme.com` goes through the emailed link like any other. An address or
  code in a link that is not one (markup, control characters, thousands of
  characters) is left out and never shown. Tab and Enter alone do all of it.
- **Your name and what is kept.** Name, Save name: kept over a reload. The
  habits Helmsman has noted are listed, each can be cleared, or all.
- **An organization.** Create an organization (you are its owner); invite by
  address as Guest, Member or Admin; the invitee opens the emailed link
  (`#invitation=`), signs in and Accepts; opened by another address it says
  the invitation is meant for another address. Owners change a role; an
  owner or admin Removes a member. An admin is offered Remove on admins,
  members and guests and never on an owner; only an owner removes an
  owner. Changing your own role away from owner, and Merge, ask a second
  time (Yes, change my role / Yes, merge) and send nothing on the first
  press. A person removed from a claimed domain is listed under Removed
  addresses and Restore brings them back.
- **Leave, delete, release.** Leave asks once and ends on "You left ..."
  (the sign-in screen, no error: leaving ends the person's sign-ins). The
  standing line under Leave says the only owner cannot leave, and the
  only owner, with others there or alone, is told to hand
  ownership on or to delete the organization. Delete organization asks
  once. Release (a verified domain) asks once.
- **A domain.** Claim a domain by DNS record or from a mailbox at it. The
  mailbox link (`#confirm=`) writes nothing when opened: it shows who asked, which
  organization would take which domain and what that means, and confirms
  only on Confirm. Do not confirm changes nothing. The link works once; a
  second opening says it was used. Everyone with an address there is then a
  member at their next sign-in; the page says so: people who already have an
  account there join at once, people at the domain who sign in later join when
  they first sign in. On a confirmation link the card's heading holds the
  keyboard focus. "Require organization sign-in" can be
  switched on once a domain is verified, and off again. A guest sees only
  the organization's name and their role.
- **Sign out, here or everywhere, and delete the account** (the button stays
  off until the address is typed).
- **Failures read as words.** A read the service does not answer (the
  confirmation preview) says it could not be reached and that nothing was
  changed; a write it does not answer says it may or may not have gone
  through, and keeps what was typed (a name, an eight-digit code). A Confirm
  that gets no answer says to press Confirm again and that if it then says the
  link has been used, the first press went through. A sign-in that gets no
  answer keeps the code and says to press Sign in again. A request still
  unanswered after 30 s stops and says it timed out (a read: nothing was
  changed; a write: it may or may not have gone through). A session that ends
  while an organization page's reads are in flight raises no page error: the
  sign-in card shows and the late replies are ignored. A sixth code in an hour, the sixth organization in a day, the 51st
  invitation and the 11th confirmation in an hour each say to wait and
  for how long, each naming what was limited ("You have made as many
  organizations today as one person may. Nothing was made."), never showing a
  code. Names and addresses are shown as text, never as markup, and one that
  sits inside a sentence is its own text-direction run (a `bdi` element), so
  a hostile or very long one does not reorder or widen the words around it.
  Changing your own role from admin to member asks a second time, like owner
  to admin. The `?accounts=` address is honoured
  only on a localhost page. At 360 px no screen scrolls sideways.
