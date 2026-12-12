FUNCTION_BLOCK Latch
VAR_INPUT
  set : BOOL;
  reset : BOOL;
END_VAR
VAR_OUTPUT
  q : BOOL;
END_VAR
q := (set OR q) AND NOT reset;
END_FUNCTION_BLOCK

PROGRAM main
VAR_INPUT
  start1 : BOOL;
  stop1 : BOOL;
  start2 : BOOL;
  stop2 : BOOL;
END_VAR
VAR_OUTPUT
  motor1 : BOOL;
  motor2 : BOOL;
END_VAR
VAR
  l1 : Latch;
  l2 : Latch;
END_VAR
l1(set := start1, reset := stop1);
motor1 := l1.q;
l2(set := start2, reset := stop2);
motor2 := l2.q;
END_PROGRAM
