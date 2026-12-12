(* With estop open, start does nothing. *)
PROGRAM test_hidden_estop_open
VAR_INPUT
  motor : BOOL;
END_VAR
VAR_OUTPUT
  start : BOOL;
  estop : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  no_start : ASSERT;
END_VAR
n := n + 1;
estop := FALSE;
start := n >= 10 AND n <= 40;
IF n = 30 THEN
  no_start(COND := NOT motor);
  done := TRUE;
END_IF;
END_PROGRAM
