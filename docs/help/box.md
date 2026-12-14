# On a box

There is no downloadable release yet. Until there is, the playground is the
way to try Helmsman; this page describes what a box does once one is running.

A box is a controller on the machine's network. It serves this app
itself: open its address in a browser and the Editor shows what it is
running, with the real inputs and outputs.

## Signing in

A box shows nothing until you sign in: the page asks for it the moment it
opens, and any account or role can watch. Editing, saving, deploying and
forcing need an engineer's sign in: **Sign in** in the header, or
<kbd>Alt</kbd> <kbd>F8</kbd>; <kbd>Ctrl</kbd> <kbd>F8</kbd> signs out. A fresh box with
no accounts yet takes a role and its PIN; once an account exists, only
accounts sign in. A session ends when you sign out, when it has been idle
a while, or when it is a day old. Once you are signed in the panel
closes, and the header shows who is signed in with the role's mark: a
hard hat for an operator, a wrench and a screwdriver for an engineer.

## Deploying

Deploy on a box goes through its **approval policy**: a change the policy
calls small lands at once; a larger one, a logic change, is held as a
proposal until an approver signs it off, with a replay in the simulation
to look at first. The header's yellow **waiting** badge counts the
proposals waiting and opens the Proposals screen that lists them.
Nothing runs on the box that was not approved under
the policy, and every change is in the box's audit log.

The first install of a box seeds a project but runs nothing: an engineer
deploys the first program.

## Forcing

Signed in as an engineer, an input's block on the diagram is a control
as in the simulation, but a click **forces** the input: the box holds
the value you set over what the channel reads. A forced input is marked
FORCED in the warning colour on its block and in the I/O panel, a banner
lists every force with a release for each and for all, and forces end
when you sign out or deploy. Forcing is for commissioning and
troubleshooting; the audit log records each one.

From the keyboard: pick the input's block and press <kbd>Alt</kbd>
<kbd>Shift</kbd> <kbd>F</kbd> to force it (a BOOL flips, a number's
field opens for the value), and <kbd>Alt</kbd> <kbd>Shift</kbd>
<kbd>U</kbd> releases every force. Both are in the Edit menu.

## The trend

The trend opens with the box's own history of each pinned signal,
the last ten minutes, then streams. The window opens on 30 s and widens
to the whole ten minutes. Drag a lane's name up or down to change the
order of the lanes, and click one to pick that signal's colour. Pins and their order are yours while you are signed
in and come back on any screen; the box keeps them across a restart
(the history starts over).

## Lost the box

If the box stops answering, the state in the header says so and the last
diagram stays up; the page keeps trying. "Simulate in this browser"
offers to run the program in the page instead. A page that never reached
a box at its address goes to the simulation by itself and says so.

## A device goes away

When the box loses a device (unplugged, powered off, off the network),
every program that reads one of its inputs is **held**: it stops
scanning and its outputs go to their safe values until the device is
back. A program can handle the loss itself instead: for an input
`temp_c`, declare a BOOL input `temp_c_ok`. It needs no signal in the I/O
map; it reads TRUE while `temp_c` has a value and FALSE while its device
is lost, and the program keeps running with `temp_c` at its last value.
Every input the program reads from that device needs its own `_ok` for
the program to run on. The simulation does the same (see Simulation,
Devices), so the handling can be tested before it reaches the box.

## A Skipper's map

On a page opened with a Skipper's address (`?box=http://192.168.3.55:8080`),
**Edit map…** in the Edit menu opens the map in a window. Change it there, then press
**Check devices**: the Skipper asks every device in the map from its own
network port and the window lists each one as answered, with how long it
took, or not answered, with the reason. Nothing is written to a device.

**Download** appears only when every device answered a check of exactly the
text in the window. Change a single character and it goes until you check
again. Pressing it sends the map to the Skipper, which saves it and
restarts; this page reads the new map when the Skipper is back. The
program comes back stopped: press Run when the machine is ready. Checking
and downloading need the Skipper's token in the sign-in panel. A Skipper
that does not ask its devices says so in the window and takes its map from
its own page.

## Your work survives a reload

This browser keeps what you had in front of you: the project and file
you had open, every edit you had not saved yet, what you had typed into
the Describe and Requirements boxes, whether you were on the Monitor, and
the name in the sign-in form (never a password or PIN). Reload the page,
or come back after the box restarts, and it is all where you left it; a
note says when unsaved edits came back. If someone saved the same file
since, saving your edits asks which version to keep instead of
overwriting theirs. Edits still need an engineer signed in to be saved.

## The Monitor

