(* Clamp 1 s, drill 2 s, clamp alone 1 s, eject 1 s, then everything off. *)
PROGRAM test_hidden_dwell
VAR_INPUT
  clamp : BOOL;
  drill : BOOL;
  eject : BOOL;
END_VAR
VAR_OUTPUT
  start : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  clamps : ASSERT;
  drills : ASSERT;
  dwells : ASSERT;
  ejects : ASSERT;
  ends : ASSERT;
END_VAR
n := n + 1;
start := n >= 10 AND n <= 15;
IF n = 60 THEN
  clamps(COND := clamp AND NOT drill);
END_IF;
IF n = 210 THEN
  drills(COND := clamp AND drill);
END_IF;
IF n = 360 THEN
  dwells(COND := clamp AND NOT drill AND NOT eject);
END_IF;
IF n = 460 THEN
  ejects(COND := eject AND NOT drill);
END_IF;
IF n = 570 THEN
  ends(COND := NOT clamp AND NOT drill AND NOT eject);
  done := TRUE;
END_IF;
END_PROGRAM
