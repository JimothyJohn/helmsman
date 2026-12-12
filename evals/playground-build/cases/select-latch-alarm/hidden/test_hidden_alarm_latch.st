(* The alarm stays on after the level drops and clears with ack. *)
PROGRAM test_hidden_alarm_latch
VAR_INPUT
  alarm : BOOL;
END_VAR
VAR_OUTPUT
  level_high : BOOL;
  ack : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  latched : ASSERT;
  cleared : ASSERT;
END_VAR
n := n + 1;
level_high := n >= 10 AND n <= 30;
ack := n >= 80 AND n <= 85;
IF n = 60 THEN
  latched(COND := alarm);
END_IF;
IF n = 110 THEN
  cleared(COND := NOT alarm);
  done := TRUE;
END_IF;
END_PROGRAM
