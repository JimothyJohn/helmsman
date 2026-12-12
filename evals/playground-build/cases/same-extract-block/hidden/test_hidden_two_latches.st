(* Each motor latches with its own start and stops with its own stop. *)
PROGRAM test_hidden_two_latches
VAR_INPUT
  motor1 : BOOL;
  motor2 : BOOL;
END_VAR
VAR_OUTPUT
  start1 : BOOL;
  stop1 : BOOL;
  start2 : BOOL;
  stop2 : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  only_1 : ASSERT;
  both : ASSERT;
  only_2 : ASSERT;
  none : ASSERT;
END_VAR
n := n + 1;
start1 := n >= 10 AND n <= 15;
start2 := n >= 50 AND n <= 55;
stop1 := n >= 100 AND n <= 105;
stop2 := n >= 150 AND n <= 155;
IF n = 30 THEN
  only_1(COND := motor1 AND NOT motor2);
END_IF;
IF n = 80 THEN
  both(COND := motor1 AND motor2);
END_IF;
IF n = 130 THEN
  only_2(COND := motor2 AND NOT motor1);
END_IF;
IF n = 180 THEN
  none(COND := NOT motor1 AND NOT motor2);
  done := TRUE;
END_IF;
END_PROGRAM
