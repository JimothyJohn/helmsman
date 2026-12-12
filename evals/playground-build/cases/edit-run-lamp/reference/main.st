PROGRAM main
VAR_INPUT
  start : BOOL;
  stop : BOOL;
END_VAR
VAR_OUTPUT
  motor : BOOL;
  run_lamp : BOOL;
END_VAR
motor := (start OR motor) AND NOT stop;
run_lamp := motor;
END_PROGRAM
