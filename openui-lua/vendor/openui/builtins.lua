-- openui.builtins: the reserved call names and the built-in functions.
--
-- Spec (spec/language.md): 1.3 reserved names, 3.4 built-in functions
-- (@Count @First @Last @Sum @Avg @Min @Max @Filter @Sort @Round @Abs @Floor
-- @Ceil; @Each is evaluated in openui.evaluate), 6.3 the action steps
-- (@Set @Reset @Run @ToAssistant @OpenUrl and Action). Parameter names follow
-- the reference (`numbers` for @Sum, `number, decimals` for @Round); only
-- their order matters to programs.
-- Each function takes its arguments by name and returns a value of the
-- openui.js value model. Pure module: no I/O, no globals.

local js = require("openui.js")

local builtins = {}

local null = js.null
local to_number, num = js.to_number, js.num

--- The call registry entries: kind ("function" or "action"), parameter
--- names in positional order, and `lazy` when the evaluator reads raw args.
builtins.CALLS = {
  Count = { kind = "function", params = { "array" } },
  First = { kind = "function", params = { "array" } },
  Last = { kind = "function", params = { "array" } },
  Sum = { kind = "function", params = { "numbers" } },
  Avg = { kind = "function", params = { "numbers" } },
  Min = { kind = "function", params = { "numbers" } },
  Max = { kind = "function", params = { "numbers" } },
  Sort = { kind = "function", params = { "array", "field", "direction" } },
  Filter = { kind = "function", params = { "array", "field", "operator", "value" } },
  Round = { kind = "function", params = { "number", "decimals" } },
  Abs = { kind = "function", params = { "number" } },
  Floor = { kind = "function", params = { "number" } },
  Ceil = { kind = "function", params = { "number" } },
  Each = { kind = "function", params = { "array", "varName", "template" }, lazy = true },
  Run = { kind = "action", params = { "ref" }, lazy = true },
  ToAssistant = { kind = "action", params = { "message", "context" } },
  OpenUrl = { kind = "action", params = { "url" } },
  Set = { kind = "action", params = { "variable", "value" }, lazy = true },
  Reset = { kind = "action", params = { "variable" }, lazy = true },
  Action = { kind = "action", params = { "steps" }, lazy = true },
}
for _, def in pairs(builtins.CALLS) do def.builtin = true end

--- Statement-level call forms (spec 2.1).
builtins.RESERVED = { Query = true, Mutation = true }

--- True for a built-in function, step, or Action (never a component).
function builtins.is_builtin(name)
  return builtins.CALLS[name] ~= nil
end

function builtins.is_reserved(name)
  return builtins.RESERVED[name] == true
end

--- Reads a field path ("customer.name") from a value, JavaScript style.
local function resolve_field(v, path)
  if path == "" or v == nil or v == null then return nil end
  if not path:find(".", 1, true) then return js.property(v, path) end
  local cur = v
  for part in (path .. "."):gmatch("([^.]*)%.") do
    if cur == nil or cur == null then return nil end
    cur = js.property(cur, part)
  end
  return cur
end
builtins.resolve_field = resolve_field

local function is_array(v) return js.is_array(v) end

local function sum_of(arr)
  local s = 0.0
  for i = 1, #arr do s = s + to_number(arr[i]) end
  return s
end

local function elementwise(v, fn, depth)
  if is_array(v) then
    local out = js.array()
    if depth > 64 then return out end
    for i = 1, #v do out[i] = elementwise(v[i], fn, depth + 1) end
    return out
  end
  return fn(to_number(v))
end

local F = {}

function F.Count(a) return is_array(a.array) and num(#a.array) or 0.0 end

function F.First(a)
  local arr = a.array
  if is_array(arr) and arr[1] ~= nil then return arr[1] end
  return null
end

function F.Last(a)
  local arr = a.array
  if is_array(arr) and #arr > 0 then return arr[#arr] end
  return null
end

function F.Sum(a) return is_array(a.numbers) and sum_of(a.numbers) or 0.0 end

function F.Avg(a)
  local arr = a.numbers
  if is_array(arr) and #arr > 0 then return sum_of(arr) / #arr end
  return 0.0
end

function F.Min(a)
  local arr = a.numbers
  if not is_array(arr) or #arr == 0 then return 0.0 end
  local m = to_number(arr[1])
  for i = 2, #arr do m = js.min(m, to_number(arr[i])) end
  return m
end

function F.Max(a)
  local arr = a.numbers
  if not is_array(arr) or #arr == 0 then return 0.0 end
  local m = to_number(arr[1])
  for i = 2, #arr do m = js.max(m, to_number(arr[i])) end
  return m
end

local function is_numeric(v)
  if type(v) == "number" then return true end
  if type(v) == "string" and v ~= "" then
    local n = js.string_to_number(v)
    return n == n
  end
  return false
end

function F.Sort(a)
  local arr = a.array
  if not is_array(arr) then
    if arr == nil then return null end
    return arr
  end
  local f = (a.field == nil or a.field == null) and "" or js.to_string(a.field)
  local dir = (a.direction == nil or a.direction == null) and "asc" or js.to_string(a.direction)
  local desc = dir == "desc"
  local list = {}
  for i = 1, #arr do list[i] = arr[i] end
  js.stable_sort(list, function(x, y)
    local xv, yv = x, y
    if f ~= "" then xv, yv = resolve_field(x, f), resolve_field(y, f) end
    local r
    if is_numeric(xv) and is_numeric(yv) then
      r = to_number(xv) - to_number(yv)
    else
      local xs = (xv == nil or xv == null) and "" or js.to_string(xv)
      local ys = (yv == nil or yv == null) and "" or js.to_string(yv)
      r = js.locale_compare(xs, ys)
    end
    if desc then r = -r end
    return r
  end)
  return js.array(list)
end

function F.Filter(a)
  local arr = a.array
  local out = js.array()
  if not is_array(arr) then return out end
  local f = (a.field == nil or a.field == null) and "" or js.to_string(a.field)
  local op = (a.operator == nil or a.operator == null) and "==" or js.to_string(a.operator)
  local value = a.value
  for i = 1, #arr do
    local item = arr[i]
    local v = item
    if f ~= "" then v = resolve_field(item, f) end
    local keep
    if op == "==" then keep = js.loose_equal(v, value)
    elseif op == "!=" then keep = not js.loose_equal(v, value)
    elseif op == ">" then keep = to_number(v) > to_number(value)
    elseif op == "<" then keep = to_number(v) < to_number(value)
    elseif op == ">=" then keep = to_number(v) >= to_number(value)
    elseif op == "<=" then keep = to_number(v) <= to_number(value)
    elseif op == "contains" then
      local hay = (v == nil or v == null) and "" or js.to_string(v)
      local needle = (value == nil or value == null) and "" or js.to_string(value)
      keep = hay:find(needle, 1, true) ~= nil
    else
      keep = false
    end
    if keep then out[#out + 1] = item end
  end
  return out
end

function F.Round(a)
  local d = (a.decimals == nil or a.decimals == null) and 0.0 or to_number(a.decimals)
  local factor = 10 ^ d
  return elementwise(a.number, function(n) return js.round(n * factor) / factor end, 0)
end

function F.Abs(a) return elementwise(a.number, function(n) return math.abs(n) end, 0) end
function F.Floor(a) return elementwise(a.number, js.floor, 0) end
function F.Ceil(a) return elementwise(a.number, js.ceil, 0) end

builtins.FUNCTIONS = F

return builtins
