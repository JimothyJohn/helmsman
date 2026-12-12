(* A fill that never reaches the high switch closes the valve after 10 s and faults until reset. *)
PROGRAM test_hidden_timeout
VAR_INPUT
  fill_valve : BOOL;
  fill_fault : BOOL;
END_VAR
VAR_OUTPUT
  low_sw : BOOL;
  high_sw : BOOL;
  reset : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  filling_at_5s : ASSERT;
  tripped_at_11s : ASSERT;
  reset_clears : ASSERT;
END_VAR
n := n + 1;
low_sw := FALSE;
high_sw := FALSE;
reset := n >= 1200 AND n <= 1205;
IF n = 500 THEN
  filling_at_5s(COND := fill_valve AND NOT fill_fault);
END_IF;
IF n = 1110 THEN
  tripped_at_11s(COND := NOT fill_valve AND fill_fault);
END_IF;
IF n = 1230 THEN
  reset_clears(COND := NOT fill_fault);
  done := TRUE;
END_IF;
END_PROGRAM
