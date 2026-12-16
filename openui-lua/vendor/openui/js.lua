-- openui.js: the JavaScript rules OpenUI Lang needs, in one place.
--
-- Spec (spec/language.md): 3.1 values and coercion (toNumber, truthiness,
-- ECMA-262 ToNumber, IsLooselyEqual, Number::toString), 3.2 operators (`%`
-- with the sign of the dividend, divisor 0 gives 0), 3.4 (`@Sort` stable with
-- `localeCompare`, `Math.round`).
--
-- Value model shared by every core module:
--   undefined   Lua nil (absent)
--   null        js.null, a unique sentinel
--   boolean, number, string   Lua values (numbers are always floats)
--   array       a Lua sequence with metatable js.ARRAY; never holds nil
--   object      {keys = {...}, vals = {...}} with metatable js.OBJECT; keys keep
--               insertion order
--   element     a component instance, metatable js.ELEMENT
--   plan        an Action (a list of steps), metatable js.PLAN
--   binding     a two-way binding to a $variable, metatable js.BINDING
-- Pure module: no I/O, no globals.

local js = {}

local floor, huge = math.floor, math.huge
local byte, char, sub, find, format, rep, gsub =
  string.byte, string.char, string.sub, string.find, string.format, string.rep, string.gsub
local tonumber, type, getmetatable, setmetatable, rawequal =
  tonumber, type, getmetatable, setmetatable, rawequal
local concat = table.concat

local null = setmetatable({}, {
  __name = "openui.null",
  __tostring = function() return "null" end,
})
js.null = null

js.ARRAY = { __name = "openui.array" }
js.OBJECT = { __name = "openui.object" }
js.ELEMENT = { __name = "openui.element" }
js.PLAN = { __name = "openui.plan" }
js.BINDING = { __name = "openui.binding" }

local ARRAY, OBJECT, ELEMENT, PLAN, BINDING =
  js.ARRAY, js.OBJECT, js.ELEMENT, js.PLAN, js.BINDING

-- ---------------------------------------------------------------------------
-- Constructors and accessors
-- ---------------------------------------------------------------------------

--- Marks a Lua sequence as an array and returns it.
function js.array(t)
  return setmetatable(t or {}, ARRAY)
end

--- A new empty ordered object.
function js.object()
  return setmetatable({ keys = {}, vals = {} }, OBJECT)
end

--- Reads an own key of an object (nil when absent).
function js.get(o, k)
  return o.vals[k]
end

