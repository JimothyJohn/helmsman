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
motor1 := (start1 OR motor1) AND NOT stop1;
motor2 := (start2 OR motor2) AND NOT stop2;
END_PROGRAM
