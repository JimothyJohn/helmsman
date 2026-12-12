PROGRAM main
VAR_INPUT
  raw : INT;
END_VAR
VAR_OUTPUT
  level_pct : REAL;
END_VAR
level_pct := INT_TO_REAL(raw) / 27648.0 * 100.0;
END_PROGRAM
