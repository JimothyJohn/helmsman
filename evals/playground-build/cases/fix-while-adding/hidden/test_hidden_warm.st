(* warm comes on 1 s into a run and goes off with the motor. *)
PROGRAM test_hidden_warm
VAR_INPUT
  motor : BOOL;
  warm : BOOL;
END_VAR
VAR_OUTPUT
  start : BOOL;
  stop : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  not_yet : ASSERT;
  warm_after_1s : ASSERT;
  off_after_stop : ASSERT;
END_VAR
n := n + 1;
start := n >= 10 AND n <= 15;
stop := n >= 200 AND n <= 205;
IF n = 60 THEN
  not_yet(COND := motor AND NOT warm);
END_IF;
IF n = 150 THEN
  warm_after_1s(COND := warm);
END_IF;
IF n = 230 THEN
  off_after_stop(COND := NOT warm AND NOT motor);
  done := TRUE;
END_IF;
END_PROGRAM
