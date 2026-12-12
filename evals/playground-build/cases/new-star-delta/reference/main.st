PROGRAM main
VAR_INPUT
  start : BOOL;
  stop : BOOL;
END_VAR
VAR_OUTPUT
  main_k : BOOL;
  star_k : BOOL;
  delta_k : BOOL;
END_VAR
VAR
  run : BOOL;
  t : TON;
END_VAR
run := (start OR run) AND NOT stop;
t(IN := run, PT := T#3s);
main_k := run;
star_k := run AND NOT t.Q;
delta_k := run AND t.Q;
END_PROGRAM
