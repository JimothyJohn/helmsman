PROGRAM main
VAR_INPUT
  start : BOOL;
  stop : BOOL;
END_VAR
VAR_OUTPUT
  motor : BOOL;
  warm : BOOL;
END_VAR
VAR
  t : TON;
END_VAR
motor := (start OR motor) AND NOT stop;
t(IN := motor, PT := T#1s);
warm := t.Q;
END_PROGRAM
