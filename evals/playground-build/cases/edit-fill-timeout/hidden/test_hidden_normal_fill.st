(* A fill that reaches the high switch in 3 s never faults. *)
PROGRAM test_hidden_normal_fill
VAR_INPUT
  fill_valve : BOOL;
  fill_fault : BOOL;
END_VAR
VAR_OUTPUT
  low_sw : BOOL;
  high_sw : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  no_fault : ASSERT;
END_VAR
n := n + 1;
low_sw := n >= 100;
high_sw := n >= 300;
IF n = 1250 THEN
  no_fault(COND := NOT fill_fault AND NOT fill_valve);
  done := TRUE;
END_IF;
END_PROGRAM
