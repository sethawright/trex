# trex: threads on Rex

trex runs coding agents as threads. A thread is one task. It has:

- a workspace: a git worktree of a project, on a branch of its own, at
  `~/worktrees/PROJECT/NAME`. A thread can also use the project's main
  checkout, or have no project and work in a scratch folder.
- one Rex session, named `PROJECT/NAME`, with the agent in its first tab.
- one agent conversation: Claude Code, Codex, or Pi.
- a state. `working`: the agent is at work. `attn`: the agent stopped and
  it is the user's move. `settled`: the session is closed and the work is
  put away. The worktree, the branch, and the conversation stay.

The thread's ID is `PROJECT/NAME`, such as `api/add-health-check`. A thread
with no project has the project `scratch`.

A watcher in the background keeps the states current. You do not set a
state, except to settle or reopen a thread.

## Look first

```sh
trex list                    # every thread: state, ID, agent, title
trex list attn working       # only those states
trex home                    # the home session, made if there is none: the
                             # user's notes and the live list. Not a thread
# `trex tui` is those live panels. It is for a person: it takes keys and
# does not end. Do not run it to read the threads or the routines.
trex list --json             # all fields: workspace, branch, rex_session,
                             # agent_block, last_message, issue, pr, routine
trex projects                # the projects trex can find: name, path
trex status                  # is the watcher running; where the files are
```

`last_message` is what the thread's agent said when it last stopped. Read
it before you open a thread to learn what happened there.

## Start a thread

```sh
trex new -p PROJECT "what to do"          # the prompt is the first message
trex new -p PROJECT -n short-name         # no prompt: the agent waits
trex new -p PROJECT -n short-name "what to do"
trex new --no-project "what to do"        # a scratch folder, no git
trex new -p PROJECT --issue ENG-123       # from a Linear issue
```

- `-p` takes a project's name from `trex projects`, or a path in its repo.
  With no `-p` and no `--no-project`, the project is the repo of the current
  directory.
- `-n` names the thread: lowercase letters, digits, dashes. With no `-n`,
  trex makes a name from the prompt.
- `-m` picks the agent and model: `claude`, `codex`, `pi`, or
  `agent/model` such as `codex/gpt-6-luna`. `trex options -p PROJECT`
  prints the default and the menu. Leave it out unless the user names one.
- `-w checkout` uses the project's main checkout in place of a worktree.
  `-b BRANCH` is what a worktree's branch starts from.

It prints one line: the thread's ID, its workspace, and its Rex session,
with tabs between. The agent runs in that session, interactive, where the
user can see it and answer it. `trex new` does not wait for the agent.

Write the prompt as a full brief. The new agent knows nothing of your
conversation: say what to do, where, and how to tell that it is done.

## Adopt an existing worktree

Run `trex adopt ~/worktrees/PROJECT/NAME` to register an existing linked
worktree as a settled thread. It must have a local branch. Use `-n NAME`
to choose a different thread name without changing the branch or folder.
Adoption keeps local changes and starts no agent. Use `trex reopen PROJECT/NAME`
to start a session. The usual cleanup rules apply to the adopted worktree
and branch, so check `trex clean --dry-run PROJECT/NAME` before removal.

## Follow a thread

```sh
trex list --json             # state and last_message of each thread
rex capture -s SESSION --trim --unwrap | tail -40    # its screen
```

SESSION is the thread's `rex_session`. A thread at `attn` with a status of
`blocked` waits for an answer: tell the user. Do not answer for them unless
they ask you to.

## Settle, reopen, delete

```sh
trex settle PROJECT/NAME     # close the session; keep everything else
trex reopen PROJECT/NAME     # open a session again and resume the agent
trex delete PROJECT/NAME     # remove the worktree, branch, and record
trex clean                   # delete settled threads whose PR is done
trex sync                    # look up pull requests and issues now
trex tui usage               # how full the plan limits of Claude and Codex are
```

- `trex settle` with no name settles the thread of the current directory.
  If you run inside that thread, it closes your own session and ends you.
  Do it last, and only when the user asks.
- Closing a session in Rex leaves the thread at `attn`. Use `trex reopen` to resume it.
- `trex delete` works on settled threads. It refuses when work would be
  lost: changed files, or commits that are on no remote and no other
  branch. Do not pass `--force` unless the user says to lose that work.
  `--dry-run` says what would go.
- A thread whose pull request is merged or closed settles by itself. So
  does a thread whose Linear issue is done or canceled.
- To rename a thread, rename its session: `rex session rename SESSION
  "new name"`. The thread's ID follows. The branch and folder do not.

## Routines

A routine starts a thread by itself on a schedule. It is one file,
`routines/NAME.toml`, in the folder of the config file that `trex status`
prints:

```toml
schedule = "weekdays 09:00"
prompt = """
What the agent is told at each run.
"""
project = "api"     # left out: no project
continue = true     # left out: a new thread each run
fresh = true        # with continue: a new conversation each run
always_settle = true  # left out: a run that needs the user stays open
host = "MACHINE"    # the machine that runs it, as `trex status` prints
```

