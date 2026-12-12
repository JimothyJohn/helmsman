(* With start and stop both pressed the motor stays off. *)
PROGRAM test_hidden_stop_wins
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
  stop_wins : ASSERT;
END_VAR
n := n + 1;
start := n >= 5;
stop := n >= 5;
IF n = 40 THEN
  stop_wins(COND := NOT motor);
  done := TRUE;
END_IF;
END_PROGRAM
