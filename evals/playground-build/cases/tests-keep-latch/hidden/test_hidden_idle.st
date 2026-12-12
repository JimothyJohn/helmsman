(* idle_lamp is on while the motor is stopped and off while it runs. *)
PROGRAM test_hidden_idle
VAR_INPUT
  motor : BOOL;
  idle_lamp : BOOL;
END_VAR
VAR_OUTPUT
  start : BOOL;
  stop : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  idle_at_rest : ASSERT;
  off_when_running : ASSERT;
  idle_again : ASSERT;
END_VAR
n := n + 1;
start := n >= 20 AND n <= 25;
stop := n >= 60 AND n <= 65;
IF n = 10 THEN
  idle_at_rest(COND := idle_lamp AND NOT motor);
END_IF;
IF n = 40 THEN
  off_when_running(COND := motor AND NOT idle_lamp);
END_IF;
IF n = 90 THEN
  idle_again(COND := idle_lamp AND NOT motor);
  done := TRUE;
END_IF;
END_PROGRAM
