PROGRAM main
VAR_INPUT
  start : BOOL;
  stop : BOOL;
END_VAR
VAR_OUTPUT
  motor : BOOL;
  lamp : BOOL;
END_VAR
motor := (start OR motor) AND NOT stop;
lamp := motor;
END_PROGRAM
