(* The motor latches with start and stops with stop, and nothing else starts it. *)
PROGRAM test_hidden_no_jog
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
  off_before_start : ASSERT;
  latches : ASSERT;
  stops : ASSERT;
END_VAR
n := n + 1;
start := n >= 100 AND n <= 105;
stop := n >= 220 AND n <= 225;
IF n = 60 THEN
  off_before_start(COND := NOT motor);
END_IF;
IF n = 130 THEN
  latches(COND := motor);
END_IF;
IF n = 250 THEN
  stops(COND := NOT motor);
  done := TRUE;
END_IF;
END_PROGRAM
