-- Adapted from hpaul/openui-lua. See ../README.md and ../LICENSE.
local js = require("openui.js")
local null, to_number = js.null, js.to_number

local function binop(op, left, right)
  if op == "+" then
    if type(left) == "string" or type(right) == "string" then
      local l = (left == nil or left == null) and "" or js.to_string(left)
      local r = (right == nil or right == null) and "" or js.to_string(right)
      return l .. r
    end
    return to_number(left) + to_number(right)
  elseif op == "-" then return to_number(left) - to_number(right)
  elseif op == "*" then return to_number(left) * to_number(right)
  elseif op == "/" then
    local d = to_number(right)
    if d == 0 then return 0.0 end
    return to_number(left) / d
  elseif op == "%" then
    local d = to_number(right)
    if d == 0 then return 0.0 end
    return js.remainder(to_number(left), d)
  elseif op == "==" then return js.loose_equal(left, right)
  elseif op == "!=" then return not js.loose_equal(left, right)
  elseif op == ">" then return to_number(left) > to_number(right)
  elseif op == "<" then return to_number(left) < to_number(right)
  elseif op == ">=" then return to_number(left) >= to_number(right)
  elseif op == "<=" then return to_number(left) <= to_number(right)
  end
  return null
end

return binop
