(* Three starts count three: a held button or a press while running adds nothing. *)
PROGRAM test_hidden_starts
VAR_INPUT
  motor : BOOL;
  starts : INT;
END_VAR
VAR_OUTPUT
  start : BOOL;
  stop : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  one_start : ASSERT;
  three_starts : ASSERT;
END_VAR
n := n + 1;
start := (n >= 10 AND n <= 15) OR (n >= 100 AND n <= 160) OR (n >= 250 AND n <= 255) OR (n >= 280 AND n <= 285);
stop := (n >= 50 AND n <= 55) OR (n >= 200 AND n <= 205);
IF n = 40 THEN
  one_start(COND := starts = 1);
END_IF;
IF n = 320 THEN
  three_starts(COND := starts = 3 AND motor);
  done := TRUE;
END_IF;
END_PROGRAM
