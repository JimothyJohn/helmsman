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
| Run and stop a program | `module-control` | `GET /api/modules`, `GET /api/modules/{name}`, `POST /api/modules/{name}/stop`, `POST /api/modules/{name}/run`, `POST /api/modules/{name}/restart` |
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

## On the page alone

What follows is page state with no route, tab or profile of its own, so
it has no row above and no journey: the box's side of it is the rows it
uses (`deploy`, `health`, `history`, `projects`). The canvas's own tests
walk it through the page (docs/UI.md "Show Changes", Nick 2026-11-27).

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
  most 8 blocks or 30 lines; past that Apply is off and `agent pending
  refusal` says why. An output the instruction does not name (by its name
  in any case, `_` or space, a plural or -ed/-ing form of it, the name of
  its device in the project's io.map or the Skipper's I/O list, or the
  block in focus; io.map's reserved words box, screen, sim and module,
  and a token that is no device name, name nothing) is a warning,
  `agent pending warning`, inside the panel's width, and Apply stays on. A current file that does not
  compile is held to the line cap, with `agent pending note`. A new
  program from an example is not held. Tests: `ui_tests::show_changes`,
  `instruct_tests::a_held_change_*`, `box_projects_tests::on_a_box_*`,
  `box_projects_tests::on_a_skippers_page_a_device_*`.
- **Show Changes.** `agent show changes` with a change held: the Code tab
  shows the proposed file read-only (`st proposed`, `changes code note`)
  and the canvas the proposed diagram under the banner "Proposed change,
  not applied: the machine runs the current program" (`changes banner`),
  with Show current, Apply, Discard (`changes show current`, `changes
  apply`, `changes discard`), and beside the banner's Apply the same
  warning as the tab's for an output the instruction does not name
  (`changes warning`), inside the banner. The simulation or the box runs
  the current program the whole time. Tests: `ui_tests::show_changes`,
  `box_projects_tests::on_a_box_the_banner_shows_the_warning_beside_its_apply`.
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
  twice; a record in doubt is rewritten as stopped. A program that starts
  by itself when the power comes back (autostart, approved by an engineer)
  is card `skipper-autostart`, not built.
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
    nothing. Otherwise the answer is 202 (`restarting`, `status.state`
    "stopped", the new `io_map_sha256`): the outputs are turned off,
    program and list are saved in one record as stopped, and the Skipper
    restarts with both loaded and stopped until Run. A Stop or a power
    cut on the way leaves the old program with the old list, or the new
    with the new, never one with the other's. 400 for anything but that
    object.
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
  - A Stop with the token stops what is loaded, whatever name it is sent
    to, and its answer names that program. With no program it is a 404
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
    The page takes a Skipper without the field, or with `false`, as one
    that does not.
  - Not covered:
    - A crash or a power cut after Stop and before the answer says
      `saved` leaves "running" on flash. No boot starts it now; autostart,
      when it is built, must not either.
    - Which program is loaded after the newest record was lost: it is the
      one before it, with its own I/O list, stopped. `why` is `doubt` only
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
- **Run on a mismatch asks first.** With that line up, Run on the toolbar
  and its key (Space) send nothing: a question (`skipper run ask`) names
  the project and the Skipper's program and offers Deploy (`skipper run
  ask deploy`, the project's normal deploy), Run anyway (`skipper run ask
  anyway`, the one run of what the Skipper has) and Cancel (`skipper run
  ask cancel`, nothing sent). Enter there is not Run anyway. Stop is never
  asked; with the same program Run is sent at once. Tests:
  `box_projects_tests::skipper_running_tests`.
- **A refused deploy stays in front.** While the open project's last
  deploy is refused, the canvas keeps the reason by the mismatch line
  (`deploy refused`) with a sentence on what to do now and one button
  (`deploy refused help`) that opens the Help tab and asks about it. It
  goes when a deploy succeeds or another project opens. Describe's
  refusals offer the same button (`agent refused help`). Nothing opens by
  itself. Tests: `box_projects_tests::skipper_running_tests`.
