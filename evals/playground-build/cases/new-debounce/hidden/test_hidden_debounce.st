(* A 20 ms glitch is ignored in both directions; a steady change gets through. *)
PROGRAM test_hidden_debounce
VAR_INPUT
  clean : BOOL;
END_VAR
VAR_OUTPUT
  raw : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  glitch_ignored : ASSERT;
  steady_on : ASSERT;
  dropout_ignored : ASSERT;
  steady_off : ASSERT;
END_VAR
n := n + 1;
raw := (n >= 10 AND n <= 11) OR (n >= 40 AND n < 140 AND NOT (n >= 90 AND n <= 91));
IF n >= 5 AND n <= 37 THEN
  glitch_ignored(COND := NOT clean);
END_IF;
IF n = 65 THEN
  steady_on(COND := clean);
END_IF;
IF n = 100 THEN
  dropout_ignored(COND := clean);
END_IF;
IF n = 165 THEN
  steady_off(COND := NOT clean);
  done := TRUE;
END_IF;
END_PROGRAM
