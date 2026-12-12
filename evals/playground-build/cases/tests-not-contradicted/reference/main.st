PROGRAM main
VAR_INPUT
  enable : BOOL;
END_VAR
VAR_OUTPUT
  lamp : BOOL;
END_VAR
VAR
  t : TON;
END_VAR
t(IN := enable AND NOT t.Q, PT := T#500ms);
IF NOT enable THEN
  lamp := FALSE;
ELSIF t.Q THEN
  lamp := NOT lamp;
END_IF;
END_PROGRAM
