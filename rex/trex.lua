-- trex for Rex: the actions that start, list, settle, and reopen threads,
-- and the panels of a session. Load it from init.lua:
--
--   local trex = dofile(os.getenv("HOME") .. "/code/trex/rex/trex.lua")
--   trex.setup{ prefix = "ctrl+f" }
--
-- setup defines the actions, which are in the command palette under
-- "Thread:". With `prefix`, it also binds the suggested keys behind that
-- key. Without it, no key is bound: bind the actions yourself with rex.bind.
-- The README lists the actions and the keys.
--
-- trex does the work; this file asks the questions and shows the session. A
-- thread lives on one machine, and trex knows only its own machine. So each
-- action runs trex on the machine it is about: the one with the focused
-- session, or the one picked. init.lua runs on the app's machine, so trex on
-- another machine runs in a terminal that is in no window, and its screen is
-- read back.

local T = {}

local SHELL = "com.superlogical.terminal.shell"
local HOME = os.getenv("HOME") or ""
local LOCAL_NAME = "this Mac"

-- The server's PATH does not include the rex CLI.
local REX = "rex"
for _, path in ipairs({
  HOME .. "/.local/bin/rex",
  "/Applications/Rex.app/Contents/Helpers/Rex Server.rex/Contents/MacOS/rex",
  HOME .. "/Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex",
}) do
  local f = io.open(path, "r")
  if f then
    f:close()
    REX = path
    break
  end
end

-- A screen keeps no tabs, so the fields of a line are parted by SEP instead.
local SEP = " @@ "

-- The id of the "No project" item. No project has a tab in its id.
local NO_PROJECT = "none"

-- Runs trex with the script's arguments. The server's PATH has no trex, and
-- no rex or claude for trex to call.
local TREX = [[
PATH="$HOME/.local/bin:$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"; export PATH
tab=$(printf '\t')
if command -v trex >/dev/null; then
  { trex "$@" 2>&1 || echo "@@failed"; } | sed "s/$tab/ @@ /g"
else
  echo "trex is not installed"; echo "@@failed"
fi]]

-- Rex for Mac runs init.lua on the app's own machine, even when the focused
-- session is on another one. rex.call goes to the server of the focused
-- session, so the app's own server is then out of reach from Lua, and calls
-- to it go through the rex CLI.
--
-- Replaced in tests, which run as a script and have no app.
T.call_focused = function(method, args)
  return rex.call(method, args)
end
T.call_server = function(server, method, args)
  return rex.server(server).call(method, args)
