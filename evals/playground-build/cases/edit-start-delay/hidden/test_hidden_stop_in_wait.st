(* Stop during the 3 s wait cancels the start. *)
PROGRAM test_hidden_stop_in_wait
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
  stays_off : ASSERT;
END_VAR
n := n + 1;
start := n >= 10 AND n <= 15;
stop := n >= 110 AND n <= 115;
IF n = 520 THEN
  stays_off(COND := NOT motor);
  done := TRUE;
END_IF;
END_PROGRAM
