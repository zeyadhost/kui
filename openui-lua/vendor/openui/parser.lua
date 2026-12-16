-- Adapted from hpaul/openui-lua. See ../README.md and ../LICENSE.
local builtins = require("openui.builtins")
local parser = {}
local sub = string.sub

function parser.split(toks, limits, fail)
  local out = {}
  local pos, n = 1, #toks
  while pos <= n do
    while pos <= n and toks[pos].t == "nl" do pos = pos + 1 end
    if pos > n or toks[pos].t == "eof" then break end
    local tok = toks[pos]
    local tt = tok.t
    if (tt ~= "ident" and tt ~= "type" and tt ~= "state") or toks[pos + 1].t ~= "=" then
      fail("unexpected-token", tok.s)
    else
      if #out >= limits.statements then fail("budget-exceeded", tok.s) end
      pos = pos + 2
      local first = pos
      local depth, ternary = 0, 0
      local after_colon = false
      local count = 0
      while pos <= n and toks[pos].t ~= "eof" do
        local t = toks[pos].t
        if t == "nl" then
          if depth <= 0 and ternary <= 0 and not after_colon then
            local peek = pos + 1
            while peek <= n and toks[peek].t == "nl" do peek = peek + 1 end
            local nt = toks[peek] and toks[peek].t or "eof"
            if nt ~= "?" then break end
          end
        else
          after_colon = false
          if t == "(" or t == "[" or t == "{" then depth = depth + 1
          elseif (t == ")" or t == "]" or t == "}") and depth > 0 then depth = depth - 1
          elseif t == "?" and depth == 0 then ternary = ternary + 1
          elseif t == ":" and depth == 0 and ternary > 0 then
            ternary = ternary - 1
            after_colon = true
          end
          count = count + 1
          if count + 2 > limits.tokens or depth > limits.depth then fail("budget-exceeded", toks[pos].s) end
        end
        pos = pos + 1
      end
      if count == 0 then fail("unterminated-statement", tok.s) end
      out[#out + 1] = { id = tok.v, first = first, last = pos - 1 }
    end
  end
  return out
end

-- ---------------------------------------------------------------------------
-- 1.5 Expressions
-- ---------------------------------------------------------------------------

local PREC = {
  ["?"] = 1, ["||"] = 2, ["&&"] = 3, ["=="] = 4, ["!="] = 4,
  [">"] = 5, ["<"] = 5, [">="] = 5, ["<="] = 5, ["+"] = 6, ["-"] = 6,
  ["*"] = 7, ["/"] = 7, ["%"] = 7, ["."] = 9, ["["] = 9,
}
local PREC_UNARY = 8
local BINARY = { ["||"] = true, ["&&"] = true, ["=="] = true, ["!="] = true, [">"] = true,
  ["<"] = true, [">="] = true, ["<="] = true, ["+"] = true, ["-"] = true, ["*"] = true,
  ["/"] = true, ["%"] = true }



--- Field and object-key text: names, strings, numbers (as JavaScript prints
--- them), `$name` without the `$`; any other token reads as "?".
local function key_text(tok, number_to_string)
  local t = tok.t
  if t == "ident" or t == "type" or t == "str" then return tok.v end
  if t == "num" then return number_to_string(tok.v) end
  if t == "state" then return sub(tok.v, 2) end
  return "?"
end

function parser.parse_expression(toks, first, last, max_depth, number_to_string, fail)
  local EOF = { t = "eof", s = toks[last + 1].s }
  local list, n = {}, 0
  for i = first, last do
    local t = toks[i]
    if t.t ~= "nl" then n = n + 1; list[n] = t end
  end
  local pos = 1
  local depth = 0


  local function cur() return list[pos] or EOF end

  local function unexpected()
    local t = cur()
    fail(t.t == "eof" and "unterminated-statement" or "unexpected-token", t.s)
  end

  local function expect(t)
    if cur().t ~= t then unexpected() end
    pos = pos + 1
  end

  local parse_expr

  local function parse_comp()
    local name, fn = list[pos].v, list[pos].t == "fn"
    pos = pos + 2 -- name and "("
    local args = {}
    while true do
      local t = cur().t
      if t == ")" or t == "eof" then break end
      args[#args + 1] = parse_expr(0)
      if cur().t ~= ")" then expect(",") end
    end
    expect(")")
    return { k = "Comp", name = name, args = args, fn = fn }
  end

  local function parse_prefix()
    local tok = cur()
    local t = tok.t
    if t == "str" then pos = pos + 1; return { k = "Str", v = tok.v } end
    if t == "num" then pos = pos + 1; return { k = "Num", v = tok.v } end
    if t == "true" then pos = pos + 1; return { k = "Bool", v = true } end
    if t == "false" then pos = pos + 1; return { k = "Bool", v = false } end
    if t == "null" then pos = pos + 1; return { k = "Null" } end
    if t == "[" then
      pos = pos + 1
      local els = {}
      while true do
        local tt = cur().t
        if tt == "]" or tt == "eof" then break end
        els[#els + 1] = parse_expr(0)
        if cur().t ~= "]" then expect(",") end
      end
      expect("]")
      return { k = "Arr", els = els }
    end
    if t == "{" then
      pos = pos + 1
      local entries = {}
      while true do
        local kt = cur()
        if kt.t == "}" or kt.t == "eof" then break end
        if not kt.v then unexpected() end
        local key = key_text(kt, number_to_string)
        pos = pos + 1
        expect(":")
        entries[#entries + 1] = { key, parse_expr(0) }
        if cur().t ~= "}" then expect(",") end
      end
      expect("}")
      return { k = "Obj", entries = entries }
    end
    if t == "state" then
      pos = pos + 1
      return { k = "StateRef", n = tok.v }
    end
    if t == "type" then
      local nxt = list[pos + 1]
      if nxt and nxt.t == "(" and (not builtins.is_builtin(tok.v) or tok.v == "Action") then
        return parse_comp()
      end
      pos = pos + 1
      return { k = "Ref", n = tok.v }
    end
    if t == "fn" then
      local nxt = list[pos + 1]
      if nxt and nxt.t == "(" then
        return parse_comp()
      end
      unexpected()
    end
    if t == "ident" then pos = pos + 1; return { k = "Ref", n = tok.v } end
    if t == "!" or t == "-" then
      pos = pos + 1
      return { k = "UnaryOp", op = t, operand = parse_expr(PREC_UNARY) }
    end
    if t == "(" then
      pos = pos + 1
      local inner = parse_expr(0)
      expect(")")
      return inner
    end
    unexpected()
  end

  local function parse_infix(left)
    local t = cur().t
    pos = pos + 1
    if BINARY[t] then
      return { k = "BinOp", op = t, left = left, right = parse_expr(PREC[t]) }
    end
    if t == "?" then
      local yes = parse_expr(0)
      expect(":")
      local no = parse_expr(0)
      return { k = "Ternary", cond = left, yes = yes, no = no }
    end
    if t == "." then
      local ft = cur()
      if not ft.v then unexpected() end
      pos = pos + 1
      return { k = "Member", obj = left, field = key_text(ft, number_to_string) }
    end
    -- "["
    local index = parse_expr(0)
    expect("]")
    return { k = "Index", obj = left, index = index }
  end

  parse_expr = function(min_prec)
    depth = depth + 1
    local start = cur().s
    if depth > max_depth then fail("budget-exceeded", start) end
    local left = parse_prefix()
    left.s = left.s or start
    while true do
      local p = PREC[cur().t]
      if p == nil or p <= min_prec then break end
      left = parse_infix(left)
      left.s = start
    end
    depth = depth - 1
    return left
  end

  local expr = parse_expr(0)
  if pos <= n then unexpected() end
  return expr
end

return parser
