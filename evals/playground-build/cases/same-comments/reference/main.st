PROGRAM main
VAR_INPUT
  start : BOOL;
  stop : BOOL;
END_VAR
VAR_OUTPUT
  motor : BOOL;
END_VAR
(* start latches the motor, stop drops it *)
motor := (start OR motor) AND NOT stop;
END_PROGRAM
