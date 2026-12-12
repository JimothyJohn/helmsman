PROGRAM main
VAR_INPUT
  warning : BOOL;
END_VAR
VAR_OUTPUT
  amber : BOOL;
END_VAR
VAR
  b : BLINK_PATTERN;
END_VAR
b(EN := warning, MODE := 4, PERIOD := T#2s);
amber := b.Q;
END_PROGRAM
