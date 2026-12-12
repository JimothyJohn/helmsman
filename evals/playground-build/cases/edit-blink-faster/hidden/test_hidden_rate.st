(* The lamp flashes about eight times in 4 s, on half the time. *)
PROGRAM test_hidden_rate
VAR_INPUT
  lamp : BOOL;
END_VAR
VAR_OUTPUT
  done : BOOL;
END_VAR
VAR
  n : INT;
  on_time : ASSERT;
  flash_count : ASSERT;
  on_scans : INT;
  rises : INT;
  was : BOOL;
END_VAR
n := n + 1;
IF n >= 20 AND n < 420 AND lamp THEN
  on_scans := on_scans + 1;
END_IF;
IF n >= 20 AND n < 420 AND lamp AND NOT was THEN
  rises := rises + 1;
END_IF;
was := lamp;
IF n = 430 THEN
  on_time(COND := on_scans >= 150 AND on_scans <= 250);
  flash_count(COND := rises >= 7 AND rises <= 9);
  done := TRUE;
END_IF;
END_PROGRAM
