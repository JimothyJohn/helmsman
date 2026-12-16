PROGRAM main
VAR_INPUT
  low_sw : BOOL;
  high_sw : BOOL;
  reset : BOOL;
END_VAR
VAR_OUTPUT
  fill_valve : BOOL;
  fill_fault : BOOL;
END_VAR
VAR
  t : TON;
END_VAR
(* low_sw and high_sw are TRUE while the level is above them *)
IF reset THEN
  fill_fault := FALSE;
END_IF;
fill_valve := (NOT low_sw OR fill_valve) AND NOT high_sw AND NOT fill_fault;
t(IN := fill_valve, PT := T#10s);
IF t.Q THEN
  fill_fault := TRUE;
  fill_valve := FALSE;
END_IF;
END_PROGRAM
