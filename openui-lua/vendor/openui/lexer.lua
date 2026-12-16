-- Adapted from hpaul/openui-lua. See ../README.md and ../LICENSE.
local js = require("openui.js")

local lexer = {}

local byte, sub, find, concat = string.byte, string.sub, string.find, table.concat
local DQ_ESCAPES = { [34] = '"', [92] = "\\", [47] = "/", [98] = "\b", [102] = "\f",
  [110] = "\n", [114] = "\r", [116] = "\t" }

local function hex4(s, i)
  local h = sub(s, i, i + 3)
  if #h ~= 4 or not find(h, "^[0-9a-fA-F]+$") then return nil end
  return tonumber(h, 16)
end

--- Decodes the inside of a double-quoted string with JSON escapes. Raw
--- newlines and other control characters are kept (spec 1.4 rule 2 allows
--- them). An unknown escape keeps its backslash and character. A cut-off
--- \u escape keeps its raw text.
local function decode_dq(s)
  if not find(s, "\\", 1, true) then return s end
  local parts, n, i = {}, 0, 1
  while true do
    local j = find(s, "\\", i, true)
    if not j then
      n = n + 1; parts[n] = sub(s, i)
      break
    end
    n = n + 1; parts[n] = sub(s, i, j - 1)
    local e = byte(s, j + 1)
    if e == nil then
      n = n + 1; parts[n] = "\\"
      break
    elseif e == 117 then
      local cp = hex4(s, j + 2)
      if cp == nil then
        n = n + 1; parts[n] = sub(s, j, j + 1)
        i = j + 2
      else
        local nexti = j + 6
        if cp >= 0xD800 and cp <= 0xDBFF and sub(s, nexti, nexti + 1) == "\\u" then
          local lo = hex4(s, nexti + 2)
          if lo and lo >= 0xDC00 and lo <= 0xDFFF then
            cp = 0x10000 + (cp - 0xD800) * 1024 + (lo - 0xDC00)
            nexti = nexti + 6
          end
        end
        if cp >= 0xD800 and cp <= 0xDFFF then cp = 0xFFFD end
        n = n + 1; parts[n] = js.utf8_char(cp)
        i = nexti
      end
    else
      local c = DQ_ESCAPES[e]
      n = n + 1; parts[n] = c or sub(s, j, j + 1)
      i = j + 2
    end
  end
  return concat(parts)
end
lexer.decode_dq = decode_dq

--- Decodes the inside of a single-quoted string: \' \\ \n \t, any other
--- escaped character is kept as is (without the backslash).
local function decode_sq(s)
  if not find(s, "\\", 1, true) then return s end
  return (s:gsub("\\(.?)", function(c)
    if c == "n" then return "\n" end
    if c == "t" then return "\t" end
    return c
  end))
end

-- ---------------------------------------------------------------------------
-- 1.3 Tokens
-- ---------------------------------------------------------------------------

local SINGLE = { [40] = "(", [41] = ")", [91] = "[", [93] = "]", [123] = "{", [125] = "}",
  [44] = ",", [58] = ":", [46] = ".", [63] = "?", [43] = "+", [42] = "*", [37] = "%" }

-- Tokens after which `-` is subtraction, not the sign of a number.
local VALUE_TOKENS = { num = true, str = true, ident = true, type = true, [")"] = true,
  ["]"] = true, ["true"] = true, ["false"] = true, ["null"] = true, state = true, fn = true }

local function is_name_start(b)
  return b ~= nil and ((b >= 97 and b <= 122) or (b >= 65 and b <= 90) or b == 95)
end

