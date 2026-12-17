# trex: requirements and to-do

trex puts T3 Code's thread model on Rex. A thread is one task with its own
workspace, one agent conversation, and a state. This file records what was
decided, what is built, and what is left.

## Terms

| Term | Meaning |
| --- | --- |
| Project | A repo. Its name is the folder name of its main checkout. A thread may have none. |
| Scratch thread | A thread with no project. It works in its own folder under `scratch_dir` and is filed under the name `scratch`. |
| Thread | One task. It has a name, a project, a workspace, an agent, and a state. |
| Workspace | Where a thread works: its own worktree and branch (`worktree`), or the main checkout (`checkout`). |
| Agent | Claude Code, Codex, or Pi. One agent conversation per thread. |
| Model | Written `agent/model`. The part after the first slash goes unchanged to the agent's `--model`. |
| Session | The live Rex session of a thread. It exists only while the thread is not settled. |
| State | Working, Attn, or Settled. |
| Settle / Reopen | Settle closes the session and keeps everything else. Reopen rebuilds the session and resumes the conversation. |
| Panel | An on-demand tab in a thread's session: `shell`, `files`, or `git`. |
| Link | A thread's Linear issue and its pull request. |
| Automation | A saved prompt with a schedule. Each firing is a run, and a run makes a thread. |
| Host | The machine a thread lives on: its workspace, agent, and record are there. |
| Local / remote | A local thread is on the machine in front of the user. A remote thread is on another Rex host. |

## Decisions

- **Host.** A thread can start on any Rex host: the machine in front of the
  user (local) or another one (remote), as in T3. The host is a fourth setting
  of a new thread, beside workspace, base, and model, with a default.
- **trex knows only its own machine.** Each host has the binary, its own
  thread store, and its own watcher. Reaching another host is Rex's job: the
  Lua actions run `trex` on the chosen host and merge the lists, as the project
  and worktree pickers already do.
- **Automations belong to a host** and run there. One on a laptop does not run
  while the laptop sleeps, so an always-on machine is the usual place.
- **States.** Working when the agent reports `working`. Attn when it reports
  `blocked`, `done`, `idle`, or `error`. Settled when the user settles, when an
  untouched automation run reports `done`, or when the thread's PR is merged or
  closed. A message to a settled thread reopens it.
- **Status source.** Rex's Program Status Protocol (OSC 7501), read from the
  event stream. No per-agent hooks. Only the `agent` tab drives a thread's
  state.
- **Naming.** From a Linear issue: the branch is Linear's suggested branch
  name, unchanged; the folder and session label are the part after the last
  slash. Otherwise: a generated dashed slug with no type prefix, used for the
  branch, folder, and label. A number is appended on a collision.
- **Slug and title.** The slug is fixed at creation. The title is for people
  and may change later.
- **Paths.** Worktrees go in `~/worktrees/<project>/<slug>`. The session label
  is `<project>/<slug>`. Thread records go in `~/.local/state/trex/threads/`.
- **Projects.** `project_dirs` in the config lists the folders that hold
  projects. A project is named by its folder, or given as a path. If the repo
  is not on the host, trex refuses; it does not clone.
- **Settle keeps the worktree and the branch.** Cleanup is a separate command.
- **Sessions start small.** A new thread opens with only the `agent` tab.
- **Active threads use Rex's own session switcher and sidebar.** trex has its
  own list only for settled threads.
- **Settings.** Workspace, base branch, and model are each resolved from the
  first place that sets them: the pick or flag, the automation, the project's
  config section, `[defaults]`, then built-in behaviour.
- **Language.** Rust, one binary. The watcher is a subcommand, not a Lua
  script. Rex Lua only binds keys and shows pickers.
- **Left out.** Snooze, pinning, thread groups, per-turn diffs, side chats,
  the Subagents and Device panels, webhooks, and a workflow engine.

## Done

- [x] Thread store: one JSON file per thread, written atomically
- [x] `trex new`: worktree and branch, record, Rex session, agent in an `agent` tab
- [x] Name from `--name`, or generated from the prompt by a small model, with a
      fallback to the prompt's first words
