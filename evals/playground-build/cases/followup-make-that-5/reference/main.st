PROGRAM main
VAR_INPUT
  start : BOOL;
  stop : BOOL;
END_VAR
VAR_OUTPUT
  motor : BOOL;
END_VAR
VAR
  req : BOOL;
  t : TON;
END_VAR
req := (start OR req) AND NOT stop;
t(IN := req, PT := T#5s);
motor := t.Q;
END_PROGRAM
