PROGRAM main
VAR_OUTPUT
  lamp : BOOL;
END_VAR
VAR
  t : TON;
END_VAR
t(IN := NOT t.Q, PT := T#250ms);
IF t.Q THEN
  lamp := NOT lamp;
END_IF;
END_PROGRAM
