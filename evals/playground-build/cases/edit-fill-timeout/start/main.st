PROGRAM main
VAR_INPUT
  low_sw : BOOL;
  high_sw : BOOL;
END_VAR
VAR_OUTPUT
  fill_valve : BOOL;
END_VAR
(* low_sw and high_sw are TRUE while the level is above them *)
fill_valve := (NOT low_sw OR fill_valve) AND NOT high_sw;
END_PROGRAM
