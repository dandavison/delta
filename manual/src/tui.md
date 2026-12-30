# TUI mode

`delta tui` is an interactive git client and pager based on a fork of [gitu](https://github.com/altsem/gitu).

**The TUI is experimental: config and behavior may change backwards-incompatibly.**

See the [README TUI section](https://github.com/dandavison/delta/#tui-mode) for videos.

The first key to know is `?`: it lists the actions available on the row under the cursor, and their keys.

For full help, give your agent the output of `delta --agent-instructions` (it's formatted as a skill), and see `delta tui --help` and `delta tui --show-config`, or give these to your agent too.

## What you can do

1. Read diffs, commits, logs and blame as delta renders them, in place of `less`, including diffs piped from other programs such as `gh pr diff`: fold files and hunks, and move by line, hunk, file or commit.
2. Stage, unstage and discard files, hunks or single lines, in any layout, including side-by-side; apply or reverse a commit's changes, or part of them, in your working tree.
3. Open the line under the cursor in your editor. Go from a log into a commit and from a commit into a file, and back out again.
4. Write comment threads on lines and files of uncommitted changes, commits, branches and whole files, to review your own or a coding agent's work. Threads stay on their lines as the code changes.
5. Review a branch: its diff against its base, with its comment threads.
6. Discuss code with a coding agent: send it a message from a thread, and see its progress and reply in the thread. An agent's comments that you haven't answered stand out.
7. Review a GitHub PR: see its state, CI checks, description and other people's comments, mark files as viewed, and post your comments to your pending review on GitHub. Create a draft PR, and check out a PR by number or URL.
8. Read a branch's diff as a walkthrough written by an agent: in chapters, in an order that explains the change.
9. Change the git command in view: edit it, hide files, show only some files, or widen or narrow the diff context.
10. Turn side-by-side, line numbers, difftastic, markdown rendering and your own delta features on and off, and try delta's themes on the screen in view.
11. Commit (including amend and fixup), and manage branches, remotes and stashes; fetch, pull and push; merge, revert and cherry-pick; reset; rebase, editing an interactive rebase's list of commits to reorder, reword, edit, squash, fix up and drop them.
12. See the repository's status: staged, unstaged and untracked files, stashes and recent commits. It refreshes when the repository changes outside.
13. Open any file whole, with its comment threads, also outside a git repository. Markdown files are rendered, with foldable sections, images, and diagrams drawn from code blocks.
14. Search the screen. Search the repository and find files with a live pipeline: a shell pipeline such as `rg foo | sort | delta filter src`, which runs again as you edit it, with a preview of the result under the cursor.
15. Run your own shell commands and git views from a key, on the commit, file, branch or line under the cursor.
16. Copy a commit's hash, diff a commit against `HEAD`, and list branches and tags.
17. Read and write comments and reviews from the command line, for scripts and agents.
18. See the actions available on the row under the cursor, and their keys, with `?`; rebind any key, and use the mouse.

## Setup

In git config:

```gitconfig
[core]
    pager = delta
[pager]
    diff = delta tui
    show = delta tui
    log = delta tui
    status = delta tui
[sequence]
    editor = delta tui sequence-editor
```

With this, `git diff`, `git show`, `git log` and `git rebase -i` open in the TUI, and `git status` opens its status view. `delta tui` on its own also opens the status view.

## Getting around

The TUI shows a stack of views. The first is the one you started in: `git log`, `git diff`, `git show`, or status. `right` goes in and `left` comes back out:

- `right` on a commit opens it as a new view on top. `right` on a folded file or hunk unfolds it.
- `enter` does the same for a commit, but on a file, hunk or line it opens your editor there.
- `left` folds what you unfolded, and otherwise returns to the view below.

So from `git log` you can go `right` into a commit, `right` into a folded file, `enter` into your editor at a line, and then `left` back out to the log.

A patch opens with its files folded, one row each, which `tab` or `right` unfolds. `start-folded = false` opens them unfolded, and `start-folded = auto` folds only `git log -p` and a patch of more than one file that does not fit on the screen.

Other basics: `j` / `k` move by line and `ctrl+down` / `ctrl+up` by file, hunk or commit; `tab` folds; `s` stages and `u` unstages; `q` goes back, and quits from the first view. `?` lists the keys that apply to the row under the cursor.

## Configuration

The TUI is configured in git config, beside delta's own options: in your `[delta]` section, or in a `[delta "feature"]` section of your own. For example, to fold a patch only when it does not fit on the screen, and to fold each file to the row of delta's file header with its name rather than to its `git diff --stat` row:

```gitconfig
[delta]
    # Fold a patch of more than one file that does not fit on the screen.
    start-folded = auto
    # Fold each file to delta's row with its name.
    file-folded-style = file-style
```

Every setting is listed under [TUI config](./tui/configuration.md#tui-config).

## An example config

A fuller config, with ideas for making the TUI look nice. Each part is explained in the sections below: [Log and commit formats](./tui/configuration.md#log-and-commit-formats), [Color themes](./tui/configuration.md#color-themes) and [TUI config](./tui/configuration.md#tui-config).

```gitconfig
[pager]
    diff = delta tui
    show = delta tui
    log = delta tui

# Everything below is optional: suggestions to show what is available.

[pretty]
    commit-format = tformat:%n%n▸ %h %C(blue)%an %C(blue)%ar%C(auto)%d%C(reset)%n%n    %C(green)%s%C(auto)
    commit-format-full = tformat:%n%n▸ %h %C(blue)%an %C(blue)%ar%C(auto)%d%C(reset)%n%n%w(0,4,4)%C(green)%s%C(reset)%n%+b

[delta]
    # Must match the first line of the [pretty] formats above, so that each
    # commit is one cursor stop.
    commit-regex = ^([*|\\\\/ ]*▸|commit )
    commit-decoration-style = blue ol
    # Styles go in a feature rather than here, so that themes (`T`) can
    # override them.
    features = my-theme

    # The TUI's own settings. delta itself does not use them.
    # Arguments of the git log and git show that the TUI runs itself
    # (`l l`, `right` on a commit).
    log-args = --stat
    log-args = --date=relative
    log-args = --pretty=commit-format
    show-args = --pretty=commit-format-full
    # A view of your own; use H to bind features, views, and commands to keys.
    view = ignore-whitespace {command} -w

[delta "my-theme"]
    file-decoration-style = magenta ul
    file-added-label = •
    file-modified-label = •
    file-removed-label = •
    file-renamed-label = •

# delta's collection of themes, for `T` to step through:
# [include]
#     path = /path/to/delta/themes.gitconfig
```

## Reference

The detailed reference is split into pages for [keys](./tui/keys.md), [live pipelines](./tui/pipelines.md), [code review](./tui/code-review.md), and [configuration](./tui/configuration.md).