function lexer.tokenize(src, fail)
  local toks, nt = {}, 0
  local i, n = 1, #src
  while i <= n do
    local _, e = find(src, "^[ \t\r]+", i)
    if e then i = e + 1 end
    if i > n then break end
    local c = byte(src, i)
    local single, start, previous = SINGLE[c], i, nt
    if c == 10 then
      nt = nt + 1; toks[nt] = { t = "nl", s = i }
      i = i + 1
    elseif single then
      nt = nt + 1; toks[nt] = { t = single }
      i = i + 1
    elseif c == 61 or c == 33 or c == 62 or c == 60 then -- = ! > <
      local two = byte(src, i + 1) == 61
      local t
      if c == 61 then t = two and "==" or "="
      elseif c == 33 then t = two and "!=" or "!"
      elseif c == 62 then t = two and ">=" or ">"
      else t = two and "<=" or "<" end
      nt = nt + 1; toks[nt] = { t = t }
      i = i + (two and 2 or 1)
    elseif c == 38 or c == 124 then -- & | (single or double)
      nt = nt + 1; toks[nt] = { t = c == 38 and "&&" or "||" }
      if byte(src, i + 1) ~= c then fail("unexpected-token", i) end
      i = i + 2
    elseif c == 35 or (c == 47 and byte(src, i + 1) == 47) then -- comment
      local nl = find(src, "\n", i, true)
      i = nl or (n + 1)
    elseif c == 47 then
      nt = nt + 1; toks[nt] = { t = "/" }
      i = i + 1
    elseif c == 34 then -- "..."
      local j = i + 1
      local closed = false
      while j <= n do
        local k = find(src, '["\\]', j)
        if not k then j = n + 1; break end
        if byte(src, k) == 92 then
          j = k + 2
        else
          j = k + 1
          closed = true
          break
        end
      end
      if not closed then fail("unterminated-statement", i) end
      local inner = sub(src, i + 1, j - 2)
      nt = nt + 1; toks[nt] = { t = "str", v = decode_dq(inner) }
      i = j
    elseif c == 39 then -- '...'
      local j = i + 1
      local closed = false
      while j <= n do
        local k = find(src, "['\\]", j)
        if not k then j = n + 1; break end
        if byte(src, k) == 92 then
          j = k + 2
        else
          j = k + 1
          closed = true
          break
        end
      end
      if not closed then fail("unterminated-statement", i) end
      local inner = sub(src, i + 1, j - 2)
      nt = nt + 1; toks[nt] = { t = "str", v = decode_sq(inner) }
      i = j
    else
      local d1 = byte(src, i + 1)
      local neg = c == 45 and d1 ~= nil and d1 >= 48 and d1 <= 57
      if neg then
        local prev = toks[nt]
        if prev and VALUE_TOKENS[prev.t] then neg = false end
      end
      if c == 45 and not neg then
        nt = nt + 1; toks[nt] = { t = "-" }
        i = i + 1
      elseif neg or (c >= 48 and c <= 57) then
        local j = neg and i + 1 or i
        _, e = find(src, "^[0-9]+", j)
        j = e + 1
        if byte(src, j) == 46 then
          local _, fe = find(src, "^[0-9]+", j + 1)
          if fe then j = fe + 1 end
        end
        local b = byte(src, j)
        if b == 101 or b == 69 then
          j = j + 1
          b = byte(src, j)
          if b == 43 or b == 45 then j = j + 1 end
          local _, xe = find(src, "^[0-9]+", j)
          if xe then j = xe + 1 end
        end
        local text = sub(src, i, j - 1)
        local v = tonumber(text)
        if not js.is_finite(v) then fail("unexpected-token", i) end
        v = v + 0.0
        nt = nt + 1; toks[nt] = { t = "num", v = v }
        i = j
      elseif c == 36 and is_name_start(byte(src, i + 1)) then -- $name
        local _, ne = find(src, "^[A-Za-z0-9_]+", i + 1)
        nt = nt + 1; toks[nt] = { t = "state", v = sub(src, i, ne), s = i }
        i = ne + 1
      elseif is_name_start(c) then
        local _, ne = find(src, "^[A-Za-z0-9_]+", i)
        local word = sub(src, i, ne)
        if word == "true" or word == "false" or word == "null" then
          nt = nt + 1; toks[nt] = { t = word }
        else
          nt = nt + 1; toks[nt] = { t = (c >= 65 and c <= 90) and "type" or "ident", v = word, s = i }
        end
        i = ne + 1
      elseif c == 64 and is_name_start(byte(src, i + 1)) then -- @name
        local _, ne = find(src, "^[A-Za-z0-9_]+", i + 1)
        nt = nt + 1; toks[nt] = { t = "fn", v = sub(src, i + 1, ne) }
        i = ne + 1
      else
        fail("unexpected-token", i)
      end
    end
    if nt > previous then toks[nt].s = start end
  end
  nt = nt + 1; toks[nt] = { t = "eof", s = n + 1 }
  return toks
end

return lexer
