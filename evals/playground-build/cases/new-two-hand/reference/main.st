PROGRAM main
VAR_INPUT
  left_btn : BOOL;
  right_btn : BOOL;
END_VAR
VAR_OUTPUT
  press : BOOL;
END_VAR
VAR
  t : TON;
  late : BOOL;
END_VAR
t(IN := left_btn XOR right_btn, PT := T#500ms);
IF t.Q THEN
  late := TRUE;
END_IF;
IF NOT left_btn AND NOT right_btn THEN
  late := FALSE;
END_IF;
press := left_btn AND right_btn AND NOT late;
END_PROGRAM
