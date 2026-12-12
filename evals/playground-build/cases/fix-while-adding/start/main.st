PROGRAM main
VAR_INPUT
  start : BOOL;
  stop : BOOL;
END_VAR
VAR_OUTPUT
  motor : BOOL;
END_VAR
VAR
  t : TONN;
END_VAR
motor := (start OR motor) AND NOT stop;
t(IN := motor, PT := T#1s);
END_PROGRAM
