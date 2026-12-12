(* Jog runs the motor only while held; a latched run survives a jog and still stops with stop. *)
PROGRAM test_hidden_jog
VAR_INPUT
  motor : BOOL;
END_VAR
VAR_OUTPUT
  start : BOOL;
  stop : BOOL;
  jog : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  jogs : ASSERT;
  jog_does_not_latch : ASSERT;
  latches_on_start : ASSERT;
  jog_keeps_latch : ASSERT;
  stop_stops : ASSERT;
END_VAR
n := n + 1;
jog := (n >= 10 AND n <= 50) OR (n >= 150 AND n <= 170);
start := n >= 100 AND n <= 105;
stop := n >= 220 AND n <= 225;
IF n = 30 THEN
  jogs(COND := motor);
END_IF;
IF n = 80 THEN
  jog_does_not_latch(COND := NOT motor);
END_IF;
IF n = 130 THEN
  latches_on_start(COND := motor);
END_IF;
IF n = 200 THEN
  jog_keeps_latch(COND := motor);
END_IF;
IF n = 250 THEN
  stop_stops(COND := NOT motor);
  done := TRUE;
END_IF;
END_PROGRAM
