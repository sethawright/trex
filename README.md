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
  `agent` tab. Give it a sentence and it names the thread and sends the
  sentence to the agent. Give it a name and the agent waits for you.
- **`trex watch`** reads Rex's event stream and moves each thread between
  **working** and **attn** as its agent reports. `trex install` keeps it
  running with launchd.
- **`trex settle`** closes the session and keeps the work.
  **`trex reopen`** opens it again and resumes the same conversation.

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
agent reports. Run `trex install` again after each build.

## Use

```sh
trex new "fix the login redirect loop"   # named from the prompt
trex new --name tidy-readme              # named by you; the agent waits
trex new --project api "add a health check"
trex new --no-project "what is a monad"  # no repo: a scratch folder
trex new --model codex "add a health check"   # Codex; or pi, or agent/model
trex new --issue ENG-123                 # from a Linear issue
trex issues                              # your open Linear issues
trex list
trex list attn                           # only the threads that need you
trex settle                              # the thread of the current directory
trex reopen api/add-health-check
trex delete api/add-health-check         # the worktree, branch, and record
trex clean                               # delete every thread whose PR is merged or closed
trex status
```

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
| `d` | `trex_settle` | Settle the thread of the session you are in. |
| `x` | `trex_delete` | Delete a settled thread: its worktree, branch, and record. Asks again when work would be lost. |
| `r` | `trex_automations` | Automations: make one, or pick one to run now, enable, disable, or delete. |
| `g` | `trex_panel_git` | The `git` panel: lazygit. |
| `e` | `trex_panel_files` | The `files` panel: your `$EDITOR`. |
| `enter` | `trex_panel_shell` | The `shell` panel. |

Every action is also in Rex's command palette under "Thread:", so you can
try one before you bind it.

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

### Panels

A panel is a tab that a session gains when you ask for it. The key goes to
the tab with that label, and makes it first when it is missing, in the folder
the session's first tab works in. Panels work in every Rex session, thread
or not.

`panels` replaces a panel's command, or adds a panel. Each new panel gets an
action named `trex_panel_<label>`:

```lua
trex.setup{
  prefix = "ctrl+f",
  panels = {
    files = { command = { "fish", "-c", "nvim; exec fish" } },
    logs = { command = { "tail", "-f", "log/development.log" } },
  },
}
rex.bind("ctrl+f>l", "trex_panel_logs")
```

### Other machines

When the Rex app is connected to other machines, the thread pickers list the
threads of all of them, and "New with options" asks which machine the thread
goes on. Each machine needs trex installed, with its own config.

## Configure

`~/.config/trex/config.toml`. Each setting of a new thread comes from the first
place that has it: the command line, the project's section, `[defaults]`, then
what trex does unasked.

```toml
project_dirs = ["~/work", "~/code"]   # where --project NAME looks
scratch_dir = "~/scratch"             # where threads with no project work

# The menu a picker offers. trex adds the models that Codex and Pi list.
models = ["claude/claude-opus-5-5", "claude/claude-sonnet-5-5"]

[defaults]
workspace = "worktree"            # or "checkout": the project's main checkout
base = "main"                     # unset: the remote's default branch
model = "claude/claude-opus-5-5"  # agent/model, or an agent alone

[projects.dotfiles]
workspace = "checkout"

[linear]
# A command that prints a Linear API key. The key is never in this file.
key_command = ["op", "read", "op://Private/Linear API key/credential"]
```

### Automations

An automation starts a thread by itself on a schedule. Make one from Rex
with `ctrl+f` `r`, or from a shell:

```sh
trex automation new triage --schedule "weekdays 09:00" --project api \
  --prompt "Look over the open pull requests and say what needs me."
trex automation list             # name, schedule, project, state, last run
trex automation run triage       # start a run now
trex automation disable triage   # skip the scheduled runs
trex automation enable triage
trex automation delete triage    # its threads stay
```

Leave out `--project` for an automation with no project: its runs work in
a scratch folder. `--model`, `--workspace`, and `--base` are as for
`trex new`, and each one left out comes from your defaults.

A schedule is one of `every 30m`, `every 2h`, `hourly`, `hourly :15`,
`daily 09:00`, `weekdays 09:00`, or days and a time, such as `mon,thu 14:30`.
A machine that was asleep at the time runs a timed automation once when it
wakes.

A run is a normal thread with an interactive agent in a Rex session, named
after the automation and the day, such as `api/triage-1217`. With
`--continue`, every run goes to one thread instead: the prompt is sent to
the same conversation, which is opened again if it was settled. A run is
skipped while that thread's agent is at work or waits for your answer.

When the agent finishes and asked you nothing, the run settles itself. The
settled list shows what the agent said last, and opening the thread shows
the rest. When the agent asks a question or stops in an error, or you write
to it during the run, the thread goes to Attn and stays open, and it is
yours from then on.

An automation made this way belongs to the machine it was made on. To share
one between machines, put it in the config file instead, and run
`trex install` on each machine after you change it:

```toml
[automations.triage]
schedule = "weekdays 09:00"
prompt = "Look over the open pull requests and say what needs me."
project = "api"        # left out: no project
continue = true        # left out: a new thread each run
host = "studio"        # left out: every machine with this config runs it
```

`trex status` prints the machine's name for `host`.

### Linear and pull requests

`trex new --issue ENG-123` starts a thread from a Linear issue. The branch is
the name Linear suggests, and the agent's first message is the issue's title
and description. An issue ID in a thread's name or prompt links the thread to
the issue and changes nothing else.

The watcher looks up each open thread's pull request by its branch with `gh`.
When the pull request is merged or closed, the thread is settled.

## License

[MIT](LICENSE)
