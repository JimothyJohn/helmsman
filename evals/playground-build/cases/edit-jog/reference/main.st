PROGRAM main
VAR_INPUT
  start : BOOL;
  stop : BOOL;
  jog : BOOL;
END_VAR
VAR_OUTPUT
  motor : BOOL;
END_VAR
VAR
  run : BOOL;
END_VAR
run := (start OR run) AND NOT stop;
motor := run OR jog;
END_PROGRAM
