PROGRAM main
VAR_INPUT
  start : BOOL;
  stop : BOOL;
  running_fb : BOOL;
  reset : BOOL;
END_VAR
VAR_OUTPUT
  motor : BOOL;
  fault : BOOL;
END_VAR
VAR
  t : TON;
END_VAR
IF reset THEN
  fault := FALSE;
END_IF;
motor := (start OR motor) AND NOT stop AND NOT fault;
t(IN := motor AND NOT running_fb, PT := T#2s);
IF t.Q THEN
  fault := TRUE;
  motor := FALSE;
END_IF;
END_PROGRAM
