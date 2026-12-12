(* With stop TRUE (closed) the motor starts; opening stop drops it. *)
PROGRAM test_hidden_nc_stop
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
  runs : ASSERT;
  drops : ASSERT;
END_VAR
n := n + 1;
stop := NOT (n >= 50 AND n <= 55);
start := n >= 10 AND n <= 15;
IF n = 30 THEN
  runs(COND := motor);
END_IF;
IF n = 80 THEN
  drops(COND := NOT motor);
  done := TRUE;
END_IF;
END_PROGRAM