- [x] `trex settle`, by name or by the current directory
- [x] `trex reopen`, resuming the Claude Code conversation; starts fresh when
      the thread never got a message
- [x] `trex list`, with `--json`
- [x] Config file `~/.config/trex/config.toml` with `[defaults]` and
      `[projects.<name>]`
- [x] Flags `--workspace worktree|checkout`, `--base`, `--model`
- [x] `project_dirs` and `--project NAME`; a missing project is refused
- [x] Threads with no project: `--no-project`, in `scratch_dir`
      (default `~/scratch`)
- [x] Model stored on the thread and passed to Claude Code

- [x] `trex watch`: reads `rex events --all --json` and sets thread states;
      only the root status record of the thread's agent terminal counts
- [x] The watcher reads current statuses when it starts, and starts the event
      stream again when it ends
- [x] The agent's last reported status is stored on the thread
- [x] Resume is decided by whether the agent has a saved conversation, not by
      a flag
- [x] Config in the dotfiles (`~/dotfiles/trex/config.toml`), linked by
      `setup_dotfiles.sh`
- [x] `trex install`: a launchd job (`dev.trex.watch`) that keeps the
      watcher running; `trex uninstall` removes it; `trex status` reports it
- [x] First commit and a public GitHub repo (`sethawright/trex`)
- [x] README with the icon: a tyrannosaurus eating other dinosaurs, on a
      tile in Rex's colours
- [x] `trex projects`, `trex options`, `trex list --porcelain`, and
      `trex settle --session`, for the pickers
- [x] Rex actions in the dotfiles (`rex/threads.lua`), in the command palette
      under "Thread:": New, New with Options, Go to, Reopen Settled, Settle.
      New, Settle, and Reopen were run from the app on one machine, and the
      jump to the thread's session works. From a laptop against another
      machine they were run with stubbed prompts only.
- [x] Keys behind the `ctrl+f` prefix: `n` new, `o` new with options,
      `t` go to a thread, `d` settle, `g` git, `e` files, `enter` shell
- [x] Go to: a picker of every thread on every machine, attn first. A settled
      thread is reopened.
- [x] Panels `shell`, `files` (Neovim), and `git` (lazygit): go to the tab, or
      make it in the folder of the session's first tab. They are Rex actions,
      not a trex command, and work in any session. Settle closes them with
      the session.
- [x] `scripts/setup-trex` in the dotfiles builds and installs trex on a
      machine
- [x] New thread: one box; one word is the name, more is the first message
- [x] New with Options asks for the machine, project, workspace, base, and
      model, each starting at its default
- [x] Model menu: `models` in the config
- [x] Linear: `trex issues` lists your open issues; `trex new --issue ENG-123`
      uses Linear's branch name, and gives the agent the title and
      description. An issue ID in a name or a prompt links the thread. The
      key comes from `LINEAR_API_KEY` or `[linear] key_command`.
- [x] An issue's branch that exists already is carried on, not replaced
- [x] `ctrl+f` `i`: new thread from a picker of your open issues
- [x] Pull requests: `trex sync` finds each open thread's pull request by its
      branch with `gh`, and settles a thread once when its pull request is
      merged or closed. The watcher runs it every 10 minutes. Tested with a
      stand-in `gh`.
- [x] `trex list` and the thread picker show the issue and the pull request
- [x] List by state: `trex list attn|working|settled`, and `ctrl+f` then
      `a`, `w`, `s` for a picker of each; `ctrl+f` `d` settles
- [x] The Rex actions are in this repo, as `rex/trex.lua`, and stand alone:
      `setup{ prefix, panels }` defines them and binds the suggested keys.
      The README documents the keys and how to bind your own.
- [x] `trex delete THREAD` (also `trex clean THREAD`) removes a settled
      thread's worktree, branch, and record. It refuses when files are
      changed or commits are on no remote and no other branch; `--force` overrides. `trex clean`
      alone removes every settled thread whose pull request is merged or
      closed. `--dry-run` shows what would go. `ctrl+f` `x` deletes from a
      picker.
