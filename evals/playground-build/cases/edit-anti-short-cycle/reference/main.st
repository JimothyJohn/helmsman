PROGRAM main
VAR_INPUT
  start : BOOL;
  stop : BOOL;
END_VAR
VAR_OUTPUT
  motor : BOOL;
END_VAR
VAR
  f : F_TRIG;
  lock : TP;
END_VAR
f(CLK := motor);
lock(IN := f.Q, PT := T#5s);
motor := ((start AND NOT lock.Q) OR motor) AND NOT stop;
END_PROGRAM
