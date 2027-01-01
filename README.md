<p align="center">
  <img src="assets/icon.png" width="160" alt="trex: a pale tyrannosaurus on a tile in Rex's colours, with one small dinosaur in its mouth and a second one looking up at it">
</p>

<h1 align="center">trex</h1>

<p align="center"><b>One task, one worktree, one agent.</b><br>
Threads for <a href="https://www.superlogical.com/rex">Rex</a>, and a list of the ones that need you.</p>

---

You start five agents on five tasks. An hour later, which one is waiting for
you? trex gives each task a **thread**: its own git worktree, its own Rex
session, and one coding-agent conversation. Then it watches the agents and
sorts the threads for you.

![trex tui showing two threads that need attention, three working, and two settled, with scheduled routines below](assets/threads.png)

Press `?` in `trex tui` to show the shortcuts. Here, the login fix is waiting
for permission. Press `Enter` to open its Rex session.

```console
$ trex list
attn     api/fix-login-redirect   claude  Fix the login redirect loop
attn     web/eng-412-empty-state  claude  Empty state for the reports page
working  api/add-health-check     claude  Add a health check
settled  docs/tidy-readme         claude  tidy-readme
```

| State | Meaning |
| --- | --- |
| **attn** | The agent stopped and it is your move: it finished, asked a question, or needs an approval. |
| **working** | The agent is running. Leave it alone. |
| **settled** | Dealt with for now. The session is closed. The worktree, the branch, and the conversation stay, and `trex reopen` brings them back. |

