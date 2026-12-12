PROGRAM main
VAR_INPUT
  demand : BOOL;
END_VAR
VAR_OUTPUT
  pump1 : BOOL;
  pump2 : BOOL;
END_VAR
VAR
  use2 : BOOL;
  f : F_TRIG;
END_VAR
pump1 := demand AND NOT use2;
pump2 := demand AND use2;
f(CLK := demand);
IF f.Q THEN
  use2 := NOT use2;
END_IF;
END_PROGRAM
