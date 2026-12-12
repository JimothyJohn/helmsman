(* Red, green, yellow in turn for 5, 5 and 2 s, one lamp at a time. *)
PROGRAM test_hidden_cycle
VAR_INPUT
  red : BOOL;
  yellow : BOOL;
  green : BOOL;
END_VAR
VAR_OUTPUT
  done : BOOL;
END_VAR
VAR
  n : INT;
  one_at_a_time : ASSERT;
  red_first : ASSERT;
  then_green : ASSERT;
  then_yellow : ASSERT;
  red_again : ASSERT;
END_VAR
n := n + 1;
IF n >= 5 THEN
  one_at_a_time(COND := (red AND NOT yellow AND NOT green) OR (NOT red AND yellow AND NOT green) OR (NOT red AND NOT yellow AND green));
END_IF;
IF n = 250 THEN
  red_first(COND := red);
END_IF;
IF n = 750 THEN
  then_green(COND := green);
END_IF;
IF n = 1100 THEN
  then_yellow(COND := yellow);
END_IF;
IF n = 1450 THEN
  red_again(COND := red);
  done := TRUE;
END_IF;
END_PROGRAM
