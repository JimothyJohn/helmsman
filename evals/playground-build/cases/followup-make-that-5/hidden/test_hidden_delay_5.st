(* The motor is still off 4 s after start and on at 6 s. *)
PROGRAM test_hidden_delay_5
VAR_INPUT
  motor : BOOL;
END_VAR
VAR_OUTPUT
  start : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  off_at_4s : ASSERT;
  on_at_6s : ASSERT;
END_VAR
n := n + 1;
start := n >= 10 AND n <= 15;
IF n = 420 THEN
  off_at_4s(COND := NOT motor);
END_IF;
IF n = 620 THEN
  on_at_6s(COND := motor);
  done := TRUE;
END_IF;
END_PROGRAM
