PROGRAM main
VAR_INPUT
  level_high : BOOL;
  ack : BOOL;
  demand : BOOL;
END_VAR
VAR_OUTPUT
  pump : BOOL;
  alarm : BOOL;
END_VAR
(* pump *)
pump := demand AND NOT level_high;
(* alarm *)
alarm := (level_high OR alarm) AND NOT ack;
END_PROGRAM
