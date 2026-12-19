-- Free-state samples on the Lua host: Pomodoro and Time ledger.
-- Kept separate from test.lua so the pinned framebuffer hashes there stay untouched.
local dir = arg[0]:match("^(.*/)") or "./"
package.path = dir .. "?.lua;" .. dir .. "vendor/?.lua"
local ui, grid = require("ui"), require("grid")
local terminal = require("terminal")

local function read(path)
  local f <close> = assert(io.open(dir .. path, "rb"))
  return f:read("a")
end
local function view(name, w, h)
  local app, err = ui.parse(read("samples/" .. name .. ".oui"))
  if not app then error(("%s @byte %d"):format(err.code, err.offset)) end
  return grid.new(app, w, h)
end
local function keys(v, s)
  local pos = 0
  local input = {read=function()
    pos = pos + 1
    if pos <= #s then return s:sub(pos, pos) end
  end}
  while true do
    local key = terminal.read(input)
    if key == "quit" then break end
    assert(v:key(key))
  end
  return terminal.render(v, true)
end

-- Pomodoro controls: 1 Block field, 2 Tick 5 min, 3 Start/Pause, 4 Lap, 5 Restart.
local function pomodoro()
  local v = view("pomodoro", 48, 14)
  local fresh = terminal.render(v, true)
  assert(fresh:find("Elapsed: 0:00", 1, true) and fresh:find("Remaining: 25:00", 1, true))
  assert(fresh:find("Ready", 1, true))
  -- Each Tick adds five minutes; the progress bar follows the clock.
  local ticked = keys(v, "\t\r\r\r") -- field -> Tick, then three presses
  assert(ticked:find("Elapsed: 15:00", 1, true) and ticked:find("Remaining: 10:00", 1, true))
  assert(ticked:find("############---------  60%", 1, true))
  -- Lap records the current clock in the Block field and counts laps.
  local lapped = keys(v, "\t\t\r")
  assert(lapped:find("Block: 15:00 marked", 1, true) and lapped:find("1 laps logged", 1, true))
  -- Restart returns the elapsed time to the start of the block.
  local restarted = keys(v, "\t\r")
  assert(restarted:find("Elapsed: 0:00", 1, true) and restarted:find("0 laps logged", 1, true))
  assert(restarted:find("Remaining: 25:00", 1, true))

  -- Start flips to Focusing; Pause holds the remaining time.
  local sv = view("pomodoro", 48, 14)
  local started = keys(sv, "\t\t\r") -- field -> Tick -> Start -> Enter
  assert(started:find("Focusing", 1, true) and started:find("Pause", 1, true))
  local paused = keys(sv, "\r")
  assert(paused:find("Ready", 1, true) and paused:find("Elapsed: 0:00", 1, true))

  -- Three ticks reach 15 minutes; the fourth completes the block because
  -- the tick test reads the incremented value (1200 + 300 >= 1500).
  local cv = view("pomodoro", 48, 14)
  local near = keys(cv, "\t\r\r\r") -- field -> Tick, three presses: 15:00
  assert(near:find("Elapsed: 15:00", 1, true) and near:find("Remaining: 10:00", 1, true))
  local complete = keys(cv, "\r") -- fourth press finishes the block
  assert(complete:find("Complete", 1, true) and complete:find("Remaining: 0:00", 1, true))
  assert(complete:find("Elapsed: 25:00", 1, true))
  local done = keys(cv, "\r") -- Reset block is the first control once complete
  assert(done:find("Elapsed: 0:00", 1, true) and done:find("Ready", 1, true))
  local small = view("pomodoro", 32, 9)
  assert(keys(small, "\t\r\r\r"):find("Elapsed: 15:00", 1, true))
end

-- Time ledger controls: 1 Label, 2 Add 25 min, 3 Keep, 4 Discard, 5 Rate 20, 6 Rate 60, 7 Reset all.
local function ledger()
  local v = view("ledger", 48, 14)
  assert(terminal.render(v, true):find("Total 0 min at 20 per hour", 1, true))
  local added = keys(v, "\t\r\r") -- field -> Add, two presses: 50 running minutes
  assert(added:find("Running: 50 min", 1, true) and added:find("Settled: 0 min", 1, true))
  assert(added:find("###------------------  16%", 1, true))
  assert(added:find("Total 17 min at 20 per hour", 1, true))
  -- Keep settles every running block at the current rate.
  local settled = keys(v, "\t\r") -- Add -> Keep -> Enter
  assert(settled:find("Settled: 17 min", 1, true) and settled:find("Running: 0 min", 1, true))
  -- Reset all returns the initial state.
  local reset = keys(v, "\t\t\t\t\r") -- Keep -> Discard -> Rate 20 -> Rate 60 -> Reset all
  assert(reset:find("Settled: 0 min", 1, true) and reset:find("Running: 0 min", 1, true))
  assert(reset:find("Total 0 min at 20 per hour", 1, true))

  -- Raise the rate first, then add a block: it charges at the new rate.
  local rv = view("ledger", 48, 14)
  local raised = keys(rv, "\t\t\t\t\t\r") -- field -> Rate 60 -> Enter
  assert(raised:find("Total 0 min at 60 per hour", 1, true))
  local charged = keys(rv, "\t\t\t\r") -- Rate 60 -> Reset all -> field -> Add -> Enter
  assert(charged:find("Running: 25 min", 1, true) and charged:find("Total 25 min at 60 per hour", 1, true))
  -- Discard drops the running block and leaves settled time alone.
  local dropped = keys(rv, "\t\t\r") -- Add -> Keep -> Discard -> Enter
  assert(dropped:find("Running: 0 min", 1, true) and dropped:find("Settled: 0 min", 1, true))

  local small = view("ledger", 32, 9)
  assert(keys(small, "\t\r"):find("Time ledger", 1, true))
end

pomodoro()
ledger()
print("pomodoro and ledger samples passed  48x14 and 32x9")
