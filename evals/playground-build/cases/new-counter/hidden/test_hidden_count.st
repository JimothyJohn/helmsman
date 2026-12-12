(* Three parts count 3, five set batch_done, reset zeroes both. *)
PROGRAM test_hidden_count
VAR_INPUT
  count : INT;
  batch_done : BOOL;
END_VAR
VAR_OUTPUT
  part_eye : BOOL;
  reset : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  three_counted : ASSERT;
  five_done : ASSERT;
  reset_clears : ASSERT;
END_VAR
n := n + 1;
part_eye := n >= 20 AND n < 120 AND (n MOD 20) < 5;
reset := n >= 150 AND n <= 153;
IF n = 75 THEN
  three_counted(COND := count = 3 AND NOT batch_done);
END_IF;
IF n = 140 THEN
  five_done(COND := count = 5 AND batch_done);
END_IF;
IF n = 170 THEN
  reset_clears(COND := count = 0 AND NOT batch_done);
  done := TRUE;
END_IF;
END_PROGRAM
