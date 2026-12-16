-- Shared layout in character cells. Only the viewport is rasterized.
local js = require("openui.js")
local grid = {}
grid.__index = grid

-- A cell holds a single printable ASCII glyph or a trusted border glyph.
-- Never forward model or keyboard control sequences to the terminal.
local function text(value)
  if js.is_null(value) then return "" end
  return (js.to_string(value):gsub(utf8.charpattern, function(ch)
    if #ch > 1 or ch:byte() < 32 or ch:byte() == 127 then return "?" end
    return ch
  end))
end

local function layout(self)
  local runs, controls = {}, {}
  local function put(x, y, s, width, style)
    if width > 0 then
      runs[#runs+1] = {x=x, y=y, s=s:sub(1,width), style=style or "body"}
    end
  end
  local function control(x, y, w, label, item)
    local style = "muted"
    if item.var or item.plan then
      item.y = y
      controls[#controls+1] = item
      style = #controls == self.focus and "focus" or "control"
    end
    local prefix = style == "focus" and "> " or "  "
    if item.edit and style == "focus" then
      label = (label .. "_"):sub(-math.max(1,w-2))
    end
    put(x, y, prefix .. label .. (" "):rep(w), w, style)
  end

  local draw
  local function children(list, x, y, w, row)
    if js.is_element(list) then return draw(list, x, y, w) end
    if not js.is_array(list) or #list == 0 then return y end
    -- Narrow rows stack instead of losing controls beyond the right edge.
    if row and w >= #list * 8 then
      local bottom = y
      for i, child in ipairs(list) do
        local left, right = (i-1)*(w+1)//#list, i*(w+1)//#list
        bottom = math.max(bottom, draw(child, x+left, y, right-left-1))
      end
      return bottom
    end
    for _, child in ipairs(list) do y = draw(child, x, y, w) end
    return y
  end

  draw = function(node, x, y, w)
    if not js.is_element(node) then return y end
    local name, a = node.name, node.args
    if name == "Window" or name == "Card" then
      local title, list
      if name == "Window" then title, list = text(a[1]), a[4]
      else title, list = text(a[2]), a[1] end
      if w < 8 then return children(list, x, y, w) end
      put(x, y, "+" .. ("-"):rep(w-2) .. "+", w, "top")
      if title ~= "" then put(x+2, y, " " .. title:sub(1,w-6) .. " ", w-2, "title") end
      local bottom = children(list, x+1, y+1, w-2)
      for line=y+1,bottom-1 do
        put(x, line, "|", 1, "edge")
        put(x+w-1, line, "|", 1, "edge")
      end
      put(x, bottom, "+" .. ("-"):rep(w-2) .. "+", w, "bottom")
      return bottom + 1
    elseif name == "Column" or name == "Stack" or name == "Row" or name == "Buttons" then
      return children(a[1], x, y, w, name == "Row" or a[2] == "row"
        or (name == "Buttons" and a[2] ~= "column"))
    elseif name == "Button" then
      control(x, y, w, "[" .. text(a[1]) .. "]", {plan=js.is_plan(a[2]) and a[2]})
    elseif name == "Toggle" then
      control(x, y, w, (js.truthy(a[2]) and "[x] " or "[ ] ") .. text(a[1]), {var=node.var})
    elseif name == "Input" or name == "TextField" then
      local label, value = text(a[1]), text(a[2])
      if name == "Input" then label, value = text(a[2]), text(a[5]) end
      control(x, y, w, label .. ": " .. value, {edit=true, var=node.var})
    elseif name == "Progress" then
      local max, v = js.to_number(a[3] or 100), js.to_number(a[2])
      local ratio = max > 0 and math.max(0, math.min(1, v/max)) or 0
      if w < 8 then put(x, y, ("%d%%"):format(math.floor(ratio*100)), w, "accent"); return y+1 end
      local n = math.max(1, w//2-2)
      local fill = math.floor(n*ratio)
      local bar = ("#"):rep(fill) .. ("-"):rep(n-fill) .. (" %3d%%"):format(math.floor(ratio*100))
      put(x, y, text(a[1]), w-#bar-1, "accent")
      put(x+w-#bar, y, bar, #bar, "accent")
    elseif name == "Divider" then
      put(x, y, ("-"):rep(w), w, "line")
    elseif name == "Stat" then
      put(x, y, text(a[1]) .. ": " .. text(a[2]), w, "accent")
      if a[3] then put(x, y+1, text(a[3]), w, "muted"); y = y+1 end
    elseif name == "Header" then
      put(x, y, text(a[1]), w, "title")
      if a[2] then put(x, y+1, text(a[2]), w, "muted"); y = y+1 end
    else
      local s = text(a[1])
      local style = a[2] == "muted" and "muted" or a[2] == "accent" and "accent" or "body"
      local i = 1
      repeat
        local line = s:sub(i,i+w-1)
        local cut = i+w <= #s and s:sub(i+w,i+w) ~= " " and line:match(".*() ")
        if cut and cut > 1 then line = line:sub(1,cut-1) end
        put(x, y, line, w, style)
        i, y = i + #line, y+1
        if s:sub(i,i) == " " then i = i+1 end
      until i > #s
      return y
    end
    return y+1
  end
  self.total = draw(self.session.tree, 1, 1, self.w)-1
  self.runs, self.controls = runs, controls
end

function grid:refresh()
  layout(self)
  if self.focus > #self.controls then self.focus = 0; layout(self) end
  local current = self.controls[self.focus]
  if current then
    self.scroll = math.max(current.y-self.h, math.min(self.scroll, current.y-1))
  end
  self.scroll = math.max(0, math.min(self.scroll, self.total-self.h))
end

function grid.new(session, w, h)
  assert(math.type(w)=="integer" and w>=12 and w<=256 and math.type(h)=="integer" and h>=2 and h<=128)
  local self = setmetatable({w=w, h=h, session=session, scroll=0, focus=0}, grid)
  self:refresh()
  if self.controls[1] and self.controls[1].y <= h then self.focus = 1; self:refresh() end
  return self
end

function grid:key(key)
  local n, item = #self.controls, self.controls[self.focus]
  if key == "pageup" or key == "pagedown" then
    self.scroll = self.scroll + (key == "pageup" and 1-self.h or self.h-1)
    self.focus = 0
  elseif n > 0 and (key == "next" or key == "prev") then
    local step = key == "next" and 1 or -1
    if self.focus == 0 then
      self.focus = step == 1 and 1 or n
      for i=self.focus,step == 1 and n or 1,step do
        local y = self.controls[i].y - self.scroll
        if (step == 1 and y > 0) or (step == -1 and y <= self.h) then self.focus=i; break end
      end
    else
      self.focus = (self.focus-1+step)%n+1
    end
  elseif item then
    local value = self.session.state[item.var]
    if item.edit then
      value = text(value)
      if key == "backspace" then value = value:sub(1,-2)
      elseif #key == 1 and key:match("^[ -~]$") and #value < 1024 then value = value .. key
      else return true end
    elseif key == "enter" then value = not js.truthy(value)
    else return true end
    local ok, err = self.session:change(item, value)
    if not ok then return nil, err end
  end
  self:refresh()
  return true
end

-- Rows are shared by both emitters. All content uses single-cell glyphs.
function grid:rows()
  local rows = {}
  for y=1,self.h do
    local row = {}
    for x=1,self.w do row[x] = {" ", "body"} end
    rows[y] = row
  end
  for _, run in ipairs(self.runs) do
    local row = rows[run.y-self.scroll]
    if row then
      for i=1,#run.s do row[run.x+i-1] = {run.s:sub(i,i), run.style} end
    end
  end
  return rows
end

grid.palette = {
  body={0x172f33,0xf7faf9}, muted={0x475f62,0xf7faf9}, accent={0x006c65,0xf7faf9},
  title={0xf6fcfa,0x172f33}, control={0x172f33,0xdfe9e8}, focus={0xf6fcfa,0x006c65},
  edge={0x006c65,0xf7faf9}, line={0x475f62,0xf7faf9},
  top={0xf6fcfa,0x172f33}, bottom={0x006c65,0xf7faf9},
}
return grid
