(* The motor latches on with start and drops with stop. *)
PROGRAM test_start_then_stop
VAR_INPUT
  motor : BOOL;
END_VAR
VAR_OUTPUT
  start : BOOL;
  stop : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  runs_after_start : ASSERT;
  stops_after_stop : ASSERT;
END_VAR
n := n + 1;
start := n >= 5 AND n <= 8;
stop := n >= 50 AND n <= 53;
IF n = 30 THEN
  runs_after_start(COND := motor);
END_IF;
IF n = 80 THEN
  stops_after_stop(COND := NOT motor);
  done := TRUE;
END_IF;
END_PROGRAM
