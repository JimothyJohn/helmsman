(* Opening estop drops the motor and it stays off until start is pressed again. *)
PROGRAM test_hidden_estop
VAR_INPUT
  motor : BOOL;
END_VAR
VAR_OUTPUT
  start : BOOL;
  stop : BOOL;
  estop : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  runs_with_estop_closed : ASSERT;
  drops_on_estop : ASSERT;
  no_restart : ASSERT;
  restarts_on_start : ASSERT;
END_VAR
n := n + 1;
estop := NOT (n >= 100 AND n < 150);
start := (n >= 10 AND n <= 15) OR (n >= 220 AND n <= 225);
stop := FALSE;
IF n = 40 THEN
  runs_with_estop_closed(COND := motor);
END_IF;
IF n = 130 THEN
  drops_on_estop(COND := NOT motor);
END_IF;
IF n = 200 THEN
  no_restart(COND := NOT motor);
END_IF;
IF n = 250 THEN
  restarts_on_start(COND := motor);
  done := TRUE;
END_IF;
END_PROGRAM
