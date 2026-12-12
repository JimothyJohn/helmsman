PROGRAM main
VAR_INPUT
  running : BOOL;
  fault : BOOL;
END_VAR
VAR_OUTPUT
  green : BOOL;
  red : BOOL;
END_VAR
VAR
  t : TON;
END_VAR
green := running AND NOT fault;
t(IN := NOT t.Q, PT := T#1s);
red := fault AND t.ET < T#500ms;
END_PROGRAM
