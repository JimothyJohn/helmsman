(* A tap on start brings the motor on 3 s later; stop drops it. *)
PROGRAM test_hidden_delay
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
  off_at_1s : ASSERT;
  on_at_4s : ASSERT;
  off_after_stop : ASSERT;
END_VAR
n := n + 1;
start := n >= 10 AND n <= 15;
stop := n >= 450 AND n <= 455;
IF n = 110 THEN
  off_at_1s(COND := NOT motor);
END_IF;
IF n = 420 THEN
  on_at_4s(COND := motor);
END_IF;
IF n = 480 THEN
  off_after_stop(COND := NOT motor);
  done := TRUE;
END_IF;
END_PROGRAM
