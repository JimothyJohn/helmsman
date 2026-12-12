(* Demands run pump1, then pump2, then pump1, one pump at a time. *)
PROGRAM test_hidden_alternate
VAR_INPUT
  pump1 : BOOL;
  pump2 : BOOL;
END_VAR
VAR_OUTPUT
  demand : BOOL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  first_is_pump1 : ASSERT;
  idle_between : ASSERT;
  second_is_pump2 : ASSERT;
  third_is_pump1 : ASSERT;
END_VAR
n := n + 1;
demand := (n >= 10 AND n < 60) OR (n >= 100 AND n < 150) OR (n >= 200 AND n < 250);
IF n = 40 THEN
  first_is_pump1(COND := pump1 AND NOT pump2);
END_IF;
IF n = 80 THEN
  idle_between(COND := NOT pump1 AND NOT pump2);
END_IF;
IF n = 130 THEN
  second_is_pump2(COND := pump2 AND NOT pump1);
END_IF;
IF n = 230 THEN
  third_is_pump1(COND := pump1 AND NOT pump2);
  done := TRUE;
END_IF;
END_PROGRAM