The **Monitor** (the Editor | Monitor toggle, or View › Monitor) is the
watch-only screen for a phone, a tablet or a wall display. It answers
one question first: is everything OK, and if not, why. A card at the top
says **All good**, **Needs attention**, **Problem** or **No data**, with
a line of words and the counts the page knows (programs running, devices
connected, how old the data is), and lists what is wrong, each with what
to check under it: a program stopped on a fault, a device that does not
answer or has not reported yet, a device the controller is restarting
for its new configuration, a signal set by hand, a scan that ran late,
or a controller the page cannot reach (grey, never green, because old
data is not a good sign). While the page has no current data, a line
saying so stays at the top of the page, also when you scroll or tap into
an instance. Under the card are four small cards, Programs, Devices,
Signals and Scan, each with a lamp and a word; hover one for the detail.
Then the device picker (**Watch more signals**), a tile of each
program's outputs, green ON, red OFF, with a tap into each block instance
(the crumbs above go back up to **All programs**; beside other programs
an instance's tile names its program), and last the list of devices. The
header names each program with a lamp and its state: green running, red
faulted, yellow held, grey stopped (and grey whatever it was while the
data is stale); hover it for a fault's text or who stopped it. A phone
opens on the Monitor. The Log and the Trend are along the bottom, the
Editor's own panel. An engineer can turn on **Scan detail** to see each
program's scan period and counts, how long its scan takes, how late each
scan starts (jitter) and its overruns, under the Scan card and in its
tooltip; they are hidden otherwise. An overrun in the last minute shows
for everyone, as "ran late" on the Scan card and in the list of what
needs attention.

Signed in as an engineer, the Monitor's header also has **Stop** and
**Restart** for the program on the box: the one shown, or every program
from the top level. Stop is always sent, on every press, to every
program shown, also one the list shows as stopped, and a second press never
becomes a Run. The page says a program stopped only when the machine's own reply or a later
read says so; the header then says STOPPED, with who stopped it in its
tooltip, and the program stops scanning. Stop is no emergency stop and
says nothing about what the outputs are: if the machine must stop now, use its own stop.
If a Stop fails or is not confirmed, a red alarm names the program and
why, on the Editor and the Monitor, and stays until a read shows it stopped; the page reads
the list again about once a second meanwhile, and sends nothing
again by itself. Run and Restart stay off for every program until then. A
program that a deploy took off the list keeps its own line in the alarm,
"is no longer on the list", with a **Checked at the machine** button on
that line alone: press it once you have looked at the machine, and the
line goes. If the alarm says the session ended (a 401), sign in again
from Sign in, top right; the Stop is still not confirmed. On a Skipper's
page, enter its token there instead. Without its token, a Skipper takes
a Stop from this page only when the page is on its list of "Pages that
may control this Skipper without sign-in", set on the Skipper's own page;
from any other page it refuses the Stop and says so. At least two
seconds after the last Stop, once the program is confirmed stopped, the button reads
**Run**: a new press starts it again where it left off. Restart starts it again from its initial values. A deploy
leaves a stopped program stopped; a box that restarts starts everything.
A Skipper is the other way round: whatever restarts it (a power cut, a
saved map or setting, a crash), its program comes back stopped, and only
Run, Restart or a deploy starts it. Its outputs are set to zero once its
devices are reachable again; until then they keep what they last had, and
a drive that is already moving needs its own stop.
The box records each one in its audit log, and anyone not signed in as
an engineer sees neither button. The Editor has the same two buttons
over the diagram, for every program the box runs. On a box no key
stops a program (Ctrl Enter stays the simulation's), so a stray key
never stops a machine.

A deploy keeps every variable's value where its name and type are the
same. A box that restarts (a reboot, a power cut) keeps only the
variables declared in a `VAR RETAIN` block, such as a part counter or a
recipe step. The box saves them at most once a second when they change,
so a power cut loses at most the last second. A planned stop (the
service manager, Ctrl-C) writes them all first and loses nothing. At
start the box says in its log which values it restored and which start fresh because their
type changed. `NON_RETAIN` and plain `VAR` variables start from their
initial values, and Restart resets RETAIN variables too. RETAIN inside
a function block is not kept yet: the check warns and the program still
runs (declare the instance RETAIN in the program instead). More than
65,536 RETAIN values in one program is refused.

![The Monitor: the verdict, the summary cards, the device picker, a tile of its outputs, and the Log and Trend below.](img/monitor.png)

## HTTPS

A box serves HTTPS with a certificate it made at first boot; the browser
asks once. The certificate's fingerprint is printed at the box's startup
and shown in Help › About, so you can compare the two. From the box's own
host, plain HTTP still works for scripts.
