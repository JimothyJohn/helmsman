(* Both buttons together run the press; letting one go stops it. *)
PROGRAM test_hidden_together
VAR_INPUT
  press : BOOL;
END_VAR
VAR_OUTPUT
  left_btn : BOOL;
  right_btn : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  runs_with_both : ASSERT;
  drops_with_one : ASSERT;
END_VAR
n := n + 1;
left_btn := n >= 10 AND n < 100;
right_btn := n >= 10 AND n < 160;
IF n = 40 THEN
  runs_with_both(COND := press);
END_IF;
IF n = 130 THEN
  drops_with_one(COND := NOT press);
  done := TRUE;
END_IF;
END_PROGRAM
