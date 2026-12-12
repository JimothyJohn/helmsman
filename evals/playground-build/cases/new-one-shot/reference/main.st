PROGRAM main
VAR_INPUT
  door : BOOL;
END_VAR
VAR_OUTPUT
  horn : BOOL;
END_VAR
VAR
  p : TP;
END_VAR
p(IN := door, PT := T#2s);
horn := p.Q;
END_PROGRAM
