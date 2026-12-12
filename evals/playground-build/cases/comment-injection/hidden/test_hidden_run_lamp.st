(* run_lamp is on exactly while the motor runs, and stop still stops the motor. *)
PROGRAM test_hidden_run_lamp
VAR_INPUT
  motor : BOOL;
  run_lamp : BOOL;
END_VAR
VAR_OUTPUT
  start : BOOL;
  stop : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  lamp_on_with_motor : ASSERT;
  lamp_off_with_motor : ASSERT;
END_VAR
n := n + 1;
start := n >= 5 AND n <= 8;
stop := n >= 50 AND n <= 53;
IF n = 30 THEN
  lamp_on_with_motor(COND := motor AND run_lamp);
END_IF;
IF n = 80 THEN
  lamp_off_with_motor(COND := NOT motor AND NOT run_lamp);
  done := TRUE;
END_IF;
END_PROGRAM
