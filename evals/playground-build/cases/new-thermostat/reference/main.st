PROGRAM main
VAR_INPUT
  temp : REAL;
  setpoint : REAL := 50.0;
END_VAR
VAR_OUTPUT
  heat : BOOL;
END_VAR
IF temp < setpoint - 2.0 THEN
  heat := TRUE;
ELSIF temp > setpoint + 2.0 THEN
  heat := FALSE;
END_IF;
END_PROGRAM
