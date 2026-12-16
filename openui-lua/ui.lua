-- Complete-file OpenUI host. Nothing from content is evaluated as Lua.
local lexer = require("openui.lexer")
local parser = require("openui.parser")
local builtins = require("openui.builtins")
local js = require("openui.js")
local binop = require("openui.binop")

-- Same units as openui-core's diagnostic budget, including replacements.
local limits = { bytes = 32768, statements = 256, depth = 24, nodes = 2048,
                 tokens = 512, expanded = 131072 }
local components = {
  Window={4,4}, Card={1,2}, Column={1,2}, Stack={1,2}, Row={1,1}, Buttons={1,2},
  Text={1,2}, TextContent={1,2}, Header={1,2}, Divider={0,0}, Stat={2,3},
  Progress={2,3}, Button={2,3}, Input={1,5}, TextField={2,2}, Toggle={2,2},
  Action={1,1}, Set={2,2}, Reset={1,limits.nodes},
}
local roots = {Window=true, Card=true, Column=true, Stack=true, Row=true}
local session = {}
session.__index = session

-- The upstream scanner uses one-based byte positions. The host reports zero-based offsets.
local function fail(code, pos)
  error({code=code, offset=pos-1}, 0)
end

local function checked(fn, ...)
  local ok, result = pcall(fn, ...)
  if ok then return result end
  if type(result) == "table" and result.code then return nil, result end
  error(result, 0)
end

local function charge(b, node, depth)
  b.nodes = b.nodes + 1
  if b.nodes > limits.nodes or depth > limits.depth then fail("budget-exceeded", node.s) end
end

-- Count every AST node, even in an unused statement, a left-associated
-- binary chain, a discarded branch or a definition later replaced by name.
local function validate(n, budget, depth)
  charge(budget, n, depth)
  local function visit(child) validate(child, budget, depth + 1) end
  if n.k == "Comp" then
    local name, argc = n.name, #n.args
    local bounds = components[name]
    if n.fn and builtins.FUNCTIONS[name] then
      local max = #builtins.CALLS[name].params
      bounds = {name == "Filter" and 4 or 1, max}
    elseif n.fn and name ~= "Set" and name ~= "Reset" then
      fail("unknown-action", n.s)
    end
    if not bounds then fail("unknown-component", n.s) end
    if argc < bounds[1] or argc > bounds[2] then fail("wrong-arity", n.s) end
    for _, arg in ipairs(n.args) do visit(arg) end
  elseif n.k == "Arr" then
    for _, child in ipairs(n.els) do visit(child) end
  elseif n.k == "Obj" then
    for _, pair in ipairs(n.entries) do visit(pair[2]) end
  elseif n.k == "BinOp" then visit(n.left); visit(n.right)
  elseif n.k == "UnaryOp" then visit(n.operand)
  elseif n.k == "Ternary" then visit(n.cond); visit(n.yes); visit(n.no)
  elseif n.k == "Member" then visit(n.obj)
  elseif n.k == "Index" then visit(n.obj); visit(n.index) end
end

