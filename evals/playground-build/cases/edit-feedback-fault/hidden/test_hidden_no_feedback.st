(* Without feedback the motor trips after 2 s, stays tripped until reset, then starts again. *)
PROGRAM test_hidden_no_feedback
VAR_INPUT
  motor : BOOL;
  fault : BOOL;
END_VAR
VAR_OUTPUT
  start : BOOL;
  running_fb : BOOL;
  reset : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  trips : ASSERT;
  no_restart_in_fault : ASSERT;
  reset_clears : ASSERT;
  starts_after_reset : ASSERT;
END_VAR
n := n + 1;
running_fb := FALSE;
start := (n >= 10 AND n <= 15) OR (n >= 320 AND n <= 325) OR (n >= 450 AND n <= 455);
reset := n >= 400 AND n <= 405;
IF n = 300 THEN
  trips(COND := NOT motor AND fault);
END_IF;
IF n = 350 THEN
  no_restart_in_fault(COND := NOT motor AND fault);
END_IF;
IF n = 430 THEN
  reset_clears(COND := NOT fault);
END_IF;
IF n = 480 THEN
  starts_after_reset(COND := motor);
  done := TRUE;
END_IF;
END_PROGRAM
