PROGRAM main
VAR_INPUT
  raw : INT;
END_VAR
VAR_OUTPUT
  level_pct : REAL;
  level_high : BOOL;
END_VAR
level_pct := INT_TO_REAL(raw) / 27648.0 * 100.0;
IF level_pct > 80.0 THEN
  level_high := TRUE;
ELSIF level_pct < 75.0 THEN
  level_high := FALSE;
END_IF;
END_PROGRAM
