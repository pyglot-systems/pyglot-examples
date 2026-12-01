-- PUC Lua selects the chained-call parse; f() and (x)() are another stat split.
local trace = ""
local function f()
  trace = trace .. "f"
  return function(argument)
    trace = trace .. "g"
    return function() trace = trace .. "h" end
  end
end
local function x()
  trace = trace .. "x"
  return function() trace = trace .. "y" end
end
f()(x)()
print(trace)