end
T.call_local = function(method, args)
  local argv = { REX, "api", "call", method }
  if args ~= nil and next(args) ~= nil then
    argv[#argv + 1] = rex.json.encode(args)
  end
  local r, err = rex.exec(argv, { timeout = 10 })
  if r == nil then
    return nil, err
  end
  if not r.ok then
    return nil, (r.stderr ~= "" and r.stderr or r.stdout)
  end
  return rex.json.decode(r.stdout)
end

-- The machines to offer, the one with the focused session first.
local function hosts(ctx)
  local list = { { key = "", name = LOCAL_NAME } }
  for _, name in ipairs(rex.servers()) do
    local host = { key = name, name = name, server = name }
    if name == ctx.server then
      table.insert(list, 1, host)
    else
      list[#list + 1] = host
    end
  end
  return list
end

-- Calls `method` on the server of `host`.
local function api(ctx, host, method, args)
  if host.server == ctx.server then
    return T.call_focused(method, args or {})
  end
  if host.server == nil then
    return T.call_local(method, args)
  end
  return T.call_server(host.server, method, args or {})
end

-- The screen of a terminal on another machine, once `done` is on it.
local function read_screen(ctx, host, block, done, seconds)
  for _ = 1, seconds * 10 do
    local out = api(ctx, host, "block.method", {
      session_id = block.session_id,
      block_id = block.block_id,
      method = "format",
      args = { trim = true, unwrap = true },
    })
    if out and out.content and out.content:find(done, 1, true) then
      return out.content
    end
    rex.exec({ "sleep", "0.1" })
  end
  return nil
end

-- Runs trex on `host` with `argv` and returns the lines it printed. A trex
-- that fails, or is not there, is an error with what it printed. `closing` is
-- a session that the command closes, so the command must not run in it.
local function trex(ctx, host, argv, seconds, closing)
  seconds = seconds or 15
  local wrapped = "echo @@begin; " .. TREX .. "\necho @@end"
  local text
  if host.server == nil then
    local r, err = rex.exec({ "sh", "-c", wrapped, "sh", unpack(argv) }, { timeout = seconds })
    if r == nil then
      error("trex: " .. tostring(err), 0)
    end
    text = r.stdout
  else
    local list, err = api(ctx, host, "session.list")
    local first
    for _, s in ipairs(list and list.sessions or {}) do
      if s.session_id ~= closing then
        first = s
        break
      end
    end
    if first == nil then
      local why = err or (closing and "no other session to run in") or "no session to run in"
      error(("trex on %s: %s"):format(host.name, tostring(why)), 0)
    end
    -- The sleep keeps the terminal open until its screen is read.
    local function new_block()
      return api(ctx, host, "session.new_block", {
        session_id = first.session_id,
        flavor = SHELL,
        label = "trex",
        options = { shell = "none", command = { "sh", "-c", wrapped .. "; sleep 30", "sh", unpack(argv) } },
      })
    end
    local made, merr = new_block()
    -- The server refuses a connection that is not attached to the session,
    -- which is the case for a session the app does not show.
    local attached = false
    if made == nil and api(ctx, host, "session.attach", { session_id = first.session_id }) then
      attached = true
      made, merr = new_block()
    end
    if made == nil then
      error(("trex on %s: %s"):format(host.name, tostring(merr)), 0)
    end
    local block = { session_id = first.session_id, block_id = made.block_id }
    text = read_screen(ctx, host, block, "\n@@end", seconds)
    api(ctx, host, "block.close", block)
    if attached then
      api(ctx, host, "session.detach", { session_id = first.session_id })
    end
    if text == nil then
      error(("trex on %s did not finish in %d seconds"):format(host.name, seconds), 0)
    end
  end
  local lines, inside, failed = {}, false, false
  for raw in (text .. "\n"):gmatch("([^\n]*)\n") do
    local line = (raw:gsub("\r$", ""))
    if line == "@@end" then
      break
    elseif line == "@@begin" then
      inside = true
    elseif line == "@@failed" then
      failed = true
    elseif inside then
      lines[#lines + 1] = line
    end
  end
  if failed then
    local where = host.server and (" on " .. host.name) or ""
    error((table.concat(lines, " "):gsub("^trex: ", "trex" .. where .. ": ", 1):gsub("^trex is not installed$", "trex is not installed" .. where)), 0)
  end
  return lines
end

-- The fields of a line trex printed. A screen drops the spaces at the end of
-- a line, so a last field that is empty comes back as SEP cut short.
local function fields(line)
  local list, at = {}, 1
  line = line .. " "
  while true do
    local from, to = line:find(SEP, at, true)
    if from == nil then
      list[#list + 1] = (line:sub(at):gsub("%s+$", ""))
      return list
    end
    list[#list + 1] = line:sub(at, from - 1)
    at = to + 1
  end
end
T.fields = fields

local function pick_host(ctx)
  local list = hosts(ctx)
  if #list == 1 then
    return list[1]
  end
  local items, map = {}, {}
  for _, host in ipairs(list) do
    -- An item's id cannot be empty, and the key of this Mac is.
    local id = "host:" .. host.key
    items[#items + 1] = { id = id, title = host.name, icon = "server" }
    map[id] = host
  end
  local picked = rex.ui.pick{ title = "New thread: on which machine?", items = items }
  return picked and map[picked]
end

-- Asks for the project. Returns its name and path, or "" and nil for a
-- thread with no project; nothing when the question is cancelled.
local function pick_project(ctx, host)
  local items = {}
  for _, line in ipairs(trex(ctx, host, { "projects" })) do
    local f = fields(line)
    items[#items + 1] = { id = f[1] .. "\t" .. f[2], title = f[1], subtitle = f[2], icon = "folder" }
  end
  items[#items + 1] = { id = NO_PROJECT, title = "No project", subtitle = "a scratch folder", icon = "document" }
  local picked = rex.ui.pick{
    title = "New thread: project" .. (host.server and (" on " .. host.name) or ""),
    placeholder = "Filter projects",
    items = items,
  }
  if picked == nil then
    return nil
  end
  if picked == NO_PROJECT then
    return "", nil
  end
  return picked:match("^(.-)\t(.+)$")
end

-- Asks for each setting of a new thread, each starting at its default.
-- Returns the flags for `trex new`, or nil when a question is cancelled.
local function pick_settings(ctx, host, name)
  local defaults, offers = {}, {}
  local argv = name ~= "" and { "options", "--project", name } or { "options" }
  for _, line in ipairs(trex(ctx, host, argv)) do
    local f = fields(line)
    if f[1] == "offer" then
      offers[#offers + 1] = { id = f[2], subtitle = f[3] ~= "" and f[3] or nil }
    else
      defaults[f[1]] = f[2] or ""
    end
  end
  local flags = {}

  if name ~= "" then
    local other = defaults.workspace == "worktree" and "checkout" or "worktree"
    local about = { worktree = "its own worktree and branch", checkout = "the project's main checkout" }
    local workspace = rex.ui.pick{
      title = "New thread: workspace",
      items = {
        { id = defaults.workspace, subtitle = about[defaults.workspace], icon = "branch" },
        { id = other, subtitle = about[other], icon = "branch" },
      },
    }
    if workspace == nil then
      return nil
    end
    flags[#flags + 1] = "--workspace"
    flags[#flags + 1] = workspace
    if workspace == "worktree" then
      local base = rex.ui.input{
        title = "New thread: base branch",
        placeholder = "empty for the remote's default branch",
        value = defaults.base,
      }
      if base == nil then
        return nil
      end
      base = (base:gsub("^%s+", ""):gsub("%s+$", ""))
      if base ~= "" then
        flags[#flags + 1] = "--base"
        flags[#flags + 1] = base
      end
    end
  end

  -- Grouped by agent, the agent of the default first. In each group the
  -- agent alone comes first, which is its own default model, then its
  -- models. Typed text is a model too.
  local NAMES = { claude = "Claude Code", codex = "Codex", pi = "Pi" }
  local agents, groups, seen = {}, {}, {}
  local function add(id, subtitle)
    if seen[id] then
      return
    end
    seen[id] = true
    local agent = id:match("^[^/]+")
    if groups[agent] == nil then
      agents[#agents + 1], groups[agent] = agent, { models = {} }
    end
    if id == agent then
      groups[agent].alone = true
    else
      local list = groups[agent].models
      list[#list + 1] = { id = id, subtitle = subtitle }
    end
  end
  add(defaults.model)
  for _, offer in ipairs(offers) do
    add(offer.id, offer.subtitle)
  end
  local items = {}
  for _, agent in ipairs(agents) do
    local name = NAMES[agent] or agent
    items[#items + 1] = {
      id = agent,
      title = name .. " (default)",
      subtitle = "the model " .. name .. " is set to use",
      detail = agent == defaults.model and "your default" or nil,
      icon = "star",
    }
    for _, model in ipairs(groups[agent].models) do
      items[#items + 1] = {
        id = model.id,
        title = model.id:sub(#agent + 2),
        subtitle = model.subtitle or name,
        detail = model.id == defaults.model and "your default" or nil,
      }
    end
  end
  local model = rex.ui.pick{
    title = "New thread: model",
    placeholder = "agent/model, or claude, codex, pi",
    items = items,
    allow_other = true,
  }
  if model == nil then
    return nil
  end
  if type(model) == "table" then
    model = model.text
  end
  flags[#flags + 1] = "--model"
  flags[#flags + 1] = model
  return flags
end

-- This app's client ID on `host`. The app has the same label on every
-- server, and its ID on the local server is ctx.client_id.
local function client_on(ctx, host)
  local mine, err = api(ctx, { server = nil }, "client.list", { kinds = { "app" } })
  if mine == nil then
    return nil, err
  end
  local label
  for _, c in ipairs(mine.clients or {}) do
    if c.client_id == ctx.client_id then
      label = c.info and c.info.label
    end
  end
  if label == nil then
    return nil, "this app has no label"
  end
  local theirs, terr = api(ctx, host, "client.list", { kinds = { "app" } })
  if theirs == nil then
    return nil, terr
  end
  local found, count = nil, 0
  for _, c in ipairs(theirs.clients or {}) do
    if c.info and c.info.label == label and c.connection_state ~= "lost" then
      found, count = c.client_id, count + 1
    end
  end
  if count ~= 1 then
    return nil, ("%d apps labelled %s are connected"):format(count, label)
  end
  return found
end

-- Shows a session in the app that ran the action. A queued session.select
-- finds only sessions on the app's own machine. For a session on another
-- machine, that machine must send the request.
T.select = function(ctx, host, label, session_id)
  local args = { session_id = session_id }
  if host.server == nil then
    rex.client.queue("session.select", args)
    return
  end
  local me, err = client_on(ctx, host)
  local done
  if me ~= nil then
    done, err = api(ctx, host, "client.perform", { client_id = me, action = "session.select", args = args })
  end
  if done == nil then
    error(("The thread %s is on %s, but the app could not go to it: %s"):format(label, host.name, tostring(err)), 0)
  end
end

-- Shows the session trex opened. `line` is what trex printed: the thread's
-- ID, its workspace, and its session.
local function show(ctx, host, line)
  local f = fields(line)
  if f[3] == nil or f[3] == "" then
    error("trex did not name the session of " .. tostring(f[1]), 0)
  end
  T.select(ctx, host, f[1], f[3])
end

-- Starts a thread. With `ask_all`, every setting is asked for; without, the
-- thread is on the machine of the focused session with the config's defaults.
function T.new(ctx, ask_all)
  local host = ask_all and pick_host(ctx) or hosts(ctx)[1]
  if host == nil then
    return
  end
  local name, path = pick_project(ctx, host)
  if name == nil then
    return
  end
  local flags = {}
  if ask_all then
    flags = pick_settings(ctx, host, name)
    if flags == nil then
      return
    end
  end
  local text = rex.ui.input{
    title = "New thread" .. (name ~= "" and (" in " .. name) or ""),
    placeholder = "a-name, or what you want done; empty for an untitled thread",
    confirm = "Start thread",
  }
  if text == nil then
    return
  end
  text = (text:gsub("^%s+", ""):gsub("%s+$", ""))

  local argv = { "new" }
  if path then
    argv[#argv + 1] = "--project"
    argv[#argv + 1] = path
  else
    argv[#argv + 1] = "--no-project"
  end
  for _, flag in ipairs(flags) do
    argv[#argv + 1] = flag
  end
  -- One word is the thread's name. More is the agent's first message, and
  -- trex names the thread from it. Nothing is an untitled thread, whose
  -- agent waits.
  if text == "" then
    -- trex is told nothing.
  elseif text:find("%s") then
    argv[#argv + 1] = "--"
    argv[#argv + 1] = text
  else
    argv[#argv + 1] = "--name"
    argv[#argv + 1] = text
  end
  local lines = trex(ctx, host, argv, 60)
  show(ctx, host, lines[#lines])
end

-- Starts a thread from one of your open Linear issues, on the machine of the
-- focused session. The thread gets the issue's branch name, and the agent
-- starts on the issue's title and description.
function T.new_from_issue(ctx)
  local host = hosts(ctx)[1]
  local items = {}
  for _, line in ipairs(trex(ctx, host, { "issues", "--porcelain" }, 30)) do
    local f = fields(line)
    items[#items + 1] = { id = f[1], title = f[3], subtitle = f[1] .. " · " .. (f[4] or ""), detail = f[2], icon = "tag" }
  end
  local issue = rex.ui.pick{
    title = "New thread: Linear issue",
    placeholder = "Filter your open issues",
    items = items,
  }
  if issue == nil then
    return
  end
  local name, path = pick_project(ctx, host)
  if name == nil then
    return
  end
  local argv = { "new", "--issue", issue }
  if path then
    argv[#argv + 1] = "--project"
    argv[#argv + 1] = path
  else
    argv[#argv + 1] = "--no-project"
  end
  local lines = trex(ctx, host, argv, 60)
  show(ctx, host, lines[#lines])
end

-- What the picker shows beside a thread, by its state.
local STATES = {
  attn = { icon = "star", word = "attn" },
  working = { icon = "clock", word = "working" },
  settled = { icon = "document", word = "settled" },
}

-- Picks a thread from every machine and goes to its session. A settled
-- thread's session is opened again. With `only`, the name of a state, only
-- threads in that state are listed. trex lists threads that need attention
-- first.
function T.pick(ctx, only)
  local list = hosts(ctx)
  local items, map, failures = {}, {}, {}
  for _, host in ipairs(list) do
    local ok, lines = pcall(trex, ctx, host, { "list", "--porcelain" })
    if not ok then
      failures[#failures + 1] = host.name .. ": " .. tostring(lines)
    else
      map[host.key] = host
      for _, line in ipairs(lines) do
        local f = fields(line)
        local state = STATES[f[1]]
        if state and (only == nil or f[1] == only) then
          local detail = only and f[3] or state.word
          -- The thread's ID, then its issue and pull request when it has them.
          -- Then what its agent said last.
          local subtitle = f[2]
          for _, link in ipairs({ f[5], f[6], f[7] or "" }) do
            if link ~= "" then
              subtitle = subtitle .. " · " .. link
            end
          end
          items[#items + 1] = {
            id = host.key .. "\t" .. f[2],
            title = f[4] ~= "" and f[4] or f[2],
            subtitle = subtitle,
            detail = #list > 1 and (detail .. " · " .. host.name) or detail,
            icon = state.icon,
          }
        end
      end
    end
  end
  if next(map) == nil then
    error(table.concat(failures, "; "), 0)
  end
  -- One machine that fails does not hide the threads of the rest.
  for _, failure in ipairs(failures) do
    rex.log("warn", "trex_threads: " .. failure)
  end
  local picked = rex.ui.pick{
    title = only and ("Threads: " .. only) or "Threads",
    placeholder = only and ("Filter " .. only .. " threads") or "Filter threads",
    items = items,
  }
  if picked == nil then
    return
  end
  local key, id = picked:match("^(.-)\t(.+)$")
  local lines = trex(ctx, map[key], { "reopen", id })
  show(ctx, map[key], lines[#lines])
end

-- Settles the thread of the focused session.
-- The schedules the "new automation" menu offers. Any other is typed.
local SCHEDULES = {
  { id = "weekdays 09:00", title = "Weekdays at 09:00" },
  { id = "daily 09:00", title = "Every day at 09:00" },
  { id = "hourly", title = "Every hour" },
  { id = "every 30m", title = "Every 30 minutes" },
  { id = "mon 09:00", title = "Mondays at 09:00" },
}

-- Asks for a new automation's parts and makes it on `host`.
local function new_automation(ctx, host)
  local name = rex.ui.input{
    title = "New automation: name",
    placeholder = "lowercase letters, digits, and dashes, such as pr-triage",
    confirm = "Next",
  }
  if name == nil then
    return
  end
  name = (name:gsub("^%s+", ""):gsub("%s+$", ""):lower():gsub("[%s_]+", "-"))
  if name == "" then
    return
  end
  local project, path = pick_project(ctx, host)
  if project == nil then
    return
  end
  local schedule = rex.ui.pick{
    title = "New automation: schedule",
    placeholder = "Or type one: every 2h, hourly :15, daily 17:30, mon,thu 14:30",
    items = SCHEDULES,
    allow_other = true,
  }
  if schedule == nil then
    return
  end
  local thread = rex.ui.pick{
    title = "New automation: each run",
    items = {
      { id = "new", title = "A new thread each run", subtitle = "named after the automation and the day" },
      { id = "continue", title = "One thread for every run", subtitle = "each run sends the prompt to the same conversation" },
    },
  }
  if thread == nil then
    return
  end
  local prompt = rex.ui.input{
    title = "New automation: prompt",
    placeholder = "What the agent is told at each run",
    confirm = "Create",
  }
  if prompt == nil or prompt:gsub("%s", "") == "" then
    return
  end
  local argv = { "automation", "new", name, "--schedule", schedule, "--prompt", prompt }
  if path then
    argv[#argv + 1] = "--project"
    argv[#argv + 1] = path
  end
  if thread == "continue" then
    argv[#argv + 1] = "--continue"
  end
  trex(ctx, host, argv, 30)
end

-- The automations menu: make one, or pick one to run now, enable, disable,
-- or delete. It is about the machine of the focused session.
function T.automations(ctx)
  local host = hosts(ctx)[1]
  local items, known = {
    { id = "+new", title = "New automation…", subtitle = "on " .. host.name, icon = "plus" },
  }, {}
  for _, line in ipairs(trex(ctx, host, { "automation", "list" })) do
    local f = fields(line)
    known[f[1]] = { state = f[4], from = f[6] }
    items[#items + 1] = {
      id = f[1],
      title = f[1],
      subtitle = f[2] .. " · " .. f[3] .. " · last run: " .. f[5],
      detail = f[4],
      icon = "clock",
    }
  end
  local name = rex.ui.pick{ title = "Automations", placeholder = "Filter automations", items = items }
  if name == nil then
    return
  end
  if name == "+new" then
    return new_automation(ctx, host)
  end
  local actions = { { id = "run", title = "Run now", subtitle = "Start a run and go to its thread" } }
  if known[name].state == "disabled" then
    actions[#actions + 1] = { id = "enable", title = "Enable", subtitle = "Run on schedule again" }
  else
    actions[#actions + 1] = { id = "disable", title = "Disable", subtitle = "Skip the scheduled runs on " .. host.name }
  end
  if known[name].from == "config" then
    actions[#actions + 1] = { id = "config", title = "Defined in the config file", subtitle = "Delete it there, then run trex install" }
  else
    actions[#actions + 1] = { id = "delete", title = "Delete", subtitle = "Its threads stay" }
  end
  local what = rex.ui.pick{ title = "Automation: " .. name, items = actions }
  if what == nil or what == "config" then
    return
  end
  if what == "delete" then
    local sure = rex.ui.pick{
      title = "Delete the automation " .. name .. "?",
      items = { { id = "no", title = "Keep it" }, { id = "yes", title = "Delete it" } },
    }
    if sure ~= "yes" then
      return
    end
  end
  local lines = trex(ctx, host, { "automation", what, name }, 60)
  if what == "run" then
    show(ctx, host, lines[#lines])
  end
end

function T.settle(ctx)
  trex(ctx, hosts(ctx)[1], { "settle", "--session", ctx.session_id }, nil, ctx.session_id)
end

-- Deletes a settled thread picked from every machine: its worktree, its
-- branch, and its record. trex refuses when work would be lost, and then
-- the question is asked again with what is at risk.
function T.delete(ctx)
  local list = hosts(ctx)
  local items, map = {}, {}
  for _, host in ipairs(list) do
    local ok, lines = pcall(trex, ctx, host, { "list", "settled", "--porcelain" })
    if ok then
      map[host.key] = host
      for _, line in ipairs(lines) do
        local f = fields(line)
        items[#items + 1] = {
          id = host.key .. "\t" .. f[2],
          title = f[4] ~= "" and f[4] or f[2],
          subtitle = f[2],
          detail = #list > 1 and host.name or nil,
          icon = "document",
        }
      end
    end
  end
  local picked = rex.ui.pick{
    title = "Delete thread",
    placeholder = "Filter settled threads",
    confirm = "Delete",
    items = items,
  }
  if picked == nil then
    return
  end
  local key, id = picked:match("^(.-)\t(.+)$")
  local ok, err = pcall(trex, ctx, map[key], { "clean", id }, 30)
  if ok then
    return
  end
  local risk = tostring(err):match("^(.*); pass %-%-force")
  if risk == nil then
    error(err, 0)
  end
  local answer = rex.ui.pick{
    title = "Work would be lost",
    items = {
      { id = "keep", title = "Keep the thread", subtitle = risk },
      { id = "force", title = "Delete it anyway", subtitle = "The work cannot be recovered" },
    },
  }
  if answer == "force" then
    trex(ctx, map[key], { "clean", id, "--force" }, 30)
  end
end

-- The tabs a session can gain on demand, by label.
-- A panel's value is the options of its terminal. `command` runs through
-- your login shell. setup{ panels = { ... } } replaces or adds panels.
local PANELS = {
  shell = {},
  files = { command = { "sh", "-c", 'exec "${EDITOR:-vi}"' } },
  git = { command = { "lazygit" } },
}

-- Goes to the tab labelled `name` in the focused session, and makes it when
-- it is missing. A new tab starts where the session's first tab works: for a
-- thread, its workspace. This works in any session, thread or not.
function T.panel(ctx, name)
  local view, err = rex.session.view{}
  if view == nil then
    error(err, 0)
  end
  for _, window in ipairs(view.windows or {}) do
    if window.label == name then
      rex.session.focus_window{ window_id = window.window_id }
      return
    end
  end
  local options = {}
  if PANELS[name] == nil then
    error("trex has no panel named " .. tostring(name), 0)
  end
  for key, value in pairs(PANELS[name]) do
    options[key] = value
  end
  local first = view.windows and view.windows[1]
  -- The folder of the program in the first tab, or of a shell above it.
  local process = rex.block.call("com.superlogical.terminal", "process", {
    block_id = first and first.focused_block_id or ctx.block_id,
  }) or {}
  local cwd = process.foreground and process.foreground.cwd
  for _, ancestor in ipairs(process.ancestors or {}) do
    cwd = cwd or ancestor.cwd
  end
  if cwd then
    options.cwd = cwd
  end
  local made, merr = rex.session.new_window{
    window_label = name,
    layout = rex.layout.block{ flavor = SHELL, options = options },
  }
  if made == nil then
    error(merr, 0)
  end
end

-- The suggested keys, each pressed after the prefix.
T.keys = {
  n = "trex_new",
  o = "trex_new_options",
  i = "trex_new_issue",
  t = "trex_threads",
  a = "trex_threads_attn",
  w = "trex_threads_working",
  s = "trex_threads_settled",
  d = "trex_settle",
  x = "trex_delete",
  r = "trex_automations",
  g = "trex_panel_git",
  e = "trex_panel_files",
  enter = "trex_panel_shell",
}

-- Defines the actions. `opts` is optional:
--   prefix  a key, such as "ctrl+f": bind the suggested keys behind it
--   panels  a table of panels to add or replace, by label
function T.setup(opts)
  opts = opts or {}
  for name, panel in pairs(opts.panels or {}) do
    PANELS[name] = panel
  end
  rex.action{
    name = "trex_new",
    title = "Thread: New…",
    run = function(ctx)
      T.new(ctx, false)
    end,
  }
  rex.action{
    name = "trex_new_issue",
    title = "Thread: New from Linear Issue…",
    run = function(ctx)
      T.new_from_issue(ctx)
    end,
  }
  rex.action{
    name = "trex_new_options",
    title = "Thread: New with Options…",
    run = function(ctx)
      T.new(ctx, true)
    end,
  }
  for _, state in ipairs({ "attn", "working", "settled" }) do
    rex.action{
      name = "trex_threads_" .. state,
      title = "Thread: List " .. state .. "…",
      run = function(ctx)
        T.pick(ctx, state)
      end,
    }
  end
  rex.action{
    name = "trex_threads",
    title = "Thread: Go to…",
    run = function(ctx)
      T.pick(ctx, nil)
    end,
  }
  local panel_names = {}
  for name in pairs(PANELS) do
    panel_names[#panel_names + 1] = name
  end
  table.sort(panel_names)
  for _, name in ipairs(panel_names) do
    rex.action{
      name = "trex_panel_" .. name,
      title = "Thread: Panel " .. name,
      run = function(ctx)
        T.panel(ctx, name)
      end,
    }
  end
  rex.action{
    name = "trex_delete",
    title = "Thread: Delete…",
    run = function(ctx)
      T.delete(ctx)
    end,
  }
  rex.action{
    name = "trex_automations",
    title = "Thread: Automations…",
    run = function(ctx)
      T.automations(ctx)
    end,
  }
  rex.action{
    name = "trex_settle",
    title = "Thread: Settle",
    run = function(ctx)
      T.settle(ctx)
    end,
  }
  if opts.prefix then
    for key, action in pairs(T.keys) do
      rex.bind(opts.prefix .. ">" .. key, action)
    end
  end
end

-- For tests, which run as a script with no app to ask.
T.trex = trex
T.hosts = hosts

return T
