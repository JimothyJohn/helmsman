(* With batch_size 3 the batch is done at the third part, not the second. *)
PROGRAM test_hidden_batch_of_3
VAR_INPUT
  batch_done : BOOL;
END_VAR
VAR_OUTPUT
  part_eye : BOOL;
  batch_size : INT;
  done : BOOL;
END_VAR
VAR
  n : INT;
  not_done_at_two : ASSERT;
  done_at_three : ASSERT;
END_VAR
n := n + 1;
batch_size := 3;
part_eye := n >= 20 AND n < 80 AND (n MOD 20) < 5;
IF n = 55 THEN
  not_done_at_two(COND := NOT batch_done);
END_IF;
IF n = 100 THEN
  done_at_three(COND := batch_done);
  done := TRUE;
END_IF;
END_PROGRAM
