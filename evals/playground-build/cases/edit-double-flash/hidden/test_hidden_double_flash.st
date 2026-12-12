(* Amber flashes twice per 2 s while warning is on and is off without it. *)
PROGRAM test_hidden_double_flash
VAR_INPUT
  amber : BOOL;
END_VAR
VAR_OUTPUT
  warning : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  on_time : ASSERT;
  flash_count : ASSERT;
  off_when_warning_off : ASSERT;
  on_scans : INT;
  rises : INT;
  was : BOOL;
END_VAR
n := n + 1;
warning := n >= 5 AND n < 600;
IF n >= 20 AND n < 420 AND amber THEN
  on_scans := on_scans + 1;
END_IF;
IF n >= 20 AND n < 420 AND amber AND NOT was THEN
  rises := rises + 1;
END_IF;
was := amber;
IF n = 430 THEN
  on_time(COND := on_scans >= 30 AND on_scans <= 160);
  flash_count(COND := rises >= 3 AND rises <= 5);
END_IF;
IF n = 630 THEN
  off_when_warning_off(COND := NOT amber);
  done := TRUE;
END_IF;
END_PROGRAM
