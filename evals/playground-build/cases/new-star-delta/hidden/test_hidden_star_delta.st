(* Star for 3 s, then delta, never both, all off after stop. *)
PROGRAM test_hidden_star_delta
VAR_INPUT
  main_k : BOOL;
  star_k : BOOL;
  delta_k : BOOL;
END_VAR
VAR_OUTPUT
  start : BOOL;
  stop : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  never_both : ASSERT;
  star_first : ASSERT;
  delta_after : ASSERT;
  all_off : ASSERT;
END_VAR
n := n + 1;
start := n >= 10 AND n <= 15;
stop := n >= 500 AND n <= 505;
never_both(COND := NOT (star_k AND delta_k));
IF n = 110 THEN
  star_first(COND := main_k AND star_k AND NOT delta_k);
END_IF;
IF n = 420 THEN
  delta_after(COND := main_k AND delta_k AND NOT star_k);
END_IF;
IF n = 530 THEN
  all_off(COND := NOT main_k AND NOT star_k AND NOT delta_k);
  done := TRUE;
END_IF;
END_PROGRAM
