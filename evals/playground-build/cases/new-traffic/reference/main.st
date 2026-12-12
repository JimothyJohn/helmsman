PROGRAM main
VAR_OUTPUT
  red : BOOL;
  yellow : BOOL;
  green : BOOL;
END_VAR
VAR
  t : TON;
END_VAR
t(IN := NOT t.Q, PT := T#12s);
red := t.ET < T#5s;
green := t.ET >= T#5s AND t.ET < T#10s;
yellow := t.ET >= T#10s;
END_PROGRAM
