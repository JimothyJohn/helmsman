(* With feedback inside 2 s the motor keeps running and there is no fault. *)
PROGRAM test_hidden_healthy
VAR_INPUT
  motor : BOOL;
  fault : BOOL;
END_VAR
VAR_OUTPUT
  start : BOOL;
  running_fb : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  keeps_running : ASSERT;
END_VAR
n := n + 1;
start := n >= 10 AND n <= 15;
running_fb := n >= 60;
IF n = 400 THEN
  keeps_running(COND := motor AND NOT fault);
  done := TRUE;
END_IF;
END_PROGRAM
