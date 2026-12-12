PROGRAM main
VAR_INPUT
  enable : BOOL;
  ramp : INT;
END_VAR
VAR_OUTPUT
  speed : INT;
END_VAR
IF enable THEN
  speed := REAL_TO_INT(INT_TO_REAL(ramp) * 1.5);
ELSE
  speed := 0;
END_IF;
END_PROGRAM
