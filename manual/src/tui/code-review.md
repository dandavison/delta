# Code review

You can write comment threads on the lines of a diff or a file. Use them to review your own changes, a coding agent's changes, or a GitHub PR, and to discuss the code with a coding agent. Comments are stored on your machine. Nothing is sent to GitHub unless you sync a review.

## Writing comments

`i` writes a comment on the line or file header under the cursor, or a reply to the thread under the cursor. You can comment on:

- uncommitted changes, in `git diff`, `git diff --cached` and the status view
- a commit, on its row in `git log`, or on a line or file of its diff in `git show` and `git log -p`
- a branch, in its review (see below)
- a whole file, opened with `.` or with `delta tui <file>`. This also works outside a git repository. There, comments are kept for the file's directory, or for the directory given with `--root <dir>`.

| key | action | binding |
|---|---|---|
| `i` | comment on the line or file under the cursor, or reply to the thread | `root.write_comment` |
| `alt+i` | comment, starting with the text of the line, to edit into what the line should be | `root.write_comment_with_line_text` |
| `e` | edit your comment | `root.edit_comment` |
| `K` | delete the comment | `root.discard` |
| `@` | send a message to a coding agent | `root.message_agent` |

In the comment box, `enter` or `ctrl+s` saves, `@@` saves and asks a coding agent to respond (see [Coding agents](#coding-agents)), `shift+enter` or `ctrl+j` starts a new line, `ctrl+z` and `ctrl+shift+z` undo and redo, and `esc` closes the box, asking first if you have changed the text. Inside tmux, `shift+enter` works only with tmux's `extended-keys` option on. Comments are rendered as markdown. `up` and `down` move through a thread one comment at a time.

A thread stays on its line when the code changes. If the line is edited, the thread is marked as having a changed line. If the line is deleted, the thread is marked outdated.

## Reviewing a branch

`R R` opens the current branch's review: the diff of the branch against its base, with its threads. The base is the base of the branch's GitHub PR. If the branch has no PR, it is the repository's default branch on GitHub. A review is shared by all worktrees of the repository.

- `R t` lists the review's threads. Type words to filter the list, and press `enter` to go to a thread.
- `i` on the summary row at the top comments on the whole review.
- `g r` refreshes the review, including what is on GitHub.

## GitHub PRs

GitHub features need the [`gh`](https://cli.github.com/) command, logged in to GitHub. If the branch has a GitHub PR, its review shows the PR's state and description, and other people's review comments.

- Your new comments go into your draft review. `p` makes a comment local-only, or moves it back into the draft review. A local-only comment is never posted. Comments on the PR description and on the whole review are always local-only.
- `R s` syncs the review with GitHub. It copies the PR's reviews from GitHub, and adds the comments in your draft review to your pending review on GitHub. You then submit the review on GitHub. If the branch has no PR, `R s` asks whether to create a draft PR.
- GitHub accepts a comment only on a line within 3 lines of a change. A comment on another line is kept local-only.
- `x` marks a file as viewed on GitHub. `o` opens the comment or line under the cursor on GitHub, and `R o` opens the PR.
- `b b` checks out a PR, given its number or URL.

delta asks before it does anything on GitHub that other people can see. It never pushes or pulls. Before you sync, push the branch so that GitHub has the same commits as your branch. If they differ, a row above the diff shows how, and the command to run where git can run it safely.

## Coding agents

Press `@` on a thread to send a message to a coding agent, or anywhere else to send one about the whole review or file. The agent's progress and its reply appear in the thread. The thread's border pulses until the agent replies.

The quickest way to ask an agent about a line is to write your comment and finish it by typing `@@`: this saves the comment and asks the agent to respond to it, in one step. A pasted `@@` is text.

`@<name>` in a message sends it to the agent of that name. Typing `/` in the empty `@` prompt lists prompts to send: `walkthrough`, `review`, and prompts of your own. In a prompt, `{range}` is replaced with the review's commit range. A prompt starting with `@` is read from that file:

```gitconfig
[delta]
    agent-prompt = bugs Look for bugs in {range}
    agent-prompt = style @~/prompts/style.md
```

### Which agent session gets the message

An agent session is a conversation with an agent, with its history. A message can go to a new session or to one that exists already. If it exists, what matters is whether another program, such as the agent in your terminal, has it open:

| the session | how delta knows | how the message gets there | how progress and the reply come back | what you set up |
|---|---|---|---|---|
| is new | `choose-session` prints `new <agent>`, or you press `enter` at the prompt for an ID | delta runs the agent's ACP command as a child process: `session/new`, then `session/prompt` with the message | `session/update` notifications on the process's stdout are progress. The agent's last text before the turn ends is the reply | `agent = <name> <ACP command>`, such as `claude-agent-acp` |
| exists, and no program has it open | `choose-session` prints `<session> <agent>`, or you type the ID | as above, but with `session/resume`, or `session/load` if the agent can't resume | as above | as above |
| is open in another program, and its agent is listening | `delta tui threads listen` holds a lock file while it runs | the message is written to delta's SQLite database. `threads listen`, which polls it, prints the message and exits, which wakes the agent | the agent runs `delta tui threads progress` and `delta tui threads reply`, which write to the database | the agent has delta's skill, and you ask it to listen |
| is open in another program, and its agent is not listening | `choose-session` prints `<session> <agent> live` | delta runs `live-session-command` with the message on stdin. The command might paste it into the agent's terminal | the command's stdout: JSON lines, `{"type":"progress","body":"..."}` and `{"type":"reply","body":"..."}`. The command has to get these from the agent somehow, such as from its transcript file | `live-session-command` |

ACP is the [Agent Client Protocol](https://agentclientprotocol.com): JSON-RPC over the agent process's stdin and stdout. delta runs one process for each message, and it exits after the reply. The session's ID is stored with the agent's comments, so that the next message in the thread resumes the same session.

If a session is open in another program and there is no way to send to it, delta refuses to send the message.

Only one program at a time can use a session. If two do, messages can be lost. delta can't tell whether another program has a session open, so it relies on you, or on your `choose-session` command, to say so.

Once an agent has replied in a thread, your later messages in that thread go to the same session. In a new thread, a message goes to the agent that is listening, if there is one. Otherwise you choose a session.

### An agent that is listening

1. Give the agent the instructions printed by `delta --agent-instructions`, for example as a skill.
2. Ask the agent to listen for messages from delta. It runs `delta tui threads listen`, which waits for a message. The agent listens to the worktree or directory it runs in; if the TUI is in another one, tell the agent which.

If several agents are listening, mention the one the message is for, as `@<name>`.

### An agent that delta starts

Tell delta how to start each agent, with a command that speaks the [Agent Client Protocol](https://agentclientprotocol.com):

```gitconfig
[delta]
    agent = claude claude-agent-acp
    agent = codex codex-acp
```

delta asks for the ID of the session to continue. Press `enter` with no ID for a new session. If you have several agents, mention the one you want, as `@claude`.

The agent runs until it has replied. `ctrl+c` stops it, and so does quitting delta. It works with its own settings, but anything it asks permission for is refused. While it is working, it can't be sent another message.

### Choosing a session

To choose a session from a list instead of typing its ID, set `choose-session` to the name of a command of yours. It is given the terminal, so it can run a program such as fzf:

```gitconfig
[delta]
    choose-session = pick-session
    command = pick-session my-sessions | fzf
```

The command prints one of these:

| printed | the message goes to |
|---|---|
| `new <agent>` | a new session |
| `<session> <agent>` | that session, which no program has open |
| `<session> <agent> live` | that session, which is open in another program |
| `<session> <agent> copy` | a copy of that session, which stays as it is |

### A session that is open in another program

Set `live-session-command` to a command that sends a message to the program. It gets the message on stdin, and what it prints is posted as the reply:

```gitconfig
[delta]
    live-session-command = my-send-to-session {agent} {session}
```

How to do this depends on the program. For an agent in a terminal, the command can paste the message into it. Check first that the agent is ready for it: if the agent is asking for permission, `enter` could approve it, and if the agent has exited, the message would go to your shell.

### A command for every message

To have delta start a command for each message instead, set `send-message-command`. The command runs with `sh -c` in the repository's root, with the message on stdin and `DELTA_BRANCH`, `DELTA_AGENT`, `DELTA_COMMIT`, `DELTA_THREAD` and `DELTA_TARGET` in its environment. What it prints to stdout is posted as the reply when it exits with status 0. A line of JSON on stdout, `{"type":"progress","body":"..."}` or `{"type":"reply","body":"..."}`, updates the thread while it runs. `ctrl+c` stops the command.

## Walkthroughs

A walkthrough is a branch's diff in chapters, in an order that explains the change, with an explanation for each chapter. Ask an agent to write one, for example with the `walkthrough` prompt (`@` then `/`). When a review has a walkthrough for the branch's latest commit, `R R` opens it, and `R w` switches between the walkthrough and the ordinary diff.

## Command line

`delta tui threads` reads, writes and imports comments, and `delta tui review` syncs reviews with GitHub. They are for scripts and agents; see `delta tui threads -h` and `delta tui review -h`.

## Storage

A repository's comments are stored in a SQLite database at `<git dir>/delta/delta.sqlite3`, where `<git dir>` is the main worktree's `.git` directory. Comments on files outside a git repository are stored in `$XDG_DATA_HOME/delta/delta.sqlite3`, or `~/.local/share/delta/delta.sqlite3` if `XDG_DATA_HOME` is not set. Comments that earlier versions of delta stored as JSON files are imported into the database.

## Comment styles

By default, each thread is drawn in a box, in a light or a dark theme for delta's light or dark mode. Comments are drawn with these delta options, which can be set in `[delta]` or in a feature: `comment-style`, `comment-author-style`, `comment-timestamp-style`, `comment-timestamp-format`, `comment-count-style`, `comment-decoration-style`, `comment-link-style`, `comment-editor-style`, `comment-editor-decoration-style`, `comment-draft-style`, `comment-pending-style`, `comment-submitted-style`, `comment-local-only-style`, `comment-pulse-style` and `comment-pulse-timeout` (seconds). `delta tui --show-config` lists them with their values.