--- Writes a key; a new key goes at the end. A nil value removes the key.
function js.set(o, k, v)
  local vals = o.vals
  if v == nil then
    if vals[k] ~= nil then
      vals[k] = nil
      local keys = o.keys
      for i = 1, #keys do
        if keys[i] == k then
          table.remove(keys, i)
          break
        end
      end
    end
    return
  end
  if vals[k] == nil then
    local keys = o.keys
    keys[#keys + 1] = k
  end
  vals[k] = v
end

--- A shallow copy of an object (same key order).
function js.copy_object(o)
  local keys, vals = {}, {}
  for i = 1, #o.keys do
    local k = o.keys[i]
    keys[i] = k
    vals[k] = o.vals[k]
  end
  return setmetatable({ keys = keys, vals = vals }, OBJECT)
end

function js.element(t) return setmetatable(t, ELEMENT) end
function js.plan(steps) return setmetatable({ steps = steps }, PLAN) end
function js.binding(target) return setmetatable({ target = target }, BINDING) end

--- The kind of a value: "undefined", "null", "boolean", "number", "string",
--- "array", "object", "element", "plan", "binding", or "ast" for a parser node.
function js.kind(v)
  local t = type(v)
  if t == "nil" then return "undefined" end
  if t ~= "table" then return t end
  if v == null then return "null" end
  local mt = getmetatable(v)
  if mt == ARRAY then return "array" end
  if mt == OBJECT then return "object" end
  if mt == ELEMENT then return "element" end
  if mt == PLAN then return "plan" end
  if mt == BINDING then return "binding" end
  if mt == nil and v.k ~= nil then return "ast" end
  return "unknown"
end

function js.is_array(v) return type(v) == "table" and getmetatable(v) == ARRAY end
function js.is_object(v) return type(v) == "table" and getmetatable(v) == OBJECT end
function js.is_element(v) return type(v) == "table" and getmetatable(v) == ELEMENT end
function js.is_plan(v) return type(v) == "table" and getmetatable(v) == PLAN end
function js.is_binding(v) return type(v) == "table" and getmetatable(v) == BINDING end
function js.is_null(v) return v == nil or v == null end
--- Whether v is a finite number (JavaScript's Number.isFinite).
function js.is_finite(v) return type(v) == "number" and v == v and v ~= huge and v ~= -huge end

--- JavaScript `typeof`, with arrays and all instances as "object".
function js.typeof(v)
  local t = type(v)
  if t == "nil" then return "undefined" end
  if t == "table" then return "object" end
  return t
end

-- ---------------------------------------------------------------------------
-- Numbers
-- ---------------------------------------------------------------------------

--- Lua 5.3+ has integers; JavaScript has only doubles. Every number the core
--- creates goes through this so integer arithmetic never wraps.
local function num(x) return x + 0.0 end
js.num = num

local function is_digit(b) return b ~= nil and b >= 48 and b <= 57 end

-- JavaScript WhiteSpace and LineTerminator code points, as UTF-8.
local WS_MULTI = {
  "\194\160", "\225\154\128", "\226\128\168", "\226\128\169", "\226\128\175",
  "\226\129\159", "\227\128\128", "\239\187\191",
}
for c = 0x80, 0x8A do WS_MULTI[#WS_MULTI + 1] = "\226\128" .. char(c) end

local function ws_at(s, i)
  local b = byte(s, i)
  if b == nil then return 0 end
  if b == 32 or (b >= 9 and b <= 13) then return 1 end
  if b >= 0xC2 then
    for n = 1, #WS_MULTI do
      local w = WS_MULTI[n]
      if sub(s, i, i + #w - 1) == w then return #w end
    end
  end
  return 0
end

local function ws_before(s, j)
  local b = byte(s, j)
  if b == nil then return 0 end
  if b == 32 or (b >= 9 and b <= 13) then return 1 end
  if b >= 0x80 then
    for n = 1, #WS_MULTI do
      local w = WS_MULTI[n]
      if j - #w + 1 >= 1 and sub(s, j - #w + 1, j) == w then return #w end
    end
  end
  return 0
end

--- Removes JavaScript whitespace from both ends (String.prototype.trim).
function js.trim(s)
  local i, j = 1, #s
  while i <= j do
    local w = ws_at(s, i)
    if w == 0 then break end
    i = i + w
  end
  while j >= i do
    local w = ws_before(s, j)
    if w == 0 then break end
    j = j - w
  end
  return sub(s, i, j)
end

local function radix_value(s, base)
  if s == "" then return nil end
  local v = 0.0
  for i = 1, #s do
    local b = byte(s, i)
    local d
    if b >= 48 and b <= 57 then d = b - 48
    elseif b >= 97 and b <= 102 then d = b - 87
    elseif b >= 65 and b <= 70 then d = b - 55
    else return nil end
    if d >= base then return nil end
    v = v * base + d
  end
  return v
end

--- True when s is a StrDecimalLiteral without Infinity: [+-] digits [. digits] [e[+-]digits].
local function is_decimal(s)
  local i, n = 1, #s
  local b = byte(s, i)
  if b == 43 or b == 45 then i = i + 1 end
  local int_digits, frac_digits = 0, 0
  while is_digit(byte(s, i)) do i = i + 1; int_digits = int_digits + 1 end
  if byte(s, i) == 46 then
    i = i + 1
    while is_digit(byte(s, i)) do i = i + 1; frac_digits = frac_digits + 1 end
  end
  if int_digits + frac_digits == 0 then return false end
  b = byte(s, i)
  if b == 101 or b == 69 then
    i = i + 1
    b = byte(s, i)
    if b == 43 or b == 45 then i = i + 1 end
    local exp_digits = 0
    while is_digit(byte(s, i)) do i = i + 1; exp_digits = exp_digits + 1 end
    if exp_digits == 0 then return false end
  end
  return i == n + 1
end

--- ECMAScript `Number(s)` for a string: NaN (0/0) when it does not parse.
function js.string_to_number(s)
  s = js.trim(s)
  if s == "" then return 0.0 end
  if s == "Infinity" or s == "+Infinity" then return huge end
  if s == "-Infinity" then return -huge end
  local p = sub(s, 1, 2)
  if p == "0x" or p == "0X" then return radix_value(sub(s, 3), 16) or 0 / 0 end
  if p == "0o" or p == "0O" then return radix_value(sub(s, 3), 8) or 0 / 0 end
  if p == "0b" or p == "0B" then return radix_value(sub(s, 3), 2) or 0 / 0 end
  if not is_decimal(s) then return 0 / 0 end
  local v = tonumber(s)
  if v == nil then return 0 / 0 end
  return num(v)
end

--- ECMAScript `parseFloat(s)`: the longest decimal prefix after leading
--- whitespace; NaN when there is none.
function js.parse_float(s)
  local i = 1
  while true do
    local w = ws_at(s, i)
    if w == 0 then break end
    i = i + w
  end
  local rest = sub(s, i)
  local sign = sub(rest, 1, 1)
  local body = (sign == "+" or sign == "-") and sub(rest, 2) or rest
  if sub(body, 1, 8) == "Infinity" then return sign == "-" and -huge or huge end
  local j = (sign == "+" or sign == "-") and 2 or 1
  local int_digits, frac_digits = 0, 0
  while is_digit(byte(rest, j)) do j = j + 1; int_digits = int_digits + 1 end
  if byte(rest, j) == 46 then
    local k = j + 1
    while is_digit(byte(rest, k)) do k = k + 1; frac_digits = frac_digits + 1 end
    if int_digits + frac_digits > 0 then j = k end
  end
  if int_digits + frac_digits == 0 then return 0 / 0 end
  local b = byte(rest, j)
  if b == 101 or b == 69 then
    local k = j + 1
    local sb = byte(rest, k)
    if sb == 43 or sb == 45 then k = k + 1 end
    local e0 = k
    while is_digit(byte(rest, k)) do k = k + 1 end
    if k > e0 then j = k end
  end
  local v = tonumber(sub(rest, 1, j - 1))
  if v == nil then return 0 / 0 end
  return num(v)
end

--- The language's toNumber (spec 3.1): numbers as they are, strings parsed
--- (0 when they do not parse), true 1, everything else 0.
function js.to_number(v)
  local t = type(v)
  if t == "number" then return v end
  if t == "string" then
    local n = js.string_to_number(v)
    if n ~= n then return 0.0 end
    return n
  end
  if t == "boolean" then return v and 1.0 or 0.0 end
  return 0.0
end

--- ECMAScript Number::toString(10): the shortest digits that read back.
local function number_to_string(x)
  if x ~= x then return "NaN" end
  if x == 0 then return "0" end
  if x == huge then return "Infinity" end
  if x == -huge then return "-Infinity" end
  if x < 0 then return "-" .. number_to_string(-x) end
  if x < 1e21 and x == floor(x) then return format("%.0f", x) end
  local s
  for p = 0, 16 do
    s = format("%." .. p .. "e", x)
    if tonumber(s) == x then break end
  end
  local mant, ex = s:match("^([0-9.]+)e([-+][0-9]+)$")
  local digits = gsub(mant, "%.", "")
  digits = gsub(digits, "0+$", "")
  if digits == "" then digits = "0" end
  local k = #digits
  local n = tonumber(ex) + 1
  if k <= n and n <= 21 then
    return digits .. rep("0", n - k)
  elseif 0 < n and n <= 21 then
    return sub(digits, 1, n) .. "." .. sub(digits, n + 1)
  elseif -6 < n and n <= 0 then
    return "0." .. rep("0", -n) .. digits
  end
  local e = n - 1
  local es = e >= 0 and ("+" .. format("%d", e)) or format("%d", e)
  if k == 1 then return digits .. "e" .. es end
  return sub(digits, 1, 1) .. "." .. sub(digits, 2) .. "e" .. es
end
js.number_to_string = number_to_string

--- JavaScript `Math.round`: a half rounds toward +Infinity.
function js.round(x)
  if x ~= x or x == huge or x == -huge then return x end
  local r = floor(x)
  if x - r >= 0.5 then r = r + 1 end
  return num(r)
end

function js.floor(x) return num(floor(x)) end
function js.ceil(x) return num(math.ceil(x)) end

--- JavaScript `%`: the remainder takes the sign of the dividend.
function js.remainder(a, b)
  return math.fmod(num(a), num(b))
end

--- JavaScript Math.min / Math.max of two numbers (NaN wins).
function js.min(a, b)
  if a ~= a or b ~= b then return 0 / 0 end
  if a < b then return a end
  return b
end
function js.max(a, b)
  if a ~= a or b ~= b then return 0 / 0 end
  if a > b then return a end
  return b
end

-- ---------------------------------------------------------------------------
-- Strings
-- ---------------------------------------------------------------------------

local to_string

local function join(arr, depth)
  local parts = {}
  for i = 1, #arr do
    local v = arr[i]
    if v == nil or v == null then
      parts[i] = ""
    elseif depth > 64 then
      parts[i] = ""
    elseif getmetatable(v) == ARRAY then
      parts[i] = join(v, depth + 1)
    else
      parts[i] = to_string(v)
    end
  end
  return concat(parts, ",")
end

--- JavaScript `String(v)`.
to_string = function(v)
  local t = type(v)
  if t == "string" then return v end
  if t == "number" then return number_to_string(v) end
  if t == "boolean" then return v and "true" or "false" end
  if t == "nil" then return "undefined" end
  if v == null then return "null" end
  if getmetatable(v) == ARRAY then return join(v, 0) end
  return "[object Object]"
end
js.to_string = to_string

--- The length of a UTF-8 string in UTF-16 code units (JavaScript `.length`).
function js.utf16_length(s)
  local _, chars = gsub(s, "[^\128-\191]", "")
  local _, astral = gsub(s, "[\240-\247]", "")
  return num(chars + astral)
end

--- Decodes UTF-8 to a list of code points. Bad bytes count as U+FFFD.
local function code_points(s)
  local out, i, n = {}, 1, #s
  while i <= n do
    local b = byte(s, i)
    local cp, len = 0xFFFD, 1
    if b < 0x80 then
      cp = b
    elseif b >= 0xC2 and b <= 0xDF then
      local b2 = byte(s, i + 1)
      if b2 and b2 >= 0x80 and b2 <= 0xBF then cp, len = (b - 0xC0) * 64 + (b2 - 0x80), 2 end
    elseif b >= 0xE0 and b <= 0xEF then
      local b2, b3 = byte(s, i + 1, i + 2)
      if b2 and b3 and b2 >= 0x80 and b2 <= 0xBF and b3 >= 0x80 and b3 <= 0xBF then
        cp, len = ((b - 0xE0) * 64 + (b2 - 0x80)) * 64 + (b3 - 0x80), 3
      end
    elseif b >= 0xF0 and b <= 0xF4 then
      local b2, b3, b4 = byte(s, i + 1, i + 3)
      if b2 and b3 and b4 and b2 >= 0x80 and b2 <= 0xBF and b3 >= 0x80 and b3 <= 0xBF
        and b4 >= 0x80 and b4 <= 0xBF then
        cp, len = (((b - 0xF0) * 64 + (b2 - 0x80)) * 64 + (b3 - 0x80)) * 64 + (b4 - 0x80), 4
      end
    end
    out[#out + 1] = cp
    i = i + len
  end
  return out
end
js.code_points = code_points

--- Encodes one code point as UTF-8.
function js.utf8_char(cp)
  if cp < 0x80 then return char(cp) end
  if cp < 0x800 then
    return char(0xC0 + floor(cp / 64), 0x80 + cp % 64)
  end
  if cp < 0x10000 then
    return char(0xE0 + floor(cp / 4096), 0x80 + floor(cp / 64) % 64, 0x80 + cp % 64)
  end
  return char(0xF0 + floor(cp / 262144), 0x80 + floor(cp / 4096) % 64,
    0x80 + floor(cp / 64) % 64, 0x80 + cp % 64)
end

-- Collation keys for localeCompare. This approximates the Unicode root
-- collation (what ICU gives JavaScript with no locale) for Latin text:
-- level 1 is the base letter (case and accents ignored), level 2 the accent,
-- level 3 the case (lower before upper). Order of groups: whitespace and
-- punctuation, symbols, digits, letters, then other scripts by code point.
-- See core/PROVENANCE.md.
local LATIN1 = {
  -- U+00C0..U+00FF: base letter and accent class (0 = none)
  [0xC0] = "a1", [0xC1] = "a2", [0xC2] = "a3", [0xC3] = "a4", [0xC4] = "a5", [0xC5] = "a6",
  [0xC6] = "ae", [0xC7] = "c7", [0xC8] = "e1", [0xC9] = "e2", [0xCA] = "e3", [0xCB] = "e5",
  [0xCC] = "i1", [0xCD] = "i2", [0xCE] = "i3", [0xCF] = "i5", [0xD0] = "d8", [0xD1] = "n4",
  [0xD2] = "o1", [0xD3] = "o2", [0xD4] = "o3", [0xD5] = "o4", [0xD6] = "o5", [0xD8] = "o9",
  [0xD9] = "u1", [0xDA] = "u2", [0xDB] = "u3", [0xDC] = "u5", [0xDD] = "y2", [0xDE] = "th",
  [0xDF] = "ss",
}

local function letter_weight(c) return 1000 + (c - 97) * 4 end

-- Appends the collation elements of one code point to the three key lists.
local function add_elements(cp, k1, k2, k3)
  local upper = 0
  local base, accent
  if cp >= 65 and cp <= 90 then
    base, accent, upper = cp + 32, 0, 1
  elseif cp >= 97 and cp <= 122 then
    base, accent = cp, 0
  elseif cp >= 0xC0 and cp <= 0xFF and cp ~= 0xD7 and cp ~= 0xF7 then
    local lower = cp
    if cp <= 0xDE then upper = 1 else lower = cp - 32 end
    if cp == 0xDF then lower, upper = 0xDF, 0 end
    if cp == 0xFF then
      base, accent = 121, 5
    else
      local e = LATIN1[lower]
      if e == nil then
        base, accent = cp, 0
      elseif e == "ae" or e == "ss" or e == "th" then
        local a, b = byte(e, 1, 2)
        if e == "th" then
          k1[#k1 + 1] = letter_weight(122) + 2
          k2[#k2 + 1] = 0
          k3[#k3 + 1] = upper
          return
        end
        k1[#k1 + 1] = letter_weight(a); k2[#k2 + 1] = 0; k3[#k3 + 1] = upper
        k1[#k1 + 1] = letter_weight(b); k2[#k2 + 1] = 0; k3[#k3 + 1] = upper
        return
      else
        base, accent = byte(e, 1), byte(e, 2) - 48
      end
    end
  end
  if base and base >= 97 and base <= 122 then
    k1[#k1 + 1] = letter_weight(base)
    k2[#k2 + 1] = accent
    k3[#k3 + 1] = upper
  elseif cp >= 48 and cp <= 57 then
    k1[#k1 + 1] = 500 + (cp - 48)
    k2[#k2 + 1] = 0
    k3[#k3 + 1] = 0
  elseif cp < 128 then
    k1[#k1 + 1] = cp -- whitespace, punctuation, symbols: before digits
    k2[#k2 + 1] = 0
    k3[#k3 + 1] = 0
  else
    k1[#k1 + 1] = 10000 + cp
    k2[#k2 + 1] = 0
    k3[#k3 + 1] = 0
  end
end

local function collation_key(s)
  local k1, k2, k3 = {}, {}, {}
  local cps = code_points(s)
  for i = 1, #cps do add_elements(cps[i], k1, k2, k3) end
  return k1, k2, k3
end

local function compare_lists(a, b)
  local n = #a
  if #b < n then n = #b end
  for i = 1, n do
    if a[i] ~= b[i] then return a[i] < b[i] and -1 or 1 end
  end
  if #a == #b then return 0 end
  return #a < #b and -1 or 1
end

--- `a.localeCompare(b)` approximated for Latin text: -1, 0 or 1.
function js.locale_compare(a, b)
  if a == b then return 0 end
  local a1, a2, a3 = collation_key(a)
  local b1, b2, b3 = collation_key(b)
  local c = compare_lists(a1, b1)
  if c ~= 0 then return c end
  c = compare_lists(a2, b2)
  if c ~= 0 then return c end
  return compare_lists(a3, b3)
end

-- ---------------------------------------------------------------------------
-- Truthiness and equality
-- ---------------------------------------------------------------------------

--- JavaScript ToBoolean.
function js.truthy(v)
  if v == nil or v == false or v == null then return false end
  local t = type(v)
  if t == "number" then return v == v and v ~= 0 end
  if t == "string" then return v ~= "" end
  return true
end

local function prim_kind(v)
  if v == nil or v == null then return "null" end
  local t = type(v)
  if t == "table" then return "object" end
  return t
end

--- JavaScript IsLooselyEqual (`==`). Undefined counts as null.
local function loose_equal(a, b)
  local ka, kb = prim_kind(a), prim_kind(b)
  if ka == kb then
    if ka == "null" then return true end
    return a == b and (ka ~= "object" or rawequal(a, b))
  end
  if ka == "null" or kb == "null" then return false end
  if ka == "number" and kb == "string" then return a == js.string_to_number(b) end
  if ka == "string" and kb == "number" then return js.string_to_number(a) == b end
  if ka == "boolean" then return loose_equal(a and 1.0 or 0.0, b) end
  if kb == "boolean" then return loose_equal(a, b and 1.0 or 0.0) end
  if ka == "object" then return loose_equal(to_string(a), b) end
  if kb == "object" then return loose_equal(a, to_string(b)) end
  return false
end
js.loose_equal = loose_equal

--- SameValueZero (Array.prototype.includes).
function js.same_value_zero(a, b)
  if type(a) == "number" and type(b) == "number" then
    return a == b or (a ~= a and b ~= b)
  end
  if a == nil then a = null end
  if b == nil then b = null end
  return rawequal(a, b) or (type(a) ~= "table" and a == b)
end

--- A canonical string of a value, for deep "same content" checks (the state
--- store, the session's content-equality gate). Equal data gives equal
--- strings: object keys keep their order, parser nodes and plain tables are
--- walked with sorted keys. `ref(t)`, when given, may return a string for a
--- table of kind "unknown" (the session uses it for node references). A value
--- too large or too deep gets a unique string, so it never compares equal.
local SIG_MAX_PARTS, SIG_MAX_DEPTH = 200000, 100
local sig_overflows = 0

function js.signature(v, ref)
  local buf, n = {}, 0
  local over = false
  local walk
  local function put(s)
    n = n + 1
    buf[n] = s
    if n > SIG_MAX_PARTS then over = true end
  end
  local function walk_plain(t, depth)
    local keys = {}
    for k in pairs(t) do keys[#keys + 1] = k end
    table.sort(keys, function(a, b) return tostring(a) < tostring(b) end)
    put("{")
    for i = 1, #keys do
      put(tostring(keys[i]))
      put("=")
      walk(t[keys[i]], depth + 1)
      put(",")
    end
    put("}")
  end
  walk = function(x, depth)
    if over then return end
    if depth > SIG_MAX_DEPTH then over = true; return end
    local t = type(x)
    if t == "nil" then put("u") return end
    if x == null then put("n") return end
    if t == "string" then put("s" .. #x .. ":"); put(x) return end
    if t == "number" then put(format("d%.17g", x)) return end
    if t == "boolean" then put(x and "T" or "F") return end
    if t ~= "table" then put("?" .. tostring(x)) return end
    local mt = getmetatable(x)
    if mt == ARRAY then
      put("[")
      for i = 1, #x do walk(x[i], depth + 1); put(",") end
      put("]")
    elseif mt == OBJECT then
      put("o{")
      for i = 1, #x.keys do
        local k = x.keys[i]
        put("s" .. #k .. ":"); put(k); put("=")
        walk(x.vals[k], depth + 1)
        put(",")
      end
      put("}")
    elseif mt == ELEMENT then
      put("E" .. tostring(x.type) .. "(")
      walk(x.props, depth + 1)
      put(")")
    elseif mt == PLAN then
      put("P")
      walk_plain(x.steps, depth)
    elseif mt == BINDING then
      put("B" .. tostring(x.target))
      if x.expr then walk(x.expr, depth + 1) end
    else
      local r = mt ~= nil and ref and ref(x) or nil
      if r then put(r) else walk_plain(x, depth) end
    end
  end
  walk(v, 0)
  if over then
    sig_overflows = sig_overflows + 1
    return "!" .. sig_overflows
  end
  return concat(buf)
end

-- ---------------------------------------------------------------------------
-- Property reads and sorting
-- ---------------------------------------------------------------------------

--- JavaScript `v[key]` for a string key, limited to what the language exposes:
--- own keys of objects, `length` and index keys of arrays, `length` of
--- strings. Component instances and actions have no readable fields.
function js.property(v, key)
  local t = type(v)
  if t == "string" then
    if key == "length" then return js.utf16_length(v) end
    return nil
  end
  if t ~= "table" then return nil end
  local mt = getmetatable(v)
  if mt == OBJECT then return v.vals[key] end
  if mt == ARRAY then
    if key == "length" then return num(#v) end
    local b = byte(key, 1)
    if b and b >= 48 and b <= 57 and (key == "0" or b ~= 48) and find(key, "^[0-9]+$") then
      local i = tonumber(key)
      if i and i < #v then return v[i + 1] end
    end
  end
  return nil
end

--- Stable merge sort. `cmp(a, b)` returns a number; b goes first only when > 0.
function js.stable_sort(list, cmp)
  local n = #list
  if n < 2 then return list end
  local src, dst = {}, {}
  for i = 1, n do src[i] = list[i] end
  local width = 1
  while width < n do
    local i = 1
    while i <= n do
      local mid = i + width
      local hi = i + 2 * width
      if mid > n + 1 then mid = n + 1 end
      if hi > n + 1 then hi = n + 1 end
      local l, r, k = i, mid, i
      while l < mid and r < hi do
        if cmp(src[l], src[r]) > 0 then
          dst[k] = src[r]; r = r + 1
        else
          dst[k] = src[l]; l = l + 1
        end
        k = k + 1
      end
      while l < mid do dst[k] = src[l]; l = l + 1; k = k + 1 end
      while r < hi do dst[k] = src[r]; r = r + 1; k = k + 1 end
      i = hi
    end
    src, dst = dst, src
    width = width * 2
  end
  for i = 1, n do list[i] = src[i] end
  return list
end

return js
