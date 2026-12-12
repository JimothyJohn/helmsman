(* The lamp is on half the time, two flashes in 4 s, and off without enable. *)
PROGRAM test_hidden_blink
VAR_INPUT
  lamp : BOOL;
END_VAR
VAR_OUTPUT
  enable : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  on_time : ASSERT;
  flash_count : ASSERT;
  off_when_enable_off : ASSERT;
  on_scans : INT;
  rises : INT;
  was : BOOL;
END_VAR
n := n + 1;
enable := n >= 5 AND n < 600;
IF n >= 20 AND n < 420 AND lamp THEN
  on_scans := on_scans + 1;
END_IF;
IF n >= 20 AND n < 470 AND lamp AND NOT was THEN
  rises := rises + 1;
END_IF;
was := lamp;
IF n = 480 THEN
  on_time(COND := on_scans >= 160 AND on_scans <= 240);
  flash_count(COND := rises >= 2 AND rises <= 2);
END_IF;
IF n = 630 THEN
  off_when_enable_off(COND := NOT lamp);
  done := TRUE;
END_IF;
END_PROGRAM