The schedule is one of: `every 30m`, `every 2h`, `hourly`, `hourly :15`,
`daily 09:00`, `weekdays 09:00`, days and a 24-hour time such as
`mon,thu 14:30`, `monthly 09:00` (the first of each month), or
`monthly 19 09:00` (day 19). Monthly days are 1 through 31; months without
that day are skipped. Times use the machine’s local timezone.
Nothing else is accepted: no cron lines, no `mon-fri`, no
`9am`, one time only.

```sh
trex routine list            # name, schedule, project, state, last run, file
trex routine run NAME        # start a run now
trex routine disable NAME    # skip scheduled runs on this machine
trex routine enable NAME
trex routine delete NAME     # remove the file; its threads stay
```

A run settles itself when the agent finishes and asked nothing. If the
agent asks a question or stops in an error, the thread stays open at
`attn`. With `always_settle = true` it settles then too. Threads that the
run started keep their own state.

### Make a routine

Do this when the user asks for something to happen on a schedule.

1. Settle the parts with the user if they did not say them: what to do,
   when, and in which project, or in none.
2. Pick a name: lowercase letters, digits, dashes, such as `pr-triage`.
   Run `trex routine list`: the name must not be there, and its last
   column shows the folder that the files are in.
3. Write `NAME.toml` in that folder, with the keys shown above.
   - `schedule`: one of the forms above. Turn what the user said into one:
     "every morning" is `daily 09:00`, with the hour they mean. If they
     want two times a day, make two routines.
   - `prompt`: see the next list.
   - `project`: a name from `trex projects`. Leave it out when the work
     needs no repo, such as a look at a mailbox or an issue tracker.
   - `continue = true` when each run builds on the one before, such as a
     running log. Leave it out when each run stands alone.
   - `continue = true` with `fresh = true` when each run stands alone and
     runs often, such as a check every few minutes: one thread, and a new
     conversation each run, so the list and the context stay small.
   - `host`: the machine that is to run it, as its `trex status` prints.
     Write it always. Without it, every machine that shares the config
     folder runs the routine.
4. Run `trex routine list`. The routine must show `enabled`. `broken`
   means a mistake in the file: `trex install` says which.
5. Tell the user the name, the schedule, and the file. Offer one run now
   with `trex routine run NAME`. Do not start it unasked: it starts an
   agent that acts.

The prompt is all that the run's agent knows. Nobody is there to answer
it, and a run that asks a question stops and waits. So:

- Say the whole task, with the names, paths, and links it needs. Do not
  point at "the above" or at this conversation.
- Say what to do when something is unclear or missing: the safe choice,
  and to go on without asking.
- Say what it may change and what it may not: read only, a branch and a
  pull request, a comment, a message.
- Say what to end with. The thread list shows only the agent's last
  message, so ask for a short summary as the last thing it says: what it
  found, what it did, and what needs the user.
- Say what to do when there is nothing to do: one line that says so.

### Routines in a shared folder

`routine_dirs` in the config file names more folders of routine files, such
as one in a repo that a team shares. The last column of `trex routine list`
shows where each file is.

- A file there is for everyone who uses the folder. Do not write a machine,
  a person, or a model of the user in it. Put the user's own values in
  `[routines.NAME]` of their config file: each key there takes the place
  of the same key in the file. Give `host` there always.
- Change a shared file through its repo, as any other file of that repo.
- `trex routine delete` refuses such a routine. To stop it on this machine,
  run `trex routine disable NAME`.

### Change, check, or remove a routine

- To change one, edit its file, then run `trex routine list` and check
  that it is still `enabled`.
- To see how the runs went, run `trex list --json` and read the threads
  whose `routine` is its name: `state` and `last_message`. A run at `attn`
  waits for the user.
- `trex routine disable NAME` stops the scheduled runs and keeps the file.
  `trex routine delete NAME` removes it. The threads of earlier runs stay.
- `trex routine new NAME` and `edit NAME` open an editor for a person.
  With no terminal they only print the file's path.

## Set trex up

Do this when the user asks to install trex on a machine, or when
`trex` is not found. trex needs macOS, Rex, git, and one agent at least:
`claude`, `codex`, or `pi`. `gh` is needed only for pull requests.

```sh
git clone https://github.com/sethawright/trex ~/code/trex
cd ~/code/trex && cargo build --release
ln -s "$PWD/target/release/trex" ~/.local/bin/trex
trex install     # the watcher, the routines' schedules, and this skill
trex status      # the watcher runs; where the config and the state are
```

After the first `trex install`, trex keeps itself set up: each command
restarts a watcher from an older build and gives changed routines their
schedule. After a `git pull`, only `cargo build --release` is needed.
Each machine that is to run threads needs trex.

