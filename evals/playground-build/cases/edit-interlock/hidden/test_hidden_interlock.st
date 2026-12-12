(* The direction already running wins; the other starts only after stop. *)
PROGRAM test_hidden_interlock
VAR_INPUT
  fwd : BOOL;
  rev : BOOL;
END_VAR
VAR_OUTPUT
  fwd_btn : BOOL;
  rev_btn : BOOL;
  stop : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  never_both : ASSERT;
  fwd_runs : ASSERT;
  rev_blocked : ASSERT;
  stopped : ASSERT;
  rev_runs : ASSERT;
  fwd_blocked : ASSERT;
END_VAR
n := n + 1;
fwd_btn := (n >= 10 AND n <= 15) OR (n >= 200 AND n <= 205);
rev_btn := (n >= 50 AND n <= 55) OR (n >= 150 AND n <= 155);
stop := n >= 100 AND n <= 105;
never_both(COND := NOT (fwd AND rev));
IF n = 30 THEN
  fwd_runs(COND := fwd);
END_IF;
IF n = 80 THEN
  rev_blocked(COND := fwd AND NOT rev);
END_IF;
IF n = 130 THEN
  stopped(COND := NOT fwd AND NOT rev);
END_IF;
IF n = 180 THEN
  rev_runs(COND := rev AND NOT fwd);
END_IF;
IF n = 230 THEN
  fwd_blocked(COND := rev AND NOT fwd);
  done := TRUE;
END_IF;
END_PROGRAM
