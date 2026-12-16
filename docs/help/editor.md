# The Editor

The Editor is the screen you program in. It is the same on a box and in
the simulation; what differs is where the program runs.

## The header

One row along the top.

- The **Helmsman mark and name**, on the left, open this site.
- The **menu** (three lines) holds File, Edit, View and Help, each
  opening beside it. Every item that has a key shows it. File holds
  Save, Deploy, Upload and Download. Edit holds Undo and Redo for the
  Structured Text, Go to definition and Cross references. View switches
  between the Editor and the Monitor, shows or hides each pane, and has
  Light mode (dark is the default; the browser remembers your choice).
  Help opens these pages, the keyboard table, and About Helmsman (the
  version and build).
- On a box, **the link**: whether the page is connected to the box. The
  simulation's state and clock sit beside the run glyphs over the
  diagram.
- On the right: the project's name, a mark when it has unsaved edits, the
  **Editor | Monitor** toggle (the code brackets and a screen; hover
  either for its name), a yellow **waiting** badge when proposals
  wait for an approver (it opens the Proposals screen) and, on a box,
  **Sign in**.

<img src="img/file-menu.png" alt="The File menu open: New project, Copy project, Save, Deploy, Upload and Download, each with its key." width="520">

Anything the page has to say is in the **Log** tab of the bottom
panel. Its first rows are what is true now: a fault, a deploy under way
or refused, a file someone else saved since you opened it (with a
Reload). Under them is the log of what happened. When an error comes in
the tab turns red and pulses for a few seconds, and it stays red until
you have looked at it and the error no longer stands. If the bottom
panel was shut, an error opens it.

The log lists errors to start. The **info** and **warnings** icons at its
top list those too, each with its count, and a click on one leaves it out
again. The answer to an instruction is one short line there; hold the
pointer over it for the whole text. **Copy all** (two sheets) puts the
messages shown on the clipboard, in full, and **Clear** (the bin) empties
the log.

![The same screen in light mode, View › Light mode.](img/editor-light.png)

## The glyphs

A strip of buttons sits over the diagram's top-right corner. In the
simulation it starts with the state (`running`, `paused`, `stopped` or
`faulted`) and the program's clock, then: run or pause (<kbd>Ctrl</kbd>
<kbd>Enter</kbd>), stop (<kbd>Shift</kbd> <kbd>F8</kbd>), step to the
next change (<kbd>F8</kbd>, while paused or stopped), and restart from
initial values. Pause holds every value where it is. Stop ends the run:
the values go back to their initial ones, the outputs go off and the
clock goes to zero. On both: save, upload a file into the project,
download the project as a `.zip`, and **?** for these pages. Hover one
for its name and key.

<img src="img/glyphs.png" alt="The glyph strip: the state and clock, pause, stop, step, restart, then save, upload and download." width="485">

## Names as you type

In the Code tab, once you have typed two letters of a name, a list under
the cursor shows the names of the project that contain them, anywhere in
the name: the variables, the blocks and their types, and the points of
the I/O map. <kbd>Tab</kbd> takes the highlighted one in place of
what you typed (so does a click on a name), <kbd>Up</kbd> and
<kbd>Down</kbd> choose, and <kbd>Esc</kbd> closes the list. <kbd>Enter</kbd>
still starts a new line. The Describe tab does the same. While the list
is closed, Tab indents as usual.

## The diagram

The diagram is the program, drawn from its Structured Text and lit from
the controller as it runs. The code is written in the editor or described in
the Describe tab; on the diagram you read the program, move its blocks and
switch its inputs. What you can do:

- **Read it.** Each block is a variable, a block instance, an operator or
  a function; wires carry values left to right and show them (a BOOL wire
  is bright when TRUE). An IF, CASE or loop is a box around what it
  guards, marked taken or skipped. A block that ran this scan stays lit
  for a moment, so a one-shot reads as a blink.
- **Ask why.** Click an output or any assignment: everything that drives
  its value stays lit and the rest dims. Click empty space to clear.
- **Go to the code.** Click any block and the Structured Text pane scrolls
  to its line. Edit › Go to definition (<kbd>Alt</kbd> <kbd>Shift</kbd>
  <kbd>D</kbd>) jumps to where the picked block's variable is declared;
  Cross references (<kbd>Alt</kbd> <kbd>Shift</kbd> <kbd>X</kbd>) lights
  every read and write of it.
- **Switch an input.** An input's block is a control: a switch flips on
  a click, a push button is on while you hold it, a number takes what you
  type and keeps it when you press <kbd>Enter</kbd> (<kbd>Esc</kbd> puts
  the old value back). In the simulation these are the virtual inputs;
  on a box they are forces (see [On a box](box.html)).
