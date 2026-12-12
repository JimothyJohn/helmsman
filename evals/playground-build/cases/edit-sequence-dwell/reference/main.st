PROGRAM main
VAR_INPUT
  start : BOOL;
END_VAR
VAR_OUTPUT
  clamp : BOOL;
  drill : BOOL;
  eject : BOOL;
END_VAR
VAR
  step : INT;
  t : TON;
END_VAR
CASE step OF
  0:
    IF start THEN
      step := 1;
    END_IF;
  1:
    t(IN := TRUE, PT := T#1s);
    IF t.Q THEN
      t(IN := FALSE, PT := T#1s);
      step := 2;
    END_IF;
  2:
    t(IN := TRUE, PT := T#2s);
    IF t.Q THEN
      t(IN := FALSE, PT := T#2s);
      step := 3;
    END_IF;
  3:
    t(IN := TRUE, PT := T#1s);
    IF t.Q THEN
      t(IN := FALSE, PT := T#1s);
      step := 4;
    END_IF;
  4:
    t(IN := TRUE, PT := T#1s);
    IF t.Q THEN
      t(IN := FALSE, PT := T#1s);
      step := 0;
    END_IF;
END_CASE;
clamp := step = 1 OR step = 2 OR step = 3;
drill := step = 2;
eject := step = 4;
END_PROGRAM
