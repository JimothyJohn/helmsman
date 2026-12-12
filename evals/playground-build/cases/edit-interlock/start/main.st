PROGRAM main
VAR_INPUT
  fwd_btn : BOOL;
  rev_btn : BOOL;
  stop : BOOL;
END_VAR
VAR_OUTPUT
  fwd : BOOL;
  rev : BOOL;
END_VAR
fwd := (fwd_btn OR fwd) AND NOT stop;
rev := (rev_btn OR rev) AND NOT stop;
END_PROGRAM