- **Go into a block.** A function block instance with a diagram of its
  own is drawn as a stack of cards with a double chevron in its header.
  Double-click it to see that diagram; <kbd>Alt</kbd> <kbd>↑</kbd> or the breadcrumbs come back
  up. From the keyboard, pick the instance and press <kbd>Alt</kbd>
  <kbd>]</kbd> to go in and <kbd>Alt</kbd> <kbd>[</kbd> to come out (the
  instance stays picked, so <kbd>Alt</kbd> <kbd>]</kbd> goes back in).
  With the simulation stopped, each also steps one scan, so you watch
  the instance work as you move through the levels.
- **See the step.** A CASE on one variable, a sequence of states, is drawn
  as one block with a row for each state. The row of the state the program
  is in lights up as it runs. Click a row to open the CASE and see what
  that state does; the tab over it draws the states as one block again.
  A double-click on the block opens it the same way.
- **Read an interlock as a table.** A condition written as several ways
  to be true, `(a AND b AND NOT c) OR (d AND e) OR f`, is drawn as one
  block with a row for each way and a cell for each signal in it. A
  filled dot on a cell means the row needs the signal on, a ring means it
  needs it off. The row that holds lights up. When the output is off,
  the cells that keep each row from holding turn red: that row is waiting
  for exactly those signals. Hover a cell to see what its row needs and
  what the signal is now. A double-click opens the block into its gates,
  and the tab over it draws them as one block again.
- **Rename and set values.** Right-click a block that reads or writes a
  variable and choose **Rename…** to give it a new name: the program, the
  wiring and the requirement tests all take it, and the files it changes
  are listed before you confirm. Right-click a constant or a timer's
  preset (the `10` in `count > 10`, the `T#5s` of a timer) and choose
  **Set value…** to write a new one in its place. A double-click on the
  block asks the same question; on an input's block it opens Simulate this
  input, so an input is renamed from its menu. The I/O rows have
  **Rename…** too. Each change is saved as one revision, shows in the
  Describe tab with Undo, and is in History. The logic itself is changed
  in the code or by describing it.
- **Arrange.** Drag a block, or an IF by its label, to move it. View ›
  Reset layout goes back; View › Save layout as default keeps your
  arrangement with the project so everyone opens it that way. Zoom with the
  wheel, a two-finger scroll or a pinch, about the pointer, or with the plus
  and minus buttons in the bottom-right corner. Zooming only scales the
  view: the blocks and wires are always drawn as they are. A drag on empty
  space draws a box that selects; move the view
  with the hand button beside the zoom buttons (a drag on empty space then
  moves it), with Space and a drag, the middle button, or the arrow keys
  while the pointer is over the diagram. The diagram never leaves the view, and a
  double-click on empty space fits it again.
- **Jump.** With the pointer over the diagram, <kbd>.</kbd> goes to the
  next function block call, IF, CASE or loop and <kbd>,</kbd> to the
  previous one. The view zooms in to frame it with its inputs and picks
  it, so a long program is a few key presses from one end to the other.
  The keys follow the program's order and carry on round from the last
  to the first. After you move the view yourself, the next press starts
  from what is right (<kbd>.</kbd>) or left (<kbd>,</kbd>) of its centre.
- **Find a name.** <kbd>Ctrl</kbd> <kbd>F</kbd> with the pointer over the
  diagram, or the magnifier in its bottom-right corner, opens a box over
  it. Type part of a name of an input, an output, a variable or a block
  instance, in any case. Every place the diagram draws a match is outlined,
  the box says which one you are on ("3 of 7", or "No matches"), and a short
  list under it names each one and what it is. <kbd>Enter</kbd> goes to the
  next match and <kbd>Shift</kbd> <kbd>Enter</kbd> to the previous one, or
  click a row. The view moves to the match and picks it as a click would:
  what drives it and what it feeds stay lit, the rest dims. The <u>ab</u>
  button limits matches to whole names. <kbd>Esc</kbd> closes the box and
  leaves the match selected. With the Code tab's editor in use,
  <kbd>Ctrl</kbd> <kbd>F</kbd> is the code's Find instead.

