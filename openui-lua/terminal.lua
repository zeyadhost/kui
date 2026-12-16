local palette = require("grid").palette
local terminal = {}

local function rgb(c)
  return ("%d;%d;%d"):format(c>>16, c>>8 & 255, c & 255)
end

local sgr = {}
for name, pair in pairs(palette) do
  sgr[name] = "\27[38;2;" .. rgb(pair[1]) .. ";48;2;" .. rgb(pair[2]) .. "m"
end

local function box(row, i, c, style)
  if style == "edge" then return "│" end
  if style == "line" then return "─" end
  if style == "top" or style == "bottom" then
    if c == "-" then return "─" end
    local left = row[i+1] and row[i+1][1] == "-"
    if style == "top" then return left and "┌" or "┐" end
    return left and "└" or "┘"
  end
  return c
end

function terminal.render(view, ascii)
  local chunks, current = {}, nil
  for _, row in ipairs(view:rows()) do
    for i, cell in ipairs(row) do
      local c, style = cell[1], cell[2]
      if not ascii and current ~= style then
        chunks[#chunks+1], current = sgr[style], style
      end
      chunks[#chunks+1] = ascii and c or box(row, i, c, style)
    end
    chunks[#chunks+1], current = ascii and "\n" or "\27[0m\n", nil
  end
  return table.concat(chunks)
end

local keys = {["\t"]="next", ["\r"]="enter", ["\n"]="enter", ["\127"]="backspace",
              ["\8"]="backspace", ["\3"]="quit", ["\17"]="quit", ["\4"]="quit"}
function terminal.read(input)
  local c = input:read(1)
  if not c then return "quit" end
  if c ~= "\27" then return keys[c] or c end
  if input:read(1) ~= "[" then return "ignore" end
  local k = input:read(1)
  if (k == "5" or k == "6") and input:read(1) == "~" then
    return k == "5" and "pageup" or "pagedown"
  end
  return ({A="prev", B="next", Z="prev"})[k] or "ignore"
end

return terminal