The model comes from T3 Code's threads. Rex supplies the rest: sessions to
hold each thread, and the agent's status through its
[Program Status Protocol](https://www.superlogical.com/rex/docs/build/program-status.md).
trex puts no hooks in the agent and no wrapper around it. The agent runs in a
plain terminal that you can type in.

## How it works

- **`trex new`** makes a worktree at `~/worktrees/<project>/<slug>` on a new
  branch, and a Rex session labeled `<project>/<slug>` with the agent in its
  first tab, which has the thread's title. Give it a sentence and it names the thread and sends the
  sentence to the agent. Give it a name and the agent waits for you.
- **`trex watch`** reads Rex's event stream and moves each thread between
  **working** and **attn** as its agent reports. `trex install` keeps it
  running with launchd.
- **`trex settle`** closes the session and keeps the work. Closing a session
  directly in Rex leaves the thread at **attn**, even if it was working.
  **`trex reopen`** or selecting the thread resumes the conversation.
  If Rex restored only a shell, trex opens a new agent tab in that session
  and leaves the other panes alone.

A thread record is one small JSON file in `~/.local/state/trex`. There is no
server and no database.

**Status: early.** trex runs Claude Code, Codex, and Pi. See
[TODO.md](TODO.md) for what is decided, what is built, and what is left.

## Install

trex needs macOS, Rex, git, and Rust.

```sh
git clone https://github.com/sethawright/trex ~/code/trex
cd ~/code/trex
cargo build --release
ln -s "$PWD/target/release/trex" ~/.local/bin/trex
trex install
```

`trex install` adds a launchd job that keeps `trex watch` running. The watcher
reads Rex's event stream and keeps each thread's state in step with what its
agent reports.

After that, trex keeps the machine set up by itself. Each command checks, and
puts right what is out of step: a watcher that runs an older build is
started again, a routine whose file changed gets its schedule, and anything
missing is installed. Run `trex install` yourself to see why something is
not right. `trex uninstall` turns all of this off until the next
`trex install`.

### More than one Mac: turn on Remote Control

If you use the Rex app on one Mac to work with threads on another, turn on
**Remote Control** in that app: Rex.app, Settings, General. Do this on each
Mac whose Rex app you look at, not on the machine that runs the threads.
Rex has it off at first, and trex does not change it for you.

Without it, trex still makes and lists the threads, but the app cannot go to
a thread on another machine. An action from the Rex menus then stops with
this message:

```text
The thread api/fix-login is on studio, but the app could not go to it:
Rex.app is not accepting actions. Turn on Remote Control in its Settings
under General.
```

With one Mac only, you do not need it. See [Other machines](#other-machines).

## Use

```sh
trex new "fix the login redirect loop"   # named from the prompt
trex new --name tidy-readme              # named by you; the agent waits
trex new --project api "add a health check"
trex new --no-project "what is a monad"  # no repo: a scratch folder
trex new --model codex "add a health check"   # Codex; or pi, or agent/model
trex new --issue ENG-123                 # from a Linear issue
trex adopt ~/worktrees/api/fix-login     # register an existing branch as a settled thread
trex issues                              # your open Linear issues
trex list
trex list attn                           # only the threads that need you
trex tui                                 # threads and routines, live, with keys
trex home                                # the home session; made if there is none
trex settle                              # the thread of the current directory
trex reopen api/add-health-check
trex delete api/add-health-check         # the worktree, branch, and record
trex clean                               # delete every thread whose PR is merged or closed
trex status
```

Before removing a settled thread, `trex delete` and `trex clean` check Rex
for a leftover session by stored ID or exact `project/name` label. They close
it first and stop if the match is ambiguous or the session cannot be closed.
Use `--dry-run` to preview what would be removed.

### Names

A thread and its Rex session have one name: `project/name`. To rename a
thread, rename its session in Rex. The thread takes what you typed as its
title, and the session's name becomes `project/` and the dashed form of it:
`Fix the login bug` in the project `api` gives `api/fix-the-login-bug`. A
thread made with no name is called `untitled` until you rename it. The
branch and the folder keep the names they were made with.

## Keys in Rex

The commands above are all you need, but trex is meant to be driven from Rex
itself. `rex/trex.lua` adds a set of actions to Rex: pickers for the project,
the issue, and the thread, and a jump to the thread's session.

Load it from your `~/.config/rex/init.lua`, then run `rex config reload`:

```lua
local trex = dofile(os.getenv("HOME") .. "/code/trex/rex/trex.lua")
trex.setup{ prefix = "ctrl+f" }
```

With `prefix`, `setup` binds the suggested keys below behind that key: press
the prefix, let go, then press the key. Pick a prefix that nothing else in
your Rex config starts with a different meaning for. These are the keys the
author uses, with `ctrl+f` as the prefix:

| Key | Action | What it does |
| --- | --- | --- |
| `n` | `trex_new` | New thread: pick a project, then type a name or a first message. |
| `o` | `trex_new_options` | New thread, asking for the machine, workspace, base branch, and model too. |
| `i` | `trex_new_issue` | New thread from one of your open Linear issues. |
| `t` | `trex_threads` | Go to a thread: every thread, the ones that need you first. |
| `a` | `trex_threads_attn` | Go to a thread that needs you. |
| `w` | `trex_threads_working` | Go to a working thread. |
| `s` | `trex_threads_settled` | Go to a settled thread, which reopens it. |
| `d` | `trex_settle` | Settle the thread of the session you are in, and go to the home session. |
| `h` | `trex_home` | Go to the home session. |
| `shift+d` | `trex_delete_current` | Settle and delete the thread of the session you are in, and go to the home session. Asks first when work would be lost. |
| `x` | `trex_delete` | Delete a settled thread: its worktree, branch, and record. Asks again when work would be lost. |
| `r` | `trex_routines` | Routines: make one, or pick one to run now, edit, enable, disable, or delete. |

Every action is also in Rex's command palette under "Thread:", so you can
try one before you bind it.

PR Review and Diff follow the focused thread’s [layout](#a-threads-layout).
Run the action again to focus an open tab or pane, or restore a closed one.

| Palette action | Action ID | Layout entry |
| --- | --- | --- |
| Thread: PR Review | `trex_pr_review` | First `when = "pr"` entry. Looks up the branch’s PR if trex hasn’t seen it yet. |
| Thread: Diff | `trex_diff` | First `when = "changed"` entry. Works even with a clean worktree. |

### Your own keys

Leave `prefix` out and `setup` binds nothing. Bind the actions you want with
`rex.bind`, where `>` parts the keys of a sequence:

```lua
local trex = dofile(os.getenv("HOME") .. "/code/trex/rex/trex.lua")
trex.setup{}

rex.bind("alt+n", "trex_new")              -- one key
rex.bind("ctrl+a>t", "trex_threads")       -- a sequence
rex.bind("ctrl+a>shift+d", "trex_settle")
```

To use the suggested keys with a few changes, pass `prefix` and then bind or
unbind on top:

```lua
trex.setup{ prefix = "ctrl+f" }
rex.unbind("ctrl+f>d")
rex.bind("ctrl+f>x", "trex_settle")
```

After a change, `rex config reload` applies it and `rex keymap` shows what is
bound. A sequence that starts with a key that is also bound alone does not
work, and Rex reports it as a problem in the config.

### Other machines

A thread runs on the machine that has its worktree and its agent. Rex shows
the session of a thread on another machine as it shows a local one, so the
lists hold the threads of every machine in `rex hosts`, and each machine
needs trex installed.

To go to a thread on another machine, the Rex app you use must have
[Remote Control turned on](#more-than-one-mac-turn-on-remote-control).

A new thread, the routines menu, and the home session use the machine of
the focused session. To send them to one machine from wherever you are,
name it in the config as `default_host`, by its name in `rex hosts`:

```toml
default_host = "studio"
```

`host` in `trex.setup{ host = "studio" }` does the same for one Rex config,
and wins over the config file.

On that machine itself, where the name is not in `rex hosts`, the name does
nothing: new threads and the home session are local there. "New with options" still asks which
machine.

## Configure

`~/.config/trex/config.toml`. Each setting of a new thread comes from the first
place that has it: the command line, the project's section, `[defaults]`, then
what trex does unasked.

```toml
project_dirs = ["~/work", "~/code"]   # where --project NAME looks
scratch_dir = "~/scratch"             # where threads with no project work
default_host = "studio"               # new threads and home go there, from any machine
routine_dirs = ["~/work/team-tools/routines"]   # more folders of routines

# The menu a picker offers. trex adds the models that Codex and Pi list.
models = ["claude/claude-opus-5-5", "claude/claude-sonnet-5-5"]

[defaults]
workspace = "worktree"            # or "checkout": the project's main checkout
base = "main"                     # unset: the remote's default branch
model = "claude/claude-opus-5-5"  # agent/model, or an agent alone

[projects.dotfiles]
workspace = "checkout"
tabs = []                         # a project's list replaces the default list

# More tabs in each thread's session, after the agent's. See "A thread's layout".
[[defaults.tabs]]
name = "{pr_repo} #{pr}"          # the pull request, once there is one
command = ["nvim", "-c", "Atlas review {pr}"]
when = "pr"                       # unset: with the session

[[defaults.tabs]]
name = "changes"                  # a tab for the diff, once files change
command = ["lazygit"]
when = "changed"

[home]
dir = "~/notes"                   # unset: your home folder
command = ["nvim", "index.md"]    # the left pane; unset: a shell
above = [["nvim", "todo.md"]]     # more panes above it, one for each command
below = [["htop"]]                # and below it
even = true                       # the left panes are equally high; unset: the first is twice as high
chat = ["claude"]                 # an agent to ask, under the threads; unset: none
panels = ["threads", "routines", "usage"]  # the live panels on the right; unset: the first two
split = false                     # true: a Rex pane for each panel

[quick_terminal]
dir = "~/notes"                   # unset: your home folder
command = ["nvim", "todo.md"]     # what Rex's quick terminal opens on

[linear]
# A command that prints a Linear API key. The key is never in this file.
key_command = ["op", "read", "op://Private/Linear API key/credential"]
```

### A thread's layout

A thread starts with the agent’s tab. Each `[[defaults.tabs]]` entry
adds a tab or pane, and `[[projects.NAME.tabs]]` does the same for one project. A
project's list replaces the default list whole.

| Key | What it does |
| --- | --- |
| `name` | The label of the tab. It can hold what a `command` can, such as `{pr}`. |
| `command` | What it runs, in the thread's workspace. Unset: a shell. |
| `when` | `"always"` (the default), `"changed"`, or `"pr"`. |
| `split` | `"right"`, `"left"`, `"above"`, or `"below"`: a pane on that side of the agent, in the agent's tab, and no tab of its own. |
| `ratio` | The percent of the split that the pane gets. Unset: 50. |

A tab with `when = "changed"` is opened when the thread has something to
show: its files differ from the base as a pull request would show, or files
are changed and not committed. trex looks when the session opens and each
time the agent stops.

A tab with `when = "pr"` is opened when the thread's branch has a pull
request. The watcher finds it within 3 minutes, and `trex sync` at once.

In a `command`, `{base}` is the branch the thread started from, and
`{merge_base}` is the commit where the thread left it. A diff from
`{merge_base}` shows what a pull request would, together with what is not
committed yet. Of the thread's pull request, `{pr}` is the number,
`{pr_repo}` is `owner/name`, and `{pr_url}` is the address.

Omit `split` to open an entry in its own tab. For example, to open
Lazygit beside the agent instead, add `split = "right"` and `ratio = 50`
to the `changes` entry. The same settings apply whether trex opens it
automatically or you choose **Thread: Diff**.

Automatic opens happen once per session and leave focus where it is.
A closed tab or pane stays closed until you request it from the palette or
reopen the thread. A routine’s run gets its tabs when it becomes yours.

### The usage panel

`trex tui usage`, or `"usage"` in the `panels` of `[home]`, shows how full
each agent's plan limits are. Each agent has a box, with a line for each
window, such as five hours or a week: how much is used and when the window
is empty again.

![Compact usage panel showing Claude and Codex limits, reset times, and Pi token counts](assets/usage.png)

In a narrow pane, `↻` marks the next reset. Each bar shows the percentage
used. It turns yellow at 60% and red at 85%. When separate boxes no longer
fit, the agents share one box.

Unasked, trex reads no credentials and asks no server. Each agent says what
it knows on your machine, so a number is as new as that agent's last answer:

- **Codex** writes its limits in the files of its sessions. Nothing to set.
- **Claude Code** gives its limits to a status line command. Make
  `trex statusline` that command, in `~/.claude/settings.json`. It keeps the
  limits and prints nothing:

  ```json
  "statusLine": { "type": "command", "command": "trex statusline", "refreshInterval": 60 }
  ```

Claude Code gives a status line the five hours and the week alone. For the
rest, let trex ask Anthropic, as Claude Code's own `/usage` does:

```toml
[usage]
ask_claude = true
```

`ask_codex = true` does the same for Codex, with Codex's sign-in from
`~/.codex/auth.json`. That adds `resets`: the limit resets that you have to
use, and how many of them you can use now. It also makes Codex's numbers new
when Codex was not used for a while.

For `ask_claude`, trex reads Claude Code's sign-in token, from the macOS Keychain or
`~/.claude/.credentials.json`, and asks every 5 minutes. That adds the limit
of one model, such as `fable`, and `credits`: the usage credits that pay for
work past the plan, with the money used and the month's limit. trex renews
no token; each agent renews its own when it is used.

- **Pi** has no plan with windows: its providers give none. Its lines have
  the tokens of the last day and the last week, from the files of its
  sessions.

`read 3h ago` on a line says that the agent was not used for that long.

Claude's five hours and week are always there: `not open` says that Claude
Code gave no such window, as it gives one only while it is open. A limit of
one model has a line when Claude Code gives it, or with `ask_claude`.
What stops the work or costs more is in red on a line of its own, such as
Codex's `spend limit reached`.

### The home session

The home session is where you are when no thread has you. It is a Rex
session labelled `home`, and it is not a thread. Its left pane runs the
`command` of `[home]` in `dir`, with a shell after it. Each command of
`above` and `below` has a pane of its own over or under that one. Its right side has the live
panels of `trex tui`.

`chat` is an agent's command, such as `["claude"]`. It runs in a pane on the
right, under the threads and over the routines, for a question that is not a
thread's. The pane is as high as the threads, and a shell follows the agent
when it ends.

`trex home` makes the session when there is none, and prints it. Settling a
thread from Rex takes you there. The watcher makes it again whenever the
last session on a machine closes, the home session itself included, so
that the machine always has a session to be in.

### The quick terminal

Rex's quick terminal has a session of its own, labelled `quick-terminal`,
on the host that its settings name. With a `command` in `[quick_terminal]`,
the watcher on that host starts the command there in place of the shell
that Rex made the session with, and leaves a shell after it. A quick
terminal that has more than that one shell is left as it is.

### The live panels

`trex tui` shows your threads and your routines, drawn again as they
change, with keys to act on them. It runs until Ctrl-C.

```sh
trex tui                # the panels of [home]: both, unless you set others
trex tui threads        # one panel alone
trex tui routines
```

`[home] panels` lists the panels of the home session, in order. With
`split = true`, each panel has a Rex pane of its own, one below the other,
which you can move and resize as any pane. Without it, one pane holds them
all.

In the threads panel, the threads that need you are on top. The working
and the settled ones are below, each folded to one line.

| Key | What it does |
| --- | --- |
| `j` `k`, `ctrl+n` `ctrl+p`, arrows | Move down and up, from one panel into the next. `g` or `Home` goes to the top and `G` or `End` goes to the bottom. |
| `?` | Show or hide keybinding hints. They start hidden. |
| `tab` | The next panel. |
| `h` `l` | Fold and unfold the section you are in. `enter` on a section does both. |
| `enter` | Go to the thread's session. A settled thread is reopened first. |
| `s` | Settle the thread, or reopen it when it is settled. You stay in the list. |
| `x` | Delete the thread, after `y`: its worktree, branch, and record. An open thread is settled first. It asks again when work would be lost. |
| `p` then `o` or `c` | Open the thread's pull request in the browser, or copy its link. |
| `l` then `o` or `c` | The same for the thread's Linear issue. |
| `n` | New thread, with the same questions as `trex_new`. |
| `r` | New routine: type its name, and its file opens in the editor. |

The routines panel lists the routines of the machine: whether each is on,
its schedule, its project, and when it last ran.

| Key | What it does |
| --- | --- |
| `enter` | Start a run now, and go to its thread. |
| `s` | Enable or disable the routine. |
| `e` | Edit the routine's file, in a session of its own. |
| `x` | Delete the routine, after `y`: its file and its schedule. |

The panels run on the threads' machine, and the app in front of them can
be on another one. A jump and the new-thread questions go to the app that
owns the panels' terminal, which is the one you last used it from. `n`
needs `rex/trex.lua` loaded in the `init.lua` of the threads' machine.

### Agent flags, approvals, and the browser

`[agents.NAME]` holds arguments that trex adds each time it starts that
agent. trex adds none by itself, so an agent asks what it asks by default.
Use them to say how much an agent may do unasked, and to give it a browser:

```toml
[agents.claude]
# auto: a classifier approves what is safe. --chrome: Claude in Chrome.
args = ["--permission-mode", "auto", "--chrome"]

[agents.codex]
# Approvals go to Codex's automatic review. Its Chrome plugin is a setting
# of Codex itself.
args = ["--approve-for-me"]

[agents.pi]
# Pi asks about no commands. --approve trusts a project's own Pi files.
args = ["--approve"]
```

Each agent reaches Chrome its own way, and trex only passes the flag:

- Claude Code: the Claude in Chrome extension, with `--chrome`. It reaches
  each Chrome that is signed in to your account, on any machine, and asks
  which one when there is more than one.
- Codex: its Chrome extension and plugin, which are on or off in Codex's
  own config.
- Pi: an MCP server. `pi mcp add chrome-devtools -- npx -y
  chrome-devtools-mcp@latest --autoConnect` adds Google's, which attaches
  to the Chrome on the same machine once you turn on remote debugging at
  `chrome://inspect/#remote-debugging`. Chrome asks you to allow each
  connection.

These arguments go to every thread of the agent, the runs of routines too.

### The skill for agents

`trex install` puts a skill named `trex` in the skills folders of Claude
Code (`~/.claude/skills`) and of Codex, Pi, and others (`~/.agents/skills`).
It tells an agent to run `trex skill show`, which prints a guide to the
commands of the installed version: how to start a thread, follow it, settle
it, and write a routine. So you can ask any agent to "start a thread for
this" or "make a routine that does that every morning".

```sh
trex skill show      # the guide
trex skill status    # where the skill is installed
trex skill remove
```

### Routines

A routine starts a thread by itself on a schedule. Each one is a file,
`routines/NAME.toml` in the folder of the config file:

```toml
schedule = "weekdays 09:00"
prompt = """
Look over the open pull requests and say what needs me.
"""
project = "api"        # left out: no project, and a scratch folder
continue = true        # left out: a new thread each run
fresh = true           # with continue: a new conversation each run
always_settle = true   # left out: a run that needs you stays open
model = "claude/claude-opus-5-5"   # model, workspace, and base: left out,
                                   # each comes from your defaults
host = "studio"        # left out: every machine with this file runs it
```

`ctrl+f` `r` in Rex is a menu of them, and these are its commands:

```sh
trex routine new triage       # make the file from a template, and open it
trex routine edit triage      # open the file
trex routine delete triage    # remove the file; its threads stay
trex routine list             # name, schedule, project, state, last run, file
trex routine run triage       # start a run now
trex routine disable triage   # skip the scheduled runs on this machine
trex routine enable triage
```

`new` and `edit` open the file in `$EDITOR`. When you quit the editor, trex
checks the file and gives the routine its schedule, as a launchd job. A
file with a mistake is opened again. A new file that you quit with no change
is removed. The template names this machine as `host`, so that a config
folder shared between machines does not run it on each one. If you change a
file some other way, the next trex command gives it its schedule.

A schedule is one of `every 30m`, `every 2h`, `hourly`, `hourly :15`,
`daily 09:00`, `weekdays 09:00`, days and a time such as `mon,thu 14:30`,
`monthly 09:00` (the first of each month), or `monthly 19 09:00` (day 19).
Monthly days are 1 through 31; months without the chosen day are skipped.
Times use the machine’s local timezone.
A machine that was asleep at the time runs a timed routine once when it
wakes.

A run is a normal thread with an interactive agent in a Rex session, named
after the routine and the day, such as `api/triage-1217`. With
`continue`, every run goes to one thread instead: the prompt is sent to the
same conversation, which is opened again if it was settled. A run is skipped
while that thread's agent is at work or waits for your answer. With `fresh`
as well, each run starts a new conversation in that one thread: the agent
begins with the prompt alone, and the list still shows one thread. Use it
for a routine that runs often and whose runs stand alone, such as a check
each few minutes: the conversation does not grow. The earlier conversations
stay in the agent's own history, but the thread opens only the newest.

When the agent finishes and asked you nothing, the run settles itself. The
settled list shows what the agent said last, and opening the thread shows
the rest. When the agent asks a question or stops in an error, or you write
to it during the run, the thread goes to Attn and stays open, and it is
yours from then on.

With `always_settle = true`, a run settles however its agent stops: also
with a question or an error, and after you wrote to it. Use it for a routine
that only starts other threads, so that an expired login does not hold up
the next run. Threads that the run started are not affected. A settled run
that you open again stays open.

#### Routines that a team shares

`routine_dirs` in the config file names more folders of routine files, such
as a folder in a repo that your team shares. trex reads them after your own
`routines` folder, and a name that is in two folders is the first one's.

```toml
routine_dirs = ["~/work/team-tools/routines"]

[routines.triage]      # your own values for the keys of the routine triage
host = "studio"
schedule = "every 10m"
```

A shared file must not name your machine or your model. `[routines.NAME]`
in your config file gives your own values for that routine's keys: each
takes the place of the same key in the file. Give `host` there, or every
machine of yours that has the folder runs the routine.

A file changes when you pull the repo, and its schedule follows at the next
trex command. `trex routine delete` refuses a routine in a shared folder: use
`trex routine disable` to stop it on your machine.

### Linear and pull requests

`trex new --issue ENG-123` starts a thread from a Linear issue. The branch is
the name Linear suggests, and the agent's first message is the issue's title
and description. An issue ID in a thread's name or prompt links the thread to
the issue and changes nothing else.

The watcher looks up each open thread's pull request by its branch with `gh`.
When the pull request is merged or closed, the thread is settled. The watcher
also looks up each open thread's Linear issue. When the issue is done
(completed, canceled, or a duplicate), the thread is settled. A thread that
you reopen after that stays open.

## License

[MIT](LICENSE)
