(* Heat turns on under 48, off over 52 and holds in between (setpoint 50). *)
PROGRAM test_hidden_band
VAR_INPUT
  heat : BOOL;
END_VAR
VAR_OUTPUT
  temp : REAL;
  setpoint : REAL;
  done : BOOL;
END_VAR
VAR
  n : INT;
  on_when_cold : ASSERT;
  holds_on_in_band : ASSERT;
  off_when_hot : ASSERT;
  holds_off_in_band : ASSERT;
  on_again : ASSERT;
END_VAR
n := n + 1;
setpoint := 50.0;
IF n < 20 THEN
  temp := 40.0;
ELSIF n < 40 THEN
  temp := 51.0;
ELSIF n < 60 THEN
  temp := 53.0;
ELSIF n < 80 THEN
  temp := 49.0;
ELSE
  temp := 47.0;
END_IF;
IF n = 15 THEN
  on_when_cold(COND := heat);
END_IF;
IF n = 35 THEN
  holds_on_in_band(COND := heat);
END_IF;
IF n = 55 THEN
  off_when_hot(COND := NOT heat);
END_IF;
IF n = 75 THEN
  holds_off_in_band(COND := NOT heat);
END_IF;
IF n = 95 THEN
  on_again(COND := heat);
  done := TRUE;
END_IF;
END_PROGRAM
