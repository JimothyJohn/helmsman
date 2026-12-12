(* The horn sounds when the motor trips and is quiet again 2 s later while the fault stays. *)
PROGRAM test_hidden_horn_on_trip
VAR_INPUT
  fault : BOOL;
  horn : BOOL;
END_VAR
VAR_OUTPUT
  start : BOOL;
  running_fb : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  quiet_before : ASSERT;
  sounds_on_trip : ASSERT;
  quiet_after_2s : ASSERT;
END_VAR
n := n + 1;
running_fb := FALSE;
start := n >= 10 AND n <= 15;
IF n = 100 THEN
  quiet_before(COND := NOT horn);
END_IF;
IF n = 300 THEN
  sounds_on_trip(COND := horn AND fault);
END_IF;
IF n = 520 THEN
  quiet_after_2s(COND := NOT horn AND fault);
  done := TRUE;
END_IF;
END_PROGRAM
