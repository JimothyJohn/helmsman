(* The alarm sets above 80 %, holds at 78 % and clears at 72 %. *)
PROGRAM test_hidden_high
VAR_INPUT
  level_high : BOOL;
END_VAR
VAR_OUTPUT
  raw : INT;
  done : BOOL;
END_VAR
VAR
  n : INT;
  off_at_36 : ASSERT;
  on_at_85 : ASSERT;
  holds_at_78 : ASSERT;
  clears_at_72 : ASSERT;
  stays_off_at_78 : ASSERT;
END_VAR
n := n + 1;
IF n < 20 THEN
  raw := 10000;
ELSIF n < 40 THEN
  raw := 23500;
ELSIF n < 60 THEN
  raw := 21500;
ELSIF n < 80 THEN
  raw := 20000;
ELSE
  raw := 21500;
END_IF;
IF n = 15 THEN
  off_at_36(COND := NOT level_high);
END_IF;
IF n = 35 THEN
  on_at_85(COND := level_high);
END_IF;
IF n = 55 THEN
  holds_at_78(COND := level_high);
END_IF;
IF n = 75 THEN
  clears_at_72(COND := NOT level_high);
END_IF;
IF n = 95 THEN
  stays_off_at_78(COND := NOT level_high);
  done := TRUE;
END_IF;
END_PROGRAM
