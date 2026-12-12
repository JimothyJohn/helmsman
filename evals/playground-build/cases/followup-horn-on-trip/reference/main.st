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
  horn : BOOL;
END_VAR
VAR
  t : TON;
  p : TP;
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
p(IN := fault, PT := T#2s);
horn := p.Q;
END_PROGRAM
