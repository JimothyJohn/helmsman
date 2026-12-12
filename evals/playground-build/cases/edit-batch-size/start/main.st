PROGRAM main
VAR_INPUT
  part_eye : BOOL;
  reset : BOOL;
END_VAR
VAR_OUTPUT
  count : INT;
  batch_done : BOOL;
END_VAR
VAR
  c : CTU;
END_VAR
c(CU := part_eye, R := reset, PV := 10);
count := c.CV;
batch_done := c.Q;
END_PROGRAM
