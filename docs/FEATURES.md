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
  device and point names where a project device is a Skipper device or a
  project point a Skipper point's channel (the Skipper's other points on
  that device go under the project's device name), and the deploy is not
  refused for it. A project point on a Skipper device's channel the
  Skipper lists no point for is sent on that device under the project's
  names, with no `sim` placeholder for it; one on a channel the unit
  does not have is refused by name. A project point is the Skipper's
  point of that name only on the same device, direction and channel (a
  `ch:` one by its profile); anywhere else the deploy is refused naming
  both, unless a rename in the same map frees the name. A `sim` point of
  the project under the name of a real point on the Skipper's list now
  (input or output, in any case, one an earlier deploy added too, and a
  name this deploy's renames would free) is refused, naming the point
  and the Skipper's device and channel: rename it, or delete its line to
  use the real one. A placeholder the program no longer uses is taken
  out first and refuses nothing. The Skipper's own `sim` points stop
  nothing. Names apart only in case go under one spelling. An address is
  what the Skipper's own parser takes (bits 0 to 7, nothing out of
  range); any other is refused by point and address. One channel has one
  format and type, else the deploy is refused naming both points, and so
  is a name that is there twice on new devices. A device is its
  transport, host, port and unit (or EtherNet/IP connection), with the
  defaults filled in, never its host alone: two units at one host are
  two devices, each with its own line, name and points, and a channel
  moves to another transport only through a profile that has it on both.
  A second EtherNet/IP connection to one host, which a Skipper cannot
  hold, is refused naming both. A device of the project with a Skipper
  device's name that is another device (its address, unit, port or
  transport edited) is not sent; a program that uses one of its points
  is refused by name, with no placeholder for it, and otherwise the
  deploy says which point it left out.
- **A project's deploy to a Skipper sends what was replayed, or
  nothing.** A page a box served, with projects, watching a Skipper: the
  project's Deploy, not the module editor of a page with no projects.
  Deploy fixes the project, its program, the map to send and the Skipper
  list that map was made from when it starts, and nothing goes to the
  Skipper (no map check, no map, no program) before its list has been
  read and the box has replayed exactly that, whether or not the box's
  policy wants a replay. The replay (`POST /api/projects/{p}/replay`)
  always has the map to be sent as `io_map`, with no io.map in the
  project too, used for that replay alone and never stored. The real
  inputs a module reads that the recording lacks, or has as another type
  or role, are simulated at FALSE, 0 or 0.0. A recorded value counts
  only where the box's running map and the map given have that point on
  the same device (transport, address, and unit or connection, under any
  name), direction, resolved channel and type, the device gave it a
  value for the whole window replayed, and that value is its own: a
  forced one is not until a real read has written the input since. The
  box's own channels never count. (The box records ten minutes, starting
  with no value until a device's first reading.) The 201 gives
  `io_map_sha256`, the hash of the map replayed (`null` with none),
  `program_sha256`, of the program joined as a Skipper is sent it, and
  `settings_sha256`, of project.settings (`null` with none), both from
  the same read of the files the box built, `stand_ins`, the inputs
  simulated, `recorded_inputs`, those that used the recording (each
  sorted, `[]` for none), and `every_module_ran` (each one scanned at
  least once). Nothing is sent unless it is a 201 of that map, program
  and settings (else the page says the box's copy of the project
  differs) in which every module ran and none faulted; a fault is named
  with its module and every simulated input, and a box whose answer
  lacks one of these needs updating. The sheet (`deploy sheet replay`)
  names the inputs "simulated at 0 or FALSE", says that conditions
  needing them at another value may not have run, names those that had
  no value for part of the recording (`partial_inputs`), and names the
  inputs that used the box's own readings of them. The page compiles
  the program with the Skipper's image sizes before anything is sent,
  and one it cannot compile is refused, naming the address. A Skipper
  never gets project.settings:
  a project that sets a parameter of its program is refused before
  anything is sent, naming the parameters (put the value in the program,
  under `VAR`; a `VAR_INPUT` would get a placeholder at 0). So is one
  whose settings give the program an `i=` or `q=` window while it uses
  any direct %I or %Q address, with `AT` or without. With no such window
  the sheet says the replay does not check those addresses on the
  Skipper. Other settings stop nothing. The sheet gives the scan time
  the Skipper reports (or says it could not be read) and
  the replay's when they differ. The sheet says when the Skipper's I/O
  list changes, its own placeholders dropped among the changes, and
  compares only with what the Skipper runs, never with the box's
  program: if that cannot be read it compares nothing and says so. It
  lists the real outputs the program drives that only the Skipper's list
  names, and never says more seconds were replayed than the modules ran.
  What it showed is what goes: if the program, map, Skipper's list,
  settings, simulated or recorded inputs or scan times are others at
  Deploy or in the deploy's own replay, nothing is sent and the sheet is
  shown again, saying what changed. Until the new I/O list is saved on
  the Skipper, any edit or save of the open project (typed, or applied
  from Describe; typed back too) stops the deploy, which says the
  project changed; another project opened, the page started over or the
  Skipper's list read as changed ends it with the reason, at once for
  the first two. Once the list is saved the program replayed with it
  still goes. The deploy's own saves, a second one too, and a file it
  does not need that is still loading end nothing; one it needs makes it
  wait or refuse by name. "Nothing was sent" is said only when nothing
  was, else "Nothing on the Skipper was changed" while that is known. A
  point on an undeclared device is refused, naming both. A program the
  Skipper refuses (422), or a write answered 503, 500 or nothing, is
  never said to leave the old program running; after a 422 the page says
  it may have restarted or faulted, and what it then read. One that runs
  but is not kept (202) is never "deployed": a restart runs the older
  one. The list is saved only when it differs from the Skipper's,
  and a late answer from another deploy drives nothing. With no `io_map`
  a replay is as it was (an input the recording lacks holds its module).
  A project replay's body is empty, `{}`, `{"replay": null}` (or a
  number, which does nothing) or a string `io_map`; anything else is
  400, as any `io_map` is to a proposal's or a snapshot's replay. A
  replay with any stand-in is never evidence for a deploy or rollback on
  the box (428), though its content id is the same. The audit line of a
  replay on a given map has its hash and none of its text. A box deploy
  (no Skipper) is unchanged. Tests: `skipper_map_tests`,
  `box_projects_tests::skipper_names`,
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
  has a pencil (`rename point <name>`), enabled as its device row's
  pencil is, that opens the rename question a double click opens
  (`rename form`); a name typed with spaces is saved with `_`. The pane
  keeps its default width. Tests: `ui_tests::device_rename`.