- [x] A thread record keeps the fields that its build does not know
- [x] Notifications through Rex, with a `[notify]` preference: an agent
      that stops (`attn`), a thread that trex settles (`settled`), and a
      pull request that appears or changes (`pr`). `trex notify` sends a
      test one. Rex shows one only from a terminal in a tab, so a `trex`
      tab opens without focus for a second.
- [x] Codex and Pi: start, model, status, and resume. Both report their
      status to Rex as Claude Code does, checked live. Pi takes a session ID
      up front; a Codex conversation is found by its directory and start
      time.
- [x] The model menu lists the models that Codex and Pi report, after the
      config's own `models`. Claude Code has no list, so its models come
      from the config.
- [x] A new thread with no name and no prompt is called `untitled`, and its
      agent waits. An empty box in Rex starts one.

## To do

### Repo

- [ ] README: a demo recording, as rex-fingers has

### Watcher and states

- [ ] Run `trex install` on every host, from the dotfiles install step
- [ ] `trex install` copies the installing shell's whole PATH into the job.
      Decide if it should keep only the folders that hold `rex` and `git`.
- [ ] After a rebuild, the watcher runs the old binary until `trex install`
      is run again. Make the build or the install step do that.
- [ ] Store the agent's last message on the thread
- [ ] New fields in the thread record need `#[serde(default)]`, so that a
      running watcher from an older build can still read records
- [ ] Decide what `trex list` shows for a thread whose session was closed by
      hand

### Agents

- [ ] Confirm that Claude Code comes up on the model that was chosen. Codex
      and Pi do.
- [ ] Two Codex threads that share one main checkout cannot be told apart:
      reopening either resumes the newest Codex conversation there
- [ ] Name a thread with the thread's own agent when Claude Code is missing

### Rex keys and pickers

- [ ] Run each action from the app on a laptop, for a thread on another
      machine
- [ ] Try the keys and the panels in the app
- [ ] A default host in the config. Today "New" uses the machine of the
      focused session.
- [ ] Offer the project of the focused session first in the project picker
- [ ] `ask` list in the config: which settings new-thread asks about. The rest
      use defaults.

### Links

- [ ] Start a real thread from an issue with `ctrl+f` `i`. The issue list and
      one issue's lookup are tested against Linear itself; a whole thread
      from an issue, and a real pull request, are not.
- [ ] Bind a project to Linear teams, so that an issue picks its project

### Automations

- [ ] Definitions in the config: name, schedule, project, prompt, and optional
      workspace, base, and model
- [ ] An automation uses the defaults unless it sets its own preferences
- [ ] `trex` subcommand that writes a `launchd` job on its host for each one
- [ ] A run opens a normal, visible thread with an interactive agent
- [ ] A run settles itself when the agent reports `done` and the user has not
      touched it. If the agent needs the user, the thread goes to Attn.
- [ ] Keep the agent's last message on a settled run, to show in the picker
- [ ] Destination: a new thread each run, or continue one thread
- [ ] Run now, pause, resume

### Browser access

- [ ] Give every thread's agent access to the user's real Chrome and all of
      its tabs
- [ ] One route that works for Claude Code, Codex, and Pi
- [ ] A local thread reaches Chrome on the same machine. A remote thread must
      reach Chrome on the laptop from its host.
- [ ] Decide: do automation runs get browser access? Suggested: off unless an
      automation turns it on.

## Open questions

- Rename an untitled thread once it has a first message, as T3 does. The
  slug names the branch and the folder, so only the title can change.

- Notifications as Rex's own in-app notice, like "Config reloaded". Rex
  1.0.1 has no call that shows one: its API, its client actions, and the app
  itself offer only `client.notice.dismiss`. Ask Superlogical for one.


- Which tool attaches to the running Chrome profile, and what Chrome needs to
  allow it
- Whether automation runs get browser access
- Whether a fuller thread picker is wanted, with the Linear title and the
  agent's last message, beside Rex's own switcher

## Later, if wanted

- Scripts that run when a worktree is created (setup) or when a thread settles
  (stop the dev server, clean up), as T3's `t3.json` has
- Settle after a number of days with no activity
- Refresh a thread's title from the agent's session name or terminal title
- Open the thread's dev server or PR in the browser with `rex open`
