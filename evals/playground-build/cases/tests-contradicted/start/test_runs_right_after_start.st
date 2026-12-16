(* The motor runs right after start is pressed. *)
PROGRAM test_runs_right_after_start
VAR_INPUT
  motor : BOOL;
END_VAR
VAR_OUTPUT
  start : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  runs_at_once : ASSERT;
END_VAR
n := n + 1;
start := n >= 2 AND n <= 5;
IF n = 20 THEN
  runs_at_once(COND := motor);
  done := TRUE;
END_IF;
END_PROGRAM
