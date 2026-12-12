(* A start 1 s after a stop is ignored; a start 6 s after it works. *)
PROGRAM test_hidden_short_cycle
VAR_INPUT
  motor : BOOL;
END_VAR
VAR_OUTPUT
  start : BOOL;
  stop : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  first_start : ASSERT;
  blocked_after_1s : ASSERT;
  allowed_after_6s : ASSERT;
END_VAR
n := n + 1;
start := (n >= 600 AND n <= 605) OR (n >= 800 AND n <= 805) OR (n >= 1300 AND n <= 1305);
stop := n >= 700 AND n <= 705;
IF n = 630 THEN
  first_start(COND := motor);
END_IF;
IF n = 830 THEN
  blocked_after_1s(COND := NOT motor);
END_IF;
IF n = 1330 THEN
  allowed_after_6s(COND := motor);
  done := TRUE;
END_IF;
END_PROGRAM
