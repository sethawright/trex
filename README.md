# trex

Threads on [Rex](https://www.superlogical.com/rex). A thread is one task: its
own git worktree, one coding-agent conversation, and a state.

| State | Meaning |
| --- | --- |
| **working** | The agent is running. |
| **attn** | The agent stopped and it is your move: it finished, asked a question, or needs an approval. |
| **settled** | Dealt with for now. The Rex session is closed. The worktree, the branch, and the conversation stay. |

The model comes from T3 Code's threads. Rex supplies the sessions, and the
agent's status through its Program Status Protocol, so trex needs no hooks in
the agent.

**Status: early.** trex starts Claude Code only, and runs from a shell. See
[TODO.md](TODO.md) for what is decided, what is built, and what is left.

## Install

trex needs macOS, Rex, git, and Rust.

```sh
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
trex list
trex settle                              # the thread of the current directory
trex reopen api/add-health-check
trex status
```

A new thread gets a worktree at `~/worktrees/<project>/<slug>` on a new branch,
and a Rex session labeled `<project>/<slug>` with the agent in its `agent` tab.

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
```
