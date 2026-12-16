# Keyboard

CODESYS's default keys where no browser uses them, and nothing on a key a browser owns (Ctrl D bookmarks the page, Alt 1 is Firefox's first tab, F10 the toolbar), checked against Chrome, Edge, Firefox and Safari. The editor's own conventions stay: Ctrl S, Ctrl Z, Ctrl Shift Z, Ctrl F and Ctrl G, as in every editor on the web. **Ctrl is ⌘ on a Mac.** Every menu item shows its key. Every view has a key of one letter (Help has ?); it works whenever you are not typing in a field, and with no Ctrl, Alt or ⌘ held. Over the diagram, . and , jump along it. Help › Show hotkeys writes each key beside its button.

| key | does | CODESYS command on that key |
|---|---|---|
| Ctrl S | Save | Save Project |
| Ctrl Shift Enter | Deploy |  |
| Ctrl Enter | Run or pause the simulation |  |
| Shift F8 | Stop the simulation: initial values, clock to zero | Stop |
| F8 | Step to the next change (paused or stopped) | Step Into |
| Alt F8 | Sign in (box) | Login |
| Ctrl F8 | Sign out (box) | Logout |
| Ctrl Z | Undo in the Structured Text | Undo |
| Ctrl Shift Z | Redo in the Structured Text |  |
| Ctrl Y (not on a Mac: ⌘Y is the browser's History) | Redo in the Structured Text | Restore |
| Alt Shift D | Go to definition: the picked block's variable, at its VAR line |  |
| Alt Shift X | Cross references: every read and write of it lit |  |
| Shift F9 | Breakpoint on the picked block (simulation): the scan stops before it; F8 runs the rest of the scan, Ctrl Enter goes on to the next stop |  |
| Alt Shift F | Force the picked input: a switch flips, a number's field opens (on a box, an engineer's audited force) |  |
| Alt Shift U | Release every force on the box |  |
| Alt ] | Into the picked block instance's diagram; a stopped simulation steps one scan |  |
| Alt [ | Out to the caller's diagram; a stopped simulation steps one scan |  |
| Ctrl F | Find a name on the diagram, or text in the Structured Text (Enter: next, Esc: close) |  |
| Ctrl G | The next match |  |
| Ctrl Shift G | The previous match |  |
| Alt Shift 0 | The Files tab | Devices |
| Alt Shift 1 | The Code tab (the Structured Text) | POUs |
| Alt Shift 2 | The trend along the bottom | Modules |
| Alt Shift 3 | The right pane, once a tab is docked there | Messages |
| Alt Shift 4 | The Devices tab (the I/O map's devices and points) |  |
| Alt Shift 5 | The left pane's tab to a pane on the right, the next one shown on the left |  |
| E | The Editor screen; on the Editor it flips to the Monitor |  |
| M | The Monitor screen; on the Monitor it flips to the Editor |  |
| P | The box's Proposals screen |  |
| A | The Agent tab, its instruction field ready to type in |  |
| C | The Code tab (the Structured Text) |  |
| I | The I/O tab |  |
| D | The Devices tab (the I/O map's devices and points) |  |
| F | The Files tab |  |
| Shift ? | The Help tab |  |
| L | The Log, the bottom panel's tab beside the Trend |  |
| T | The trend along the bottom |  |
| Z | Fit the diagram: all of it, or the selected blocks centred |  |
| H | The Describe tab's history: the newest instruction and its answer, then Back and Forward |  |
| Space | With the pointer over a side pane: sets the pane's width to fit the widest row you can see, and a second Space puts the width back. Anywhere else: run or stop the program. On a machine it asks first ("Stop the machine?"; Enter or Space answers yes once the question has been up half a second, Esc cancels). Space held while you drag pans the diagram and does not run or stop | |
| Enter | In the simulation, with no menu or dialog open and no field or button selected: stop the program, as the Stop button does (every value back to its initial one, the clock to zero). Enter never starts it. In the Describe tab, an Enter that sends, answers or deploys does only that | |
| Alt ↑ | Up one level in the diagram | |
| . , | The next or the previous function block call, IF, CASE or loop on the diagram, zoomed in and framed (with the pointer over the diagram) | |

Reserved, not built yet: F2 / Shift F2 for the Describe tab.
