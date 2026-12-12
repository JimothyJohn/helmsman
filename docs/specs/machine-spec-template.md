# Machine spec: `machine_name`

<!--
DRAFT (2026-12-03, after Nick's review). Nothing reads this file yet.

How to fill it in
- Sections 2 (Devices), 3 (Signals), 5 (Sequence) and 11 (Acceptance tests)
  are required. Any other section may say "none"; a default is then
  proposed for it, and nothing is used until you approve it.
- Keep every heading and every table header as it is. Add rows and delete
  the example rows.
- A cell you cannot fill yet takes a question mark. Everything the spec
  states in full is built and runs on simulated points; each "?" and each
  thing left out is parked as an open question beside it.
- Once the machine is built this file stays in the project as its record.
  A later change that differs from it updates it in the same approved
  change.
- Names (machine, devices, signals, settings) are lower case letters, digits
  and underscores, starting with a letter, with no spaces: `infeed_motor`.
- Text in angle brackets is a hint. Replace it.
-->

## 1. Machine

| | |
|---|---|
| Name | `<machine_name, up to 48 characters>` |
| What it makes or does | <one sentence> |
| Rate | <parts per minute, cycle time, or "continuous"> |
| One cycle | <what one part or one batch goes through, start to finish, in a sentence or two> |
| Stations, in order | <station 1>, <station 2>, ... |

## 2. Devices

Up to 16. One row for each thing on the network that the machine reads or
drives: remote I/O blocks, drives, robots, instruments. Sensors and
actuators wired to an I/O block are not devices; they go in section 3.

Address is the address the device is to have on this machine. If it is not
set to that yet, say how the device can be found in "Found at": its MAC
address, its present address, or "factory default". The device is then
looked for and the change of address is offered; nothing is changed on a
device until you approve it.

A make and model that is not in the library needs its vendor file: put the
EDS file, or the register table from the manual, beside this spec and name
it in "Vendor file". Without one the device is parked as an open question
and its signals run simulated.

| ID | Make and model | Job on this machine | Protocol | Address | Found at | Settings | Vendor file |
|---|---|---|---|---|---|---|---|
| `io1` | Moxa ioLogik E1213 | Panel and clamp I/O | Modbus TCP | 192.168.1.50 | factory default | unit=1 | |
| `<id>` | <make and model> | <what it does here> | <Modbus TCP or EtherNet/IP> | <the IP address it is to have> | <blank if it already has that address; else MAC address, present address, or "factory default"> | <unit number, update rate, or blank> | <file name, only for a device not in the library> |

## 3. Signals

Every input the program reads and every output it drives, one row each.
"Point" is the channel as the device labels it (`DI-04`, `DO-00`) or its
address (`di:4`, `coil:0`, `ir:24:u32`). A signal that has no channel yet
takes `sim` in the Device column, so the machine can be built and tried
before it is wired. An analog signal also gives its raw range (what the
channel reports: `4-20 mA`, `0-10 V`, `0-27648`) and its scaled range (what
that means: `0-10`, in the Unit column's unit). A reading outside the raw
range is a fault. Both cells stay blank for every other signal.

| Name | In/Out | Type | Device | Point | Raw range | Scaled range | Unit | Safe value | Wired to | TRUE means / what the number is |
|---|---|---|---|---|---|---|---|---|---|---|
| `start_pb` | in | bool | `io1` | DI-00 | | | | | Green push button, normally open | Operator is pressing Start |
| `part_present` | in | bool | `io1` | DI-04 | | | | | Photo eye at the clamp | A part is in the fixture |
| `parts_counted` | in | int | `io1` | ir:24:u32 | | | parts | | Counter on DI-04 | Parts seen since power-up |
| `clamp_pressure` | in | real | `sim` | | 4-20 mA | 0-10 | bar | | Pressure transmitter on the clamp supply | Air pressure at the clamp |
| `clamp` | out | bool | `io1` | DO-00 | | | | false | Clamp valve, spring return | Clamp closes |
| `<name>` | <in or out> | <bool, int or real> | `<device ID or sim>` | <channel or address> | <analog only: what the channel reports> | <analog only: what that range means> | <engineering unit> | <outputs only: value when the program stops or loses the device> | <sensor or actuator, make and model if it matters, NO or NC> | <plain words> |

## 4. Operator controls and modes

| Mode | Chosen by | What runs | What is held off |
|---|---|---|---|
| Automatic | `mode_sel` at Auto, then `start_pb` | The full cycle, repeating | Jog |
| Manual | `mode_sel` at Manual | One actuator at a time while its button is held | The automatic cycle |
| `<mode>` | <signal and position> | <what is allowed> | <what is not> |

Lamps, stack light and horn: <which output shows which condition, steady or flashing>

## 5. Sequence

One heading for each station or independent part of the machine. Write a
station either way: as a table of states, or as numbered steps in plain
words. Steps are turned into states and shown back to you for approval
before they are used.

As a table, a state is left only by the condition in its row. The time
limit is how long the state may last before it counts as a fault
(section 7).

### `<station_name>`

| No. | State | Outputs on | Leaves when | Time limit |
|---|---|---|---|---|
| 0 | Idle | none | `start_pb` and `part_present` | none |
| 1 | Clamping | `clamp` | `clamp_closed` | 2 s |
| 2 | <state> | <outputs> | <condition> | <time or none> |

### `<another_station>`

1. When `start_pb` is pressed and `part_present` is on, close the clamp.
2. If `clamp_closed` does not come on within 2 s, that is the fault "Clamp did not close".
3. <what happens next, naming the signals, with a time where time matters>

## 6. Interlocks

Conditions that hold in every mode and every state.

| This must never happen | Unless | What the program does instead |
|---|---|---|
| `clamp` opens | `spindle_stopped` | Keeps the clamp closed and raises "Clamp held" |
| <output or action> | <condition> | <reaction> |

### Safety circuit

The safety relay or safety controller performs the safety function without
the program. The program reads the contacts listed here and reacts to
them. It does not perform the safety function. (This paragraph is part of
every spec and stays as it is.)

| Contact | Signal | TRUE means | What the program does when it is FALSE |
|---|---|---|---|
| Emergency stop relay | `estop_ok` | The emergency stop circuit is healthy | Drops every output to its safe value and waits for `reset_pb` |
| <relay, guard switch or light curtain output> | `<signal from section 3>` | <plain words> | <reaction> |

## 7. Faults

| Fault | Detected by | Reaction | Cleared by |
|---|---|---|---|
| Clamp did not close | State 1 past its time limit | Stop the cycle, open the clamp, red lamp | `reset_pb` with no part present |
| <name the operator sees> | <signal, time limit or comparison> | <what stops, what stays on, what is shown> | <reset, automatic, or power cycle> |

## 8. Settings

Times, limits and counts that the sequence refers to by name.

| Name | Value | Unit | Who may change it |
|---|---|---|---|
| `clamp_timeout` | 2 | s | Engineer |
| `<name>` | <value> | <unit> | <operator, engineer, or fixed> |

## 9. Start-up, stop and power loss

- Power-up: <the state the machine starts in, and what the operator must do before it moves>
- Normal stop: <stop at once, or finish the part in progress>
- Emergency stop released: <what must be reset, and in what order>
- Power lost in the middle of a cycle: <what is assumed about a part left in the machine>

## 10. Counts and records

| What | Counted or measured from | Reset |
|---|---|---|
| Good parts | State 4 completed | Per shift |
| <what> | <signal or state> | <never, per shift, by the operator> |

## 11. Acceptance tests

One line each, written so that it can be shown true or false on the
simulated machine. Each is turned into a test, shown to you for approval,
and run after every change. A line that cannot be tested comes back as a
question.

1. With a part present, pressing Start closes the clamp within 2 s.
2. If the clamp does not close within 2 s, the cycle stops and the red lamp is on.
3. <given, action, expected result, with a time where time matters>

## 12. Out of scope and open questions

- Out of scope: <what this program is not responsible for>
- <a question that has to be answered before the machine can run>
