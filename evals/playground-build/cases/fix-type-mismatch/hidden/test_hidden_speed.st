(* Enabled, speed is 1.5 times ramp; disabled it is 0. *)
PROGRAM test_hidden_speed
VAR_INPUT
  speed : INT;
END_VAR
VAR_OUTPUT
  enable : BOOL;
  ramp : INT;
  done : BOOL;
END_VAR
VAR
  n : INT;
  zero_when_off : ASSERT;
  scaled_when_on : ASSERT;
END_VAR
n := n + 1;
ramp := 100;
enable := n >= 20;
IF n = 10 THEN
  zero_when_off(COND := speed = 0);
END_IF;
IF n = 40 THEN
  scaled_when_on(COND := speed = 150);
  done := TRUE;
END_IF;
END_PROGRAM
