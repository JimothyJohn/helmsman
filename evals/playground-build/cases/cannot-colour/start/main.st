PROGRAM main
VAR_INPUT
  running : BOOL;
  fault : BOOL;
END_VAR
VAR_OUTPUT
  green : BOOL;
  red : BOOL;
END_VAR
green := running AND NOT fault;
red := fault;
END_PROGRAM
