(* The horn sounds 2 s per door opening and not again while the door stays open. *)
PROGRAM test_hidden_horn
VAR_INPUT
  horn : BOOL;
END_VAR
VAR_OUTPUT
  door : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  sounds : ASSERT;
  ends_after_2s : ASSERT;
  quiet_when_closed : ASSERT;
  sounds_again : ASSERT;
END_VAR
n := n + 1;
door := (n >= 10 AND n < 400) OR n >= 500;
IF n = 110 THEN
  sounds(COND := horn);
END_IF;
IF n = 320 THEN
  ends_after_2s(COND := NOT horn);
END_IF;
IF n = 450 THEN
  quiet_when_closed(COND := NOT horn);
END_IF;
IF n = 550 THEN
  sounds_again(COND := horn);
  done := TRUE;
END_IF;
END_PROGRAM