- **What the Skipper runs.** A box-served page watching a Skipper, a
  project open: the canvas draws the program the Skipper runs. When its
  source differs from the open project's program (leading and trailing
  whitespace aside), a line on the canvas (`skipper mismatch`) says so and
  names the project ("The Skipper is running a different program, not
  first_time."); with the same program there is no line. "<project> has
  not run yet. Deploy it to see it here." is said only when the Skipper
  runs nothing (Nick's recording, 2026-11-29). Tests:
  `box_projects_tests::skipper_running_tests`.
- **Run on a mismatch asks first.** With that line up, Run on the toolbar
  and its key (Space) send nothing: a question (`skipper run ask`) names
  the project and the Skipper's program and offers Deploy (`skipper run
  ask deploy`, the project's normal deploy), Run anyway (`skipper run ask
  anyway`, the one run of what the Skipper has) and Cancel (`skipper run
  ask cancel`, nothing sent). Enter there is not Run anyway. Stop is never
  asked. Run asks the same about the Skipper's I/O list, read afresh:
  when the project's deploy would change it or be refused over it, when
  the page saw it change since its own deploy of both, or when it cannot
  be read ("could not confirm"). With the same program and list, Run is
  sent at once. Tests: `box_projects_tests::skipper_running_tests`.
- **A Run whose result is not known says so.** A 503 or no reply does not
  mean that the Skipper did nothing: it may still do it. The Editor and
  the Monitor (`control result`) say that the Run's result is not known
  and that it may still happen, read the Skipper again and say whether
  they found it running or stopped. That stays while it is stopped, and
  nothing is sent again. A 200 counts as running only when its state is
  "running". Tests: `box_projects_tests::skipper_running_tests`.
- **A refused deploy stays in front.** While the open project's last
  deploy is refused, the canvas keeps the reason by the mismatch line
  (`deploy refused`) with a sentence on what to do now and one button
  (`deploy refused help`) that opens the Help tab and asks about it. It
  goes when a deploy succeeds or another project opens. Describe's
  refusals offer the same button (`agent refused help`). Nothing opens by
  itself. Tests: `box_projects_tests::skipper_running_tests`.
