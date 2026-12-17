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

**Status: early.** trex starts Claude Code only; Codex and Pi are next. The
Rex keys and pickers that drive it are not in this repo yet. See
[TODO.md](TODO.md) for what is decided, what is built, and what is left.

## Install

trex needs macOS, Rex, git, and Rust.

```sh
git clone https://github.com/sethawright/t-rex ~/code/trex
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
trex new --issue ENG-123                 # from a Linear issue
trex issues                              # your open Linear issues
trex list
trex list attn                           # only the threads that need you
trex settle                              # the thread of the current directory
trex reopen api/add-health-check
trex status
```

## Configure

`~/.config/trex/config.toml`. Each setting of a new thread comes from the first
place that has it: the command line, the project's section, `[defaults]`, then
what trex does unasked.

```toml
project_dirs = ["~/work", "~/code"]   # where --project NAME looks
scratch_dir = "~/scratch"             # where threads with no project work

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

### Linear and pull requests

`trex new --issue ENG-123` starts a thread from a Linear issue. The branch is
the name Linear suggests, and the agent's first message is the issue's title
and description. An issue ID in a thread's name or prompt links the thread to
the issue and changes nothing else.

The watcher looks up each open thread's pull request by its branch with `gh`.
When the pull request is merged or closed, the thread is settled.

## License

[MIT](LICENSE)
