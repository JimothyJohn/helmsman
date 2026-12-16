(* Low alarm under 20, high alarm over 80, neither in between. *)
PROGRAM test_hidden_alarms
VAR_INPUT
  low_alarm : BOOL;
  high_alarm : BOOL;
END_VAR
VAR_OUTPUT
  level : INT;
  done : BOOL;
END_VAR
VAR
  n : INT;
  low : ASSERT;
  neither : ASSERT;
  high : ASSERT;
END_VAR
n := n + 1;
IF n < 20 THEN
  level := 10;
ELSIF n < 40 THEN
  level := 50;
ELSE
  level := 90;
END_IF;
IF n = 15 THEN
  low(COND := low_alarm AND NOT high_alarm);
END_IF;
IF n = 35 THEN
  neither(COND := NOT low_alarm AND NOT high_alarm);
END_IF;
IF n = 55 THEN
  high(COND := high_alarm AND NOT low_alarm);
  done := TRUE;
END_IF;
END_PROGRAM
