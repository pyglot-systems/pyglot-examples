-- Nested blocks, precedence, booleans, semicolons, and a hexadecimal numeral.
local total = 0x1.fp+2;
local hex_fraction = 0x1.2
local quotient = 9 // 2
local greeting = "Grüße λ"
local ifx = 2
local escapes = "\n\t\x41\u{3bb}\097"
local continued = "first\
second"
local zspace = "a\z  
  b"
do
  local delta = 3 * (2 + 1)
  total = total + delta
  if total >= 10 and not false then
    total = total .. 1
  else
    total = total - 1
  end
end
do return end
while total > 0 do
  total = total - 1
end
return total;
