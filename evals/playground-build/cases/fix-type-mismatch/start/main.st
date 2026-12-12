PROGRAM main
VAR_INPUT
  enable : BOOL;
  ramp : INT;
END_VAR
VAR_OUTPUT
  speed : INT;
END_VAR
IF enable THEN
  speed := ramp * 1.5;
ELSE
  speed := 0;
END_IF;
END_PROGRAM
