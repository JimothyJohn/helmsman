PROGRAM main
VAR_INPUT
  level : INT;
END_VAR
VAR_OUTPUT
  low_alarm : BOOL;
  high_alarm : BOOL;
END_VAR
IF level < 20 THEN
  low_alarm := TRUE;
ELSE
  low_alarm := FALSE;
END_IF;
IF level > 80 THEN
  high_alarm := TRUE;
ELSE
  high_alarm := FALSE;
END_IF;
END_PROGRAM
