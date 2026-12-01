-- Expanded, recognition-only Lua 5.4 syntax workload.
local function sum(a, b, ...)
  local extra = {...}
  local total = a + b
  return total + #extra
end

local function make_counter(seed)
  local state = {value = seed, history = {seed,}, ["label"] = "λ",}
  function state:step(amount)
    local next_value = self.value + amount
    self.history[#self.history + 1] = next_value
    self.value = next_value
    return next_value
  end
  return state
end

local left, right = 1, 2
left, right = right, left
local current = {value = left, history = {left,}, label = "counter"}
make_counter(left)
current:step(right)
current.history[3], current.value = 9, 10
local add = function(a, b) return a + b end
local value = left + right
local modes = {"numeric", ["generic"] = {active = true;},}
for i = 1, 3, 1 do
  if i == 2 then
    current:step(i)
  elseif i > 2 then
    break
  else
    current.history[i] = i
  end
end
for key, item in modes do
  current.history[key] = item
end
repeat
  current.value = current.value - 1
until current.value <= 0
while current.value < 0 do
  current.value = current.value + 1
end
do
  ::again::
  local marker = 0
  if marker > 1 then goto again end
end
sum(2, 3, "ignored extra")
print("expanded", current.value)
return current, value, modes
