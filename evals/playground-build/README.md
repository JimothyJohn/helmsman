# Playground build eval

Measures the playground's instruction-to-program route: `claude::SYSTEM`
on `claude-sonnet-5-5` (crates/helmsman-canvas/src/claude.rs), checked by
`verify::check`. It exists to judge edits to that prompt.

**State (2026-12-12): cases written and checked offline. Not yet signed
off, no runner, nothing has been sent to a model.** The three decisions
that are Nick's are at the end.

## What is here

- `cases/<id>/`: one case each, 49 in all.
  - `case.json`: the instruction, tags, the scope (new project, the whole
    file, or selected lines), earlier instructions, and what kind of
    answer is right (`code`, `rename`, `no_code`, `question`, `any`).
  - `start/`: the project as the engineer has it (`main.st`, and any
    requirement tests it already holds). Absent for a new project.
  - `hidden/`: requirement tests the model never sees. They decide
    whether the answer does what was asked.
  - `reference/main.st`: one answer that passes them.
- `CASES.md`: every case in full, to read. `check.py --cases-md` rewrites it.
- `check.py`: the offline check below.

## Where the cases came from

All 49 were written by Claude from the prompt, the dialect and common
controls tasks, with no real instruction to anchor on (Nick, 2026-12-11:
"do your own, skip mine and we'll do it later"). That is the weakest
source there is: expect the set to be easier and tidier than what people
type. Real instructions, and above all ones the page got wrong, should
replace or join these before the number is leaned on.

| Group (first tag) | Cases | What it covers |
|---|---|---|
| new | 11 | A program from nothing; 2 are vague on purpose and have no hidden test |
| edit | 18 | A change to a working file: timers, faults, interlocks, sequences, one prompt-injection comment |
| fix | 4 | A file that does not compile |
| followup | 4 | "faster", "make that 5": the instruction leans on an earlier one |
| selection | 2 | Only the selected lines may change |
| tests | 3 | The project already has requirement tests; one of them is contradicted |
| unchanged | 2 | A tidy that must not change behaviour |
| no-code | 5 | A rename, a colour, an unrelated question, a missing fact |

A new-project case has to name its inputs and outputs, or a hidden test
has nothing to hold on to; real first instructions are often vaguer.

## The offline check

```
cargo build --locked -p helmsman-plc
python3 -I evals/playground-build/check.py
```

It runs `helmsman-plc test` on throwaway copies under `target/eval-check/`
and holds each case to: the reference passes the hidden tests; the
untouched starting file fails them (or passes, where behaviour must stay
the same); the starting project's own tests are green; a `fix` case does
not build as it starts. All 49 hold as of this commit. Stdlib Python, the
same as scripts/canvas-smoke.py.

Also tried by hand, not kept as tests: three wrong answers (a jog that
latches, an e-stop that restarts by itself, a blinker at half speed) each
turned a hidden test red, and two right answers written differently from
the reference stayed green.

## Proposed grading (not approved)

The page's own verdict is not enough alone: it scores an answer on
scenarios the model wrote, so a weak scenario passes a wrong program.
Each attempt is therefore scored on separate yes/no measures:

| Metric | 1 when |
|---|---|
| `correct` (headline) | The first answer is of the expected kind and, for code, the page accepts it and every hidden test passes on the file it lands |
| `correct_after_retries` | The same, after the page's own retries (up to 2), as the engineer meets it |
| `page_green` | `verify::check` is green on the first answer: the format, the scope, the whole file, it compiles, its own scenarios pass and one was red before |
| `hidden_pass` | The hidden tests pass on the landed file, whatever the page said |
| `kind_right` | Code where code is expected; no code plus the `Offer: rename old new` line for a rename; no code for the rest |

`page_green` without `hidden_pass` is the case this eval exists for: the
model's scenarios passed a program that does not do what was asked.
Recorded beside them: output tokens, attempts used, stop reason, latency.

Left out, with the reason:
- A model judge of the Why sentence or of code style. Nothing here needs
  judgment yet, and a judge adds cost and its own noise.
- Whether a no-code answer's sentence is a good one. `kind_right` only
  checks that no code came back.
- The 8-block / 30-line size hold and the unnamed-output warning: they
  are warnings to the engineer, not right or wrong.

## Proposed runner (not built)

In Rust, inside the canvas crate's test build, the way the agent ladder
is: it calls `scope`, `claude::user_message`, `claude::request_turn`,
`verify::check` and `verify::next` as the page does, and sends the
request with helmsman-agent's HTTPS client, which the canvas already has
as a native dev-dependency. No new dependency and no copy of the request.
It is a `*_tests.rs` file, so it is the tester's to write. Results go to
`.claude/hillclimb/playground-build/baseline/` in the shape
`/claude-api hillclimb` reads.

## How big a difference it can see

A pass rate over n cases and R repetitions is good to about
1/sqrt(n x R): 49 cases once is +/- 14 points, three times +/- 8, six
times +/- 6. An edit like "drop one sentence from the prompt" is unlikely
to move the headline by 8 points, so plan on three repetitions and expect
to add cases.

## Nick's decisions

1. **The inputs.** Read `CASES.md`. Are these what the page sees? What is
   missing, what does not matter?
2. **The grading.** The table above: would you score an answer differently?
3. **The first paid run.** After the runner exists: a pilot of 5 cases
   once, to read real token counts, then the size and cost of a full
   pass from those numbers. Nothing is sent before that yes.
