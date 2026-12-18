-- trex for Rex: the actions that start, list, settle, and reopen threads.
-- Load it from init.lua:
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
-- no rex or claude for trex to call. The folders where the Rex app keeps
-- its CLI go last, for a machine that has no rex in the usual ones.
local TREX = [[
PATH="$HOME/.local/bin:$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
PATH="$PATH:$HOME/Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS"
PATH="$PATH:/Applications/Rex.app/Contents/Helpers/Rex Server.rex/Contents/MacOS"; export PATH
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

-- The machine that a new thread and the routines menu use: the `host` given
-- to setup, when this app knows a machine by that name. Otherwise the
-- machine of the focused session.
local function default_host(ctx)
  local list = hosts(ctx)
  for _, host in ipairs(list) do
    if T.host ~= nil and host.name == T.host then
      return host
    end
  end
  return list[1]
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
      -- Not in the quick terminal either: the terminal would show there.
      if s.session_id ~= closing and s.label ~= "quick-terminal" then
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
  -- The default machine first.
  local first = default_host(ctx)
  for i, host in ipairs(list) do
    if host == first or host.key == first.key then
      table.insert(list, 1, table.remove(list, i))
      break
    end
  end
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
T.select = function(ctx, host, label, session_id, window_id)
  local args = { session_id = session_id, window_id = window_id }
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
  -- A fourth field is the window to show: the home session's own.
  local window = f[4] ~= nil and f[4] ~= "" and f[4] or nil
  T.select(ctx, host, f[1], f[3], window)
end

-- Starts a thread. With `ask_all`, every setting is asked for; without, the
-- thread is on the machine of the focused session with the config's defaults.
function T.new(ctx, ask_all)
  local host = ask_all and pick_host(ctx) or default_host(ctx)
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
  local host = default_host(ctx)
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
-- The routines menu: make one, or pick one to run now, edit, enable,
-- disable, or delete, on the default machine. New and edit open the file
-- in your editor, in a session of its own that closes when you quit.
function T.routines(ctx)
  local host = default_host(ctx)
  local items, state = {
    { id = "+new", title = "New routine…", subtitle = "a file from a template, in your editor", icon = "plus" },
  }, {}
  for _, line in ipairs(trex(ctx, host, { "routine", "list" })) do
    local f = fields(line)
    state[f[1]] = f[4]
    local subtitle = f[2] ~= "" and (f[2] .. " · " .. f[3] .. " · last run: " .. f[5]) or f[6]
    items[#items + 1] = { id = f[1], title = f[1], subtitle = subtitle, detail = f[4], icon = "clock" }
  end
  local name = rex.ui.pick{ title = "Routines", placeholder = "Filter routines", items = items }
  if name == nil then
    return
  end
  if name == "+new" then
    name = rex.ui.input{
      title = "New routine: name",
      placeholder = "lowercase letters, digits, and dashes, such as pr-triage",
      confirm = "Create",
    }
    name = name and (name:gsub("^%s+", ""):gsub("%s+$", ""):lower():gsub("[%s_]+", "-"))
    if name == nil or name == "" then
      return
    end
    local lines = trex(ctx, host, { "routine", "new", name, "--open" }, 30)
    return show(ctx, host, lines[#lines])
  end
  local actions = {
    { id = "run", title = "Run now", subtitle = "Start a run and go to its thread" },
    { id = "edit", title = "Edit", subtitle = "Open its file in your editor" },
  }
  if state[name] == "disabled" then
    actions[#actions + 1] = { id = "enable", title = "Enable", subtitle = "Run on schedule again" }
  else
    actions[#actions + 1] = { id = "disable", title = "Disable", subtitle = "Skip the scheduled runs on " .. host.name }
  end
  actions[#actions + 1] = { id = "delete", title = "Delete", subtitle = "Removes its file. Its threads stay" }
  local what = rex.ui.pick{ title = "Routine: " .. name, items = actions }
  if what == nil then
    return
  end
  if what == "edit" then
    local lines = trex(ctx, host, { "routine", "edit", name, "--open" }, 30)
    return show(ctx, host, lines[#lines])
  end
  if what == "delete" then
    local sure = rex.ui.pick{
      title = "Delete the routine " .. name .. "?",
      items = { { id = "no", title = "Keep it" }, { id = "yes", title = "Delete it" } },
    }
    if sure ~= "yes" then
      return
    end
  end
  local lines = trex(ctx, host, { "routine", what, name }, 60)
  if what == "run" then
    show(ctx, host, lines[#lines])
  end
end

-- Goes to the home session of the machine with the focused session. trex
-- makes the session when there is none.
function T.home(ctx)
  local host = hosts(ctx)[1]
  local lines = trex(ctx, host, { "home" })
  show(ctx, host, lines[#lines])
end

-- Settles the thread of the focused session, and goes to the home session.
-- The home session is made first: trex on another machine runs in a session
-- that stays open, and the thread's session can be the only one there.
function T.settle(ctx)
  local host = hosts(ctx)[1]
  local ok, lines = pcall(trex, ctx, host, { "home" })
  trex(ctx, host, { "settle", "--session", ctx.session_id }, nil, ctx.session_id)
  -- The thread is settled by now, so a jump that fails is not an error.
  if ok then
    pcall(show, ctx, host, lines[#lines])
  end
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

-- Settles and deletes the thread of the focused session, and goes to the
-- home session. When work would be lost, the thread stays open and the
-- question is asked with what is at risk.
function T.delete_current(ctx)
  local host = hosts(ctx)[1]
  local home, lines = pcall(trex, ctx, host, { "home" })
  local argv = { "clean", "--session", ctx.session_id }
  local ok, err = pcall(trex, ctx, host, argv, 30, ctx.session_id)
  if not ok then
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
    if answer ~= "force" then
      return
    end
    argv[#argv + 1] = "--force"
    trex(ctx, host, argv, 30, ctx.session_id)
  end
  if home then
    pcall(show, ctx, host, lines[#lines])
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
  ["shift+d"] = "trex_delete_current",
  h = "trex_home",
  x = "trex_delete",
  r = "trex_routines",
}

-- Defines the actions. `opts` is optional:
--   prefix  a key, such as "ctrl+f": bind the suggested keys behind it
--   host    the machine for new threads and routines: a name from
--           `rex hosts`. Left out, or on that machine itself, it is the
--           machine of the focused session
function T.setup(opts)
  opts = opts or {}
  T.host = opts.host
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
  rex.action{
    name = "trex_delete",
    title = "Thread: Delete…",
    run = function(ctx)
      T.delete(ctx)
    end,
  }
  rex.action{
    name = "trex_routines",
    title = "Thread: Routines…",
    run = function(ctx)
      T.routines(ctx)
    end,
  }
  rex.action{
    name = "trex_delete_current",
    title = "Thread: Delete This Thread",
    run = function(ctx)
      T.delete_current(ctx)
    end,
  }
  rex.action{
    name = "trex_home",
    title = "Thread: Go Home",
    run = function(ctx)
      T.home(ctx)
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
