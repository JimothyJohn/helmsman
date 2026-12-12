PROGRAM main
VAR_INPUT
  start : BOOL;
  stop : BOOL;
  estop : BOOL;
END_VAR
VAR_OUTPUT
  motor : BOOL;
END_VAR
motor := (start OR motor) AND NOT stop AND estop;
END_PROGRAM
