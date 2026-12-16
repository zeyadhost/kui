local dir = arg[0]:match("^(.*/)") or "./"
package.path = dir .. "?.lua;" .. dir .. "vendor/?.lua"
package.cpath = ""
local ui, grid = require("ui"), require("grid")
local terminal, surface = require("terminal"), require("surface")

local function read(path)
  local f <close> = assert(io.open(dir .. path, "rb"))
  return f:read("a")
end
local function parse(source)
  local app, err = ui.parse(source)
  if err then error(("%s @byte %d"):format(err.code, err.offset)) end
  return app
end
local function rejects(source, code, offset)
  local app, err = ui.parse(source)
  assert(not app and err.code == code, err and err.code or "accepted")
  assert(offset == nil or offset == err.offset, err.offset)
end

-- IEEE CRC-32 over every output byte, including padding, escape sequences
-- and the unused X byte. Expected values cross-checked with Python zlib.
local function crc(s)
  local value = 0xffffffff
  for i=1,#s do
    value = value ~ s:byte(i)
    for _=1,8 do
      value = (value >> 1) ~ ((value & 1) == 1 and 0xedb88320 or 0)
    end
  end
  return value ~ 0xffffffff
end
assert(crc("123456789") == 0xcbf43926)
local atlas = read("../assets/fonts/terminal/regular.atlas")
local function sample(name, ascii_crc, ansi_crc, frame_crc)
  local app = parse(read("samples/" .. name .. ".oui"))
  local wide = grid.new(app, 48, 14)
  local plain, color = terminal.render(wide, true), terminal.render(wide)
  local pixels = surface.render(grid.new(app, 32, 9), atlas)
  assert(#plain == 49*14 and not plain:find("[^ -~\n]") and crc(plain) == ascii_crc)
  assert(color:find("\27[38;2;",1,true) and color:find("┌",1,true) and crc(color) == ansi_crc)
  assert(#pixels == 144*1024 and crc(pixels) == frame_crc)
  assert(pixels:sub(1,4) == "\x33\x2f\x17\x00")
  print(("%s  ASCII %08x  ANSI %08x  XRGB %08x (%d bytes)"):format(
    name, crc(plain), crc(color), crc(pixels), #pixels))
  return wide
end
local practice = sample("practice", 0xe4cbd587, 0x872ee6ac, 0x7a7c0130)
local reading = sample("reading", 0x5b5bf784, 0x52a7aed4, 0x179a7473)
local function keys(view, s)
  local pos = 0
  local input = {read=function()
    pos = pos + 1
    if pos <= #s then return s:sub(pos,pos) end
  end}
  while true do
    local key = terminal.read(input)
    if key == "quit" then break end
    assert(view:key(key))
  end
  return terminal.render(view, true)
end

local edited = keys(practice, "X\127!\t\r\27[B\r")
assert(edited:find("Wall jumps!  /  5 reps",1,true))
assert(edited:find("Warm up first",1,true))
local reset = keys(practice, "\t\r\27[Z\27[A\27[A")
assert(crc(reset) == 0xe4cbd587)
assert(keys(reading, "!\t\r"):find("Reading Orbit!",1,true))
assert(keys(reading, "\r"):find("Pages: 44",1,true))
local small = grid.new(reading.session, 32, 9)
assert(keys(small, "\27[6~"):find("choose a chapter",1,true))
assert(keys(small, "\27[5~"):find("Reading list",1,true))
local injected = grid.new(parse([[root = Text("\u001b[2J")]]), 32, 9)
assert(not terminal.render(injected):find("\27[2J",1,true))
print("keyboard, state, actions, paging and control-byte filtering passed")

rejects(read("samples/broken.oui"), "unexpected-token", 30)
rejects('root = Text("cut', "unterminated-statement", 12)
rejects('root = Text("cut"', "unterminated-statement", 17)
rejects('root = Text("é", %)', "unexpected-token", 18)
rejects('root = Invented()', "unknown-component", 7)
rejects('root = Text()', "wrong-arity", 7)
rejects('root = Button("x", @Shell())', "unknown-action", 19)
print("broken.oui  unexpected-token @byte 30")

local root = 'root = Text("ok")'
local full = root .. (" "):rep(32768-#root)
parse(full)
rejects(full.." ", "budget-exceeded", 32768)
parse(("v=1\n"):rep(255)..root)
rejects(("v=1\n"):rep(256)..root, "budget-exceeded", 1024)
local function nested(n) return "root=Text("..("!"):rep(n).."true)" end
parse(nested(22))
rejects(nested(23), "budget-exceeded")
-- 8 * (1 array + 254 literals) + 6 literals + Text and its argument.
local nodes = ("x=["..("1,"):rep(253).."1]\n"):rep(8)..("y=0\n"):rep(6)
parse(nodes..root)
rejects(nodes.."z=0\n"..root, "budget-exceeded")
rejects("root=Text("..("1+"):rep(260).."1)", "budget-exceeded")
rejects("root=Column([root])", "budget-exceeded")
local dag = 'a=Text("x")\nb=Column([a,a,a,a,a,a,a,a])\nc=Column([b,b,b,b,b,b,b,b])\n'
rejects(dag.."d=Column([c,c,c,c,c,c,c,c])\nroot=Column([d,d,d,d])", "budget-exceeded")
print("budgets passed  32768 bytes / 256 statements / depth 24 / 2048 nodes / 512 tokens, cycles and DAGs")
