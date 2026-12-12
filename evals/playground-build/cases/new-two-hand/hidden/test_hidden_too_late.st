(* A second button 1.5 s after the first does not run the press. *)
PROGRAM test_hidden_too_late
VAR_INPUT
  press : BOOL;
END_VAR
VAR_OUTPUT
  left_btn : BOOL;
  right_btn : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  no_press_when_late : ASSERT;
END_VAR
n := n + 1;
left_btn := n >= 10;
right_btn := n >= 160;
IF n = 200 THEN
  no_press_when_late(COND := NOT press);
  done := TRUE;
END_IF;
END_PROGRAM
