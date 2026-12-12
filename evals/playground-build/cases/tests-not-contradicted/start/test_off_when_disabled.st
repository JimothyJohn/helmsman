(* The lamp is off while enable is off. *)
PROGRAM test_off_when_disabled
VAR_INPUT
  lamp : BOOL;
END_VAR
VAR_OUTPUT
  enable : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  stays_off : ASSERT;
END_VAR
n := n + 1;
enable := FALSE;
IF n = 150 THEN
  stays_off(COND := NOT lamp);
  done := TRUE;
END_IF;
END_PROGRAM
