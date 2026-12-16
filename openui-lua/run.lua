local dir = arg[0]:match("^(.*/)") or "./"
package.path = dir .. "?.lua;" .. dir .. "vendor/?.lua"
local ui, grid = require("ui"), require("grid")
local terminal = require("terminal")
local mode = arg[2] or "--ansi"
local function read(path, limit)
  local f <close> = assert(io.open(path, "rb"))
  return f:read(limit) or ""
end
local function check(value, err)
  if not value then
    io.stderr:write(("%s @byte %d\n"):format(err.code, err.offset))
    os.exit(1, true)
  end
  return value
end

if not arg[1] or not ({["--ansi"]=true, ["--ascii"]=true, ["--surface"]=true, ["--interactive"]=true})[mode] then
  io.stderr:write("usage: lua run.lua FILE.oui [--ansi|--ascii|--surface|--interactive]\n")
  os.exit(2)
end
local app = check(ui.parse(read(arg[1], ui.limits.bytes+1)))
if mode == "--surface" then
  local atlas = read(dir .. "../assets/fonts/terminal/regular.atlas", 95*128+1)
  io.write(require("surface").render(grid.new(app, 32, 9), atlas))
elseif mode == "--interactive" then
  -- The shell sets single-key tty mode and restores it, even on interruption.
  local view = grid.new(app, 48, 14)
  while true do
    io.write("\27[H", terminal.render(view), "Tab focus   Enter act   PgUp/Dn   Ctrl-Q exit")
    io.flush()
    local key = terminal.read(io.stdin)
    if key == "quit" then break end
    check(view:key(key))
  end
else
  io.write(terminal.render(grid.new(app, 48, 14), mode == "--ascii"))
end
