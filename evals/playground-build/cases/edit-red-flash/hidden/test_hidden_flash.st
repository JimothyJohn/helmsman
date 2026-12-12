(* Red flashes about four times in 4 s during a fault, is off without one, and green is unchanged. *)
PROGRAM test_hidden_flash
VAR_INPUT
  red : BOOL;
  green : BOOL;
END_VAR
VAR_OUTPUT
  fault : BOOL;
  running : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  on_time : ASSERT;
  green_off_in_fault : ASSERT;
  green_back : ASSERT;
  flash_count : ASSERT;
  off_when_fault_off : ASSERT;
  on_scans : INT;
  rises : INT;
  was : BOOL;
END_VAR
n := n + 1;
fault := n >= 5 AND n < 600;
IF n >= 20 AND n < 420 AND red THEN
  on_scans := on_scans + 1;
END_IF;
IF n >= 20 AND n < 420 AND red AND NOT was THEN
  rises := rises + 1;
END_IF;
was := red;
IF n = 430 THEN
  on_time(COND := on_scans >= 150 AND on_scans <= 250);
  flash_count(COND := rises >= 3 AND rises <= 5);
END_IF;
IF n = 630 THEN
  off_when_fault_off(COND := NOT red);
  done := TRUE;
END_IF;
running := TRUE;
IF n = 300 THEN
  green_off_in_fault(COND := NOT green);
END_IF;
IF n = 625 THEN
  green_back(COND := green);
END_IF;
END_PROGRAM
