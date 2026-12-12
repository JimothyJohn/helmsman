PROGRAM main
VAR_INPUT
  raw : BOOL;
END_VAR
VAR_OUTPUT
  clean : BOOL;
END_VAR
VAR
  on_t : TON;
  off_t : TON;
END_VAR
on_t(IN := raw, PT := T#50ms);
off_t(IN := NOT raw, PT := T#50ms);
IF on_t.Q THEN
  clean := TRUE;
END_IF;
IF off_t.Q THEN
  clean := FALSE;
END_IF;
END_PROGRAM