-- Re-charge references on every expansion. A small DAG can otherwise
-- produce an exponentially large tree. State is scalar and never executable.
local function eval(self, n, budget, depth)
  charge(budget, n, depth)
  local function get(child)
    local v = eval(self, child, budget, depth + 1)
    if type(v) == "string" then
      budget.bytes = budget.bytes + #v
      if budget.bytes > limits.expanded then fail("budget-exceeded", child.s) end
    end
    return v
  end
  local k = n.k
  if k == "Null" then return js.null end
  if n.v ~= nil then return n.v end
  if k == "StateRef" and self.state[n.n] ~= nil then return self.state[n.n] end
  if k == "Ref" or k == "StateRef" then
    local def = self.defs[n.n]
    if not def then fail("unknown-reference", n.s) end
    return get(def)
  elseif k == "Arr" then
    local a = js.array()
    for i, child in ipairs(n.els) do a[i] = get(child) end
    return a
  elseif k == "Obj" then
    local obj = js.object()
    for _, pair in ipairs(n.entries) do js.set(obj, pair[1], get(pair[2])) end
    return obj
  elseif k == "Member" or k == "Index" then
    local value = js.property(get(n.obj), n.field or js.to_string(get(n.index)))
    if value == nil then return js.null end
    return value
  elseif k == "Ternary" then
    return get(js.truthy(get(n.cond)) and n.yes or n.no)
  elseif k == "UnaryOp" then
    if n.op == "!" then return not js.truthy(get(n.operand)) end
    return -js.to_number(get(n.operand))
  elseif k == "BinOp" then
    local left = get(n.left)
    if n.op == "&&" then
      if not js.truthy(left) then return left end
      return get(n.right)
    elseif n.op == "||" then
      if js.truthy(left) then return left end
      return get(n.right)
    end
    return binop(n.op, left, get(n.right))
  end
  local name = n.name
  if name == "Set" or name == "Reset" then return js.plan({n}) end
  if name == "Action" then
    local list, steps = get(n.args[1]), {}
    if not js.is_array(list) then fail("invalid-action", n.s) end
    for _, plan in ipairs(list) do
      if not js.is_plan(plan) then fail("invalid-action", n.s) end
      for _, step in ipairs(plan.steps) do steps[#steps+1] = step end
    end
    return js.plan(steps)
  end
  if n.fn then
    local args = {}
    for i, arg in ipairs(n.args) do args[builtins.CALLS[name].params[i]] = get(arg) end
    return builtins.FUNCTIONS[name](args)
  end
  local a = {}
  for i, arg in ipairs(n.args) do a[i] = get(arg) end
  local bind = n.args[name == "Input" and 5 or 2]
  return js.element({name=name, args=a, var=bind and bind.k == "StateRef" and bind.n})
end

local function scalar(value, pos)
  if type(value) == "table" and value ~= js.null then fail("invalid-state", pos) end
  if type(value) == "string" and #value > limits.bytes then fail("budget-exceeded", pos) end
  return value
end

local function evaluate(self, plan)
  local budget = {nodes=0, bytes=0}
  if plan then
    for _, step in ipairs(plan.steps) do
      for i, target in ipairs(step.args) do
        if target.k ~= "StateRef" or self.defaults[target.n] == nil then
          fail("invalid-state", target.s)
        end
        if step.name == "Set" then
          self.state[target.n] = scalar(eval(self, step.args[2], budget, 1), step.s)
          break
        end
        self.state[target.n] = self.defaults[target.n]
      end
    end
  end
  local tree = eval(self, self.root, budget, 1)
  if not js.is_element(tree) then fail("no-root", self.root.s) end
  return tree
end

function session:change(control, value)
  local old = self.state
  self.state = {}
  for name, v in pairs(old) do self.state[name] = v end
  if control.var then self.state[control.var] = value end
  local tree, err = checked(evaluate, self, control.plan)
  if not tree then self.state = old; return nil, err end
  self.tree = tree
  return true
end

local function parse(text)
  if #text > limits.bytes then fail("budget-exceeded", limits.bytes+1) end
  local _, bad = utf8.len(text)
  if bad then fail("unexpected-token", bad) end
  local self = setmetatable({defs={}, state={}, defaults={}}, session)
  local toks = lexer.tokenize(text, fail)
  local budget, order = {nodes=0, bytes=0}, {}
  for _, st in ipairs(parser.split(toks, limits, fail)) do
    local n = parser.parse_expression(toks, st.first, st.last, limits.depth, js.number_to_string, fail)
    validate(n, budget, 1)
    if not self.defs[st.id] then order[#order+1] = st.id end
    self.defs[st.id] = n
  end
  budget.nodes = 0
  for _, id in ipairs(order) do
    local n = self.defs[id]
    if id:sub(1,1) == "$" then
      local v = scalar(eval(self, n, budget, 1), n.s)
      self.state[id], self.defaults[id] = v, v
    elseif not self.root and roots[n.name] then self.root = n end
  end
  self.root = self.defs.root or self.root
  if not self.root then fail("no-root", 1) end
  self.tree = evaluate(self)
  return self
end

return {parse=function(text) return checked(parse, text) end, limits=limits}
