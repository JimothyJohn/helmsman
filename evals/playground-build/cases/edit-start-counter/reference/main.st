PROGRAM main
VAR_INPUT
  start : BOOL;
  stop : BOOL;
END_VAR
VAR_OUTPUT
  motor : BOOL;
  starts : INT;
END_VAR
VAR
  r : R_TRIG;
END_VAR
motor := (start OR motor) AND NOT stop;
r(CLK := motor);
IF r.Q THEN
  starts := starts + 1;
END_IF;
END_PROGRAM
