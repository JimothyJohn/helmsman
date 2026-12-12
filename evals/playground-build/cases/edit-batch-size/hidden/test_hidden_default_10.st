(* Left alone, the batch is still ten parts. *)
PROGRAM test_hidden_default_10
VAR_INPUT
  batch_done : BOOL;
END_VAR
VAR_OUTPUT
  part_eye : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  not_done_at_nine : ASSERT;
  done_at_ten : ASSERT;
END_VAR
n := n + 1;
part_eye := n >= 20 AND n < 220 AND (n MOD 20) < 5;
IF n = 195 THEN
  not_done_at_nine(COND := NOT batch_done);
END_IF;
IF n = 240 THEN
  done_at_ten(COND := batch_done);
  done := TRUE;
END_IF;
END_PROGRAM
