(* With stop FALSE (open circuit) start does nothing. *)
PROGRAM test_hidden_broken_wire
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
  no_start : ASSERT;
END_VAR
n := n + 1;
stop := FALSE;
start := n >= 10 AND n <= 40;
IF n = 30 THEN
  no_start(COND := NOT motor);
  done := TRUE;
END_IF;
END_PROGRAM
