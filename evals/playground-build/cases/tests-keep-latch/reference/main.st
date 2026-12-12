PROGRAM main
VAR_INPUT
  start : BOOL;
  stop : BOOL;
END_VAR
VAR_OUTPUT
  motor : BOOL;
  idle_lamp : BOOL;
END_VAR
motor := (start OR motor) AND NOT stop;
idle_lamp := NOT motor;
END_PROGRAM
