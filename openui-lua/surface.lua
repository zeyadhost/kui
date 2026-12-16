-- userspace/kui.h: kui_frame[144][256], little-endian XRGB8888.
-- Use the same 95 8x16 alpha masks as gfx/typography.rs::terminal_glyph.
local palette = require("grid").palette
local surface = {width=256, height=144, pitch=1024}
local function pixel(fg, bg, a)
  local function blend(shift)
    return (((fg >> shift & 255)*a + (bg >> shift & 255)*(255-a) + 127)//255)
  end
  return string.char(blend(0), blend(8), blend(16), 0)
end

-- Connect box strokes right up to the cell edges, including corners.
local function mask(cell, next_cell, atlas, x, y)
  local c, style = cell[1], cell[2]
  if style == "edge" then return x == 3 and 255 or 0 end
  if style == "line" then return y == 7 and 255 or 0 end
  if style == "top" or style == "bottom" then
    if c == "-" then return y == 7 and 255 or 0 end
    local left = next_cell ~= nil and next_cell[1] == "-"
    if y == 7 and (x == 3 or (x > 3) == left) then return 255 end
    if x == 3 and (y > 7) == (style == "top") then return 255 end
    return 0
  end
  return atlas:byte((c:byte()-32)*128 + y*8 + x+1)
end

function surface.render(view, atlas)
  assert(view.w==32 and view.h==9 and #atlas==95*128)
  local out, colors = {}, {}
  for _, row in ipairs(view:rows()) do
    for y=0,15 do
      for i, cell in ipairs(row) do
        local style = cell[2]
        local fg, bg = table.unpack(palette[style])
        local cache = colors[style] or {}
        colors[style] = cache
        for x=0,7 do
          local a = mask(cell, row[i+1], atlas, x, y)
          cache[a] = cache[a] or pixel(fg, bg, a)
          out[#out+1] = cache[a]
        end
      end
    end
  end
  return table.concat(out)
end
return surface