![The green lamp's assignment picked: it is outlined, what drives it stays lit and the rest dims.](img/diagram-why.png)

Values that would clutter the diagram are left off it: a constant shows
its name alone, a time reads as `T#500ms`. A wire that would cross the
whole diagram is drawn as a pair of tagged stubs naming the signal
instead of a long lead. Fitting the diagram to the view never shrinks it
past the point where its labels read: a big program shows its left part
and you pan.

**Icons.** A block carries a small picture at the left of its header, so
you can tell a timer from a counter at a glance: the standard blocks
have their own (a stopwatch for the timers, tally marks for the
counters, a padlock for the bistables, a rising step for the edge
detectors, ~ for the blink pattern), and a file named `icons.map` in the
project gives any block one character of your own, one rule a line:

```
MOTOR = M        # every block of type MOTOR
conveyor* = >    # every variable or instance whose name starts so
TON = ⏱          # over the built-in one
```

The project's rules win over the built-in pictures. Zoomed out past
where the label is drawn, the icon stands alone at a readable size.

**Lamps.** An output named after a colour (`red`, `lamp_green`, `amber`)
is a lamp of that colour, in the I/O panel's list and on the trend.

**Glyphs.** Every point in the I/O panel and the Devices list carries a
small picture of what it is, read from its name: `start_pb` a push
button, `e_stop` an emergency stop, `mode_sel` a selector switch, a
colour or `lamp` a pilot lamp, `alarm`, `interlock`, `phase` or `step`,
`hmi`, `timer`, `count`, `latch`, `edge` each their own; any other BOOL
input is a switch, any other BOOL output a pilot lamp, a number a gauge.
Hover one to read its name. The pictures are an early set and will be
redrawn.

## The panes

- **The left pane** holds every tab, the **Describe** tab first and showing when
  the page opens, so the diagram keeps the rest of the width. Drag a
  tab's glyph to the right edge of the window to dock it in a pane on the
  right, beside the one on the left (the Code tab and the Describe tab side by
  side, say), and drag it back onto the left pane to return it.
  <kbd>Alt</kbd> <kbd>Shift</kbd> <kbd>5</kbd> sends the tab the left pane shows to the
  right and shows the next one on the left; <kbd>Alt</kbd> <kbd>Shift</kbd> <kbd>3</kbd>
  shows or hides the right pane once a tab is there. The layout is kept
  in the browser. The tabs: **Describe**, where you type what the open file
  should do and it is updated (see [Describing a change](agent.html)). **Files** (<kbd>Alt</kbd> <kbd>Shift</kbd> <kbd>0</kbd>):
  the project's files, the examples, and the program tree
  under them; a right-click on a file offers Copy, Paste, Duplicate,
  Rename and Delete, and what you copy pastes into any project you open
  next. **Devices** (<kbd>Alt</kbd> <kbd>Shift</kbd> <kbd>4</kbd>): the devices
  the project's `io.map` names, each with its points under it, their live
  values, and whether the link is up. Every input and output not on a
  device yet is under one more entry at the end, **Simulated**; right-click
  one there to assign it to a device's channel. A row shows the device's name; its
  address, protocol and link are in its tooltip and under the pencil
  (**Edit**); the bin deletes it. **Scan for Device** under the list asks
  the network and lists what answered, by vendor and model where the
  device library knows it; a click on one asks only its name and adds it
  (the library's profile when it has one, else a device at that address).
  A device that does not answer is added by a right-click on the blank
  space: **New device…** (name, protocol, address, settings) writes a
  line of the map, and Import device…
  takes the vendor's EDS file, keeps it in the project and fills the form
  in from it. For a device the library does not have, the form's **From
  the vendor's file…** takes an EDS, an IODD or a manual (a PDF up to 2 MB,
  text up to 1 MB) and Helmsman proposes a profile with the channel names
  from it, to check on this tab before anything is saved; it needs an
  engineer or an integrator signed in to a box. On a read-only example, adding copies the project first.
  The form has a field
  for each of the protocol's settings, filled in with the usual values
  and checked against the driver's ranges, with the device's io.map line
  under them. Adding a device adds the device alone. Every channel it
  has is available from then on, and the project lists a channel only
  once you add it. **+ Add I/O** under the device's points opens the list of
  channels the project does not use yet; type part of a name (`DI-0`,
  `out`, `int`) to narrow it, and click a channel to add it. The channel
  gets a signal named after the device and the channel (`rio_di_04`)
  and a variable of that name in the program's `VAR_INPUT` or
  `VAR_OUTPUT`. To wire a variable the program already has, pick it
  under **For** first; the list then shows the channels of its direction
  and type. A device whose channels are not known takes a point by its
  address in the same window. Right-click a point and choose **Remove…**
  to take it out of the project; the program's variable stays and the
  channel returns to the list. A device that holds points the program
  has no variable for offers **Remove unused**, which asks before it
  removes them. The per-device wiring walkthrough is not there for now. **Edit** beside a device opens its name and its address, so a device that moved can be fixed; Save keeps its points
  as they are. **Delete** asks, then takes the device and its inputs
  and outputs out (the program's variables stay). Double-click or
  right-click a wired signal to rename it:
  the io.map line and every use in the program change together, listed
  before you confirm. One map may mix Modbus
  TCP and EtherNet/IP devices. Under that, **Plant states**: the quantities a project's
  plant model keeps for the machine it stands in for (mark a variable
  with `{state unit=m}` on its line), each with the simulation's value
  and the sensor that measures it on the real machine, or the kind of
  sensor that would; right-click one and Add a sensor… writes that
  signal into the map. When that signal is one of the program's inputs,
  in the same unit, the simulation runs the model from it: set it in
  the I/O tab and the plant follows the sensor. **Code** (<kbd>Alt</kbd> <kbd>Shift</kbd> <kbd>1</kbd>): the
  Structured Text editor, headed by the open file's name. Beside the
  name, the magnifier (<kbd>Ctrl</kbd> <kbd>F</kbd>, wherever the
  keyboard is) opens Find over the code; its ⇄ button opens a second row
  to Replace the selected match or Replace all, and the <u>ab</u> button
limits matches to whole words. At the header's right
  end is Deploy, the green button with the arrow. While the code
  compiles the header says nothing about it; when it does not, a red ✖
  with the number of errors stands before Deploy, the first error in its
  tooltip, and a click goes to that line. Before Deploy, once the project
  has more than one version, are the same three buttons as in the
  Describe tab: a left arrow, an **i** and a right arrow. The arrows step
  back and forward through the versions and show each one's code in
  place, read-only, under a bar that says "Version 7, 3 hours ago" and
  has a button back to the file as you left it (the right arrow past the
  newest does the same). Nothing is changed or deployed while an old
  version is shown. The **i** opens that version in a window, and is
  grey while you are looking at the file itself. The code is
  coloured by what each word is: keywords, types, numbers and times,
  comments, the program's inputs and outputs, and addresses. Errors are
  marked on the line as you type; the program running does not change
  until you deploy. A hint is underlined in blue: a variable that is
  never used, one that is set and never read, or a variable assigned to
  itself. Hover its line for what it says. A hint never stops a deploy. An
  arrow in the gutter stands on the first line of every block that
  folds: a program or function block, a VAR section, an IF, a CASE or a
  loop. Click it to fold the block to its first and last lines, with a
  note of how many lines are hidden, and click it again to open it. A
  folded block opens by itself when a line inside it has to be seen: an
  error or a warning, a line you jumped to, the caret moving into it, or
  a search. The word-wrap button beside the file name wraps long
  lines at the pane's width, or, off, keeps each line on one row with a
  scroll bar under the code; the choice is kept with the layout. The key for a tab
  opens the pane on it, or shuts the pane when that tab already shows.
  **I/O**: every input and output with its value and a control for each
  input the diagram does not show. Each output is a card: its name and
  value, and under them what it finally depends on, through every
  statement that sets it: the signals read from outside (driven by), the
  values the program keeps from one scan to the next (kept) and the
  timers and counters it reads. An output nothing sets says so.
  Tap a card and the diagram goes to that output's write with the path
  that sets it lit, framed with room around it and no closer than you
  were; a write inside a closed fold lights the fold and leaves it
  closed. Hover a row to see where its point is,
  on a device or still simulated; right-click it, or the input's or
  output's block in the diagram, for **Assign to device I/O…**, which lists
  the channels of the project's devices with the same direction and type,
  those already added and those still under + Add I/O, and ties the point
  to the one you pick (its line in io.map takes the program's name).
  **Back to simulated I/O** takes the line out again, as Remove does. In
  the Devices tab a point already added offers **Assign to program input…**
  or **output…**; a channel not added yet goes to a variable with the
  picker's For. The change is in io.map; on a box it goes with Save or
  Deploy. **History**: every saved version of
  the open project, newest at the top.
  A double click on any tab hides its pane. The tabs are glyphs; hover one for its name. A hidden pane keeps
  its tabs down the strip at the edge, and a click on one opens the pane
  on that tab.
- **The trend** (<kbd>Alt</kbd> <kbd>Shift</kbd> <kbd>2</kbd>) runs along the whole
  bottom of the window, under both side panes: the signals you pin, each
  drawn as a pulse that sweeps from left to right.
- **Log** is the bottom panel's other tab, beside the trend: what
  needs saying now, then the last two hundred things the page had to say,
  with the error count beside the tab. The tab stays red while an error
  is unread. Tick or untick info, warnings and errors to list or leave out
  each.

<img src="img/files-pane.png" alt="The Files tab: the project's files, the examples, and the program tree." width="360">

<img src="img/io-tab.png" alt="The I/O tab: every input with its control, every output with its value." width="300">

Each pane remembers whether it was open, per browser.