A user who looks at threads on another machine needs Remote Control on in
the Rex app they use: Rex.app, Settings, General. It is off at first.
Without it, the Rex menus make and list threads but cannot go to one on
another machine, and say "Rex.app is not accepting actions". The thread
exists all the same. Tell the user to turn it on. Do not change it yourself.

The config file is `~/.config/trex/config.toml`. Every part is optional:

```toml
project_dirs = ["~/work", "~/code"]   # where `-p NAME` looks for a repo
scratch_dir = "~/scratch"             # where threads with no project work
routine_dirs = ["~/work/team-tools/routines"]   # more folders of routines

[routines.NAME]            # the user's own values for one routine's keys
host = "MACHINE"
models = ["claude/MODEL", "codex"]    # the menu that a picker offers

[defaults]
workspace = "worktree"     # or "checkout"
base = "main"              # left out: the remote's default branch
model = "claude"           # agent, or agent/model

[projects.NAME]            # the same three keys, for one project
workspace = "checkout"

[agents.claude]            # also [agents.codex] and [agents.pi]
args = ["--permission-mode", "auto"]   # added to each start of the agent

[[defaults.tabs]]              # more tabs in each thread's session
name = "changes"
command = ["lazygit"]
when = "changed"               # once the thread changed files; or "pr"

[linear]
key_command = ["security", "find-generic-password", "-s", "trex-linear", "-w"]
```

- Check a change with `trex options -p PROJECT`, which prints what a new
  thread there would get, and with `trex projects`.
- `[agents.NAME] args` decide how much an agent does unasked, and whether
  it has a browser. They are the user's choice: propose them, and write
  them only when the user agrees. Never add a flag that turns all checks
  off unless the user names it.
- The Linear key is never written in the config file or in a command.
  `key_command` is a command that prints it, from a keychain or a password
  manager. The user stores the key themselves. `LINEAR_API_KEY` in the
  environment is used first.
- An agent that asks whether to trust a folder stops a thread at `attn`.
  The user settles that once in each agent, for the folders that hold
  worktrees and scratch threads: `~/worktrees` and the scratch folder.

## Menus and keys in Rex

trex has actions for the Rex app, in `rex/trex.lua` of its repo. The
user's Rex config, `~/.config/rex/init.lua`, loads them:

```lua
local trex = dofile(os.getenv("HOME") .. "/code/trex/rex/trex.lua")
trex.setup{ prefix = "ctrl+f", host = "studio" }
```

- `setup` defines the actions. Each is in Rex's command palette under
  "Thread:", bound or not.
- `prefix` binds the suggested keys behind that key. Leave it out to bind
  none.
- `host` is the machine for new threads and for routines, by its name in
  `rex hosts`. Leave it out for the machine of the focused session.

| Key after the prefix | Action | What it does |
| --- | --- | --- |
| `n` | `trex_new` | New thread: pick a project, type a name or a first message |
| `o` | `trex_new_options` | New thread, and ask for machine, workspace, base, model |
| `i` | `trex_new_issue` | New thread from an open Linear issue |
| `t` | `trex_threads` | Go to a thread, those at attn first |
| `a` `w` `s` | `trex_threads_attn`, `_working`, `_settled` | Go to a thread in that state. A settled one is reopened |
| `d` | `trex_settle` | Settle the thread of the focused session, and go to the home session |
| `h` | `trex_home` | Go to the home session |
| `shift+d` | `trex_delete_current` | Settle and delete the thread of the focused session. Asks first when work would be lost |
| `x` | `trex_delete` | Delete a settled thread. Asks again when work would be lost |
| `r` | `trex_routines` | Routines: new, run now, edit, enable, disable, delete |

To bind a key yourself, or another key: `rex.bind("ctrl+f>g",
"trex_threads")`, after the `setup` line.

When you change the user's Rex config:

1. Run `rex keymap --json` first and look for the key. A new binding
   takes the place of an old one with no warning, so a key that is in use
   must not be given to trex unless the user says so.
2. Make the change, then run `rex config reload`.
3. Run `rex keymap --json` again: `diagnostics` must be empty, and the
   key must show the action you meant.

You cannot press the user's keys or see their menus. To do what a menu
does, run the command: `trex new` for the new-thread menus, `trex list`
for the lists, and the `trex routine` commands for the routines menu. To
show the user a thread, tell them its name, or select its session with
Rex if they ask.

## Rules

- Use trex when the user asks for a thread, or for work to go on in the
  background in its own worktree. For a quick change in the current
  directory, do the work yourself.
- Do not make a worktree by hand for a thread, and do not start an agent
  in a plain Rex tab in place of a thread: trex would not know of either.
- Settle, reopen, or delete only the threads you started, unless the user
  names another.
- Do not edit the files under trex's state folder. Use the commands.
- A thread may run on another machine. `trex` acts on the machine it runs
  on; for another one, run it there: `rex -S HOST` names the machine for
  Rex commands, and `ssh` reaches its shell.
