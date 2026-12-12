# Playground build eval

Measures the playground's instruction-to-program route: `claude::SYSTEM`
on `claude-sonnet-5-5` (crates/helmsman-canvas/src/claude.rs), checked by
`verify::check`. It exists to judge edits to that prompt.

**State (2026-12-12): cases, runner and a first baseline exist.** Nick
approved the cases and the grading on 2026-12-12 ("I trust you, just go").
The cases are still all synthesized; real instructions are owed (board
card `playground-eval-real-instructions`).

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

## Grading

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

## The runner

crates/helmsman-canvas/src/playground_eval_tests.rs, a test module inside
the canvas crate (which has no library to call from outside). It drives
the page's own instruction loop, so the prompt, the model and the request
come from `claude.rs` and an edit to `claude::SYSTEM` is what it measures.
Its header documents the environment variables.

```
ANTHROPIC_API_KEY=... HELMSMAN_EVAL_REPS=3 \
  cargo test -p helmsman-canvas --locked playground_eval -- --ignored --nocapture
node <claude-api skill>/shared/evals/report/build-report-lite.mjs .claude/hillclimb/playground-build/
```

The live test is ignored because it spends tokens (about $1.60 for 49
cases three times on 2026-12-12, 14 minutes of model time). The same
module's offline tests run in the suite: every reference answer must
score 1 on every measure, every empty answer 0. A rerun skips the
(case, repetition) pairs already in `results.jsonl`; a prompt edit goes
to its own variant with `HELMSMAN_EVAL_VARIANT=v1`.

Rows are in `.claude/hillclimb/playground-build/<variant>/results.jsonl`
(committed). Transcripts (`traces/`) and `report.html` are ignored by
git: rebuild the report with the command above.

## Baseline (2026-12-12, claude-sonnet-5-5, 49 cases x 3)

| Metric | Score |
|---|---|
| `correct` (first answer) | 127 / 147 (86%) |
| `correct_after_retries` | 147 / 147 |
| `page_green` | 127 / 147 |
| `hidden_pass` | 141 / 147 |
| `kind_right` | 146 / 147 |

No error rows, no truncated answer. The page never accepted a program
the hidden tests refuse (`page_green` 1 with `hidden_pass` 0: none).
Every first-answer miss is the page refusing the answer and the retry
fixing it: its linter (a timer inside a CASE or IF, an output written in
two places), a scenario of the model's own that fails or does not
distinguish the change, or two code blocks. Four cases miss all three
times (edit-sequence-dwell, followup-horn-on-trip, followup-undo-jog,
new-star-delta) and 39 never miss, so the headline moves on about ten
cases. Whether new-star-delta and followup-undo-jog are model misses or
artefacts of the case and the runner is not yet known (board card
`playground-eval-references-lint`).

## How big a difference it can see

A pass rate over n cases and R repetitions is good to about
1/sqrt(n x R): 49 cases once is +/- 14 points, three times +/- 8, six
times +/- 6. An edit like "drop one sentence from the prompt" is unlikely
to move the headline by 8 points, so plan on three repetitions and expect
to add cases.

## Open

- Real instructions from use, above all ones the page got wrong.
- Five reference answers are refused by the page's linter as written;
  the offline oracle adds the page's own lint pragma to them (board card
  `playground-eval-references-lint`).
- The runner has no harness-integrity gate (a hash of the runner that
  must be re-approved when it changes); add one before an unattended
  hillclimb loop uses it.
