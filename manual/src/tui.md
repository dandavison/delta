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
14. Search the screen. Search the repository and find files with a live pipeline: a shell pipeline such as `rg foo | sort | delta filter src`, which runs again as you edit it, with a preview of the result under the cursor. Define your own apps of the same kind over any command, such as a search of your notes or of Notion.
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

Every setting is listed under [TUI config](#tui-config).

## An example config

A fuller config, with ideas for making the TUI look nice. Each part is explained in the sections below: [Log and commit formats](#log-and-commit-formats), [Color themes](#color-themes) and [TUI config](#tui-config).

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

## Keys

Everything the TUI does. `h` or `?` shows what is available for the row under the cursor. `? k` followed by a key lists the actions bound to that key, in the order they are tried, and marks with `*` the one that would run at the cursor.

A binding is rebound in the TUI config by the name in the last column, e.g. `bind = root.hide-file ctrl+k` in `[delta]`. A key can be bound to several actions: pressing it runs the first of them that applies at the cursor. For example, `+` widens the diff context, but on an image it makes the image larger. A binding you set is tried before the default bindings of the same key. Two of your bindings conflict when one key sequence starts with the other, as `g` and `g r` do; the TUI then shows an error and leaves out the second.

### Moving and searching

| key | action | binding |
|---|---|---|
| `j` / `k`, `down` / `up` | down / up a line, through a diff's lines too | `root.move_down_line` / `root.move_up_line` |
| `ctrl+j` / `ctrl+k`, `ctrl+down` / `ctrl+up` | down / up, stopping only at file headers, hunk headers and commits | `root.move_down` / `root.move_up` |
| `alt+j` / `alt+k`, `alt+down` / `alt+up` | next / previous section at the same level | `root.move_next_section` / `root.move_prev_section` |
| `alt+h`, `alt+left` | the file or commit containing the cursor | `root.move_parent_section` |
| `space`, `pagedown` / `pageup` | page down / up | `root.full_page_down` / `root.full_page_up` |
| `ctrl+d` / `ctrl+u` | half page down / up | `root.half_page_down` / `root.half_page_up` |
| `g g` / `G` | top / bottom | `root.move_top` / `root.move_bottom` |
| `ctrl+e` / `ctrl+y` | scroll down / up without moving the cursor | `root.scroll_view_down` / `root.scroll_view_up` |
| `/` | search | `root.search` |
| `n` / `N` | next / previous match | `root.search_next` / `root.search_previous` |
| (none) | search backward | `root.search_backward` |
| `,` | search the repository (see [Live Pipelines](#live-pipelines)) | `root.search_repo` |

A search is a regex over the text on screen, and moves to the first match as you type; `enter` keeps it and `esc` goes back to where you were. Case is ignored unless the search has a capital. A match inside a fold is unfolded.

### Opening, folding and going back

| key | action | binding |
|---|---|---|
| `right` | open the commit, branch, tag, stash or blame line as `git show`; unfold a folded file or hunk | `root.show_or_unfold` |
| `enter` | open the commit, branch, tag, stash or blame line as `git show`; open a file, hunk or line in your editor | `root.show` |
| `alt+enter` | open a file, hunk or line in the editor set by `alt-editor` | `root.show_in_alt_editor` |
| `.` | open the file under the cursor whole, at the cursor's line; with no file under the cursor, find a file (see [Live Pipelines](#live-pipelines)) | `root.open_file` |
| `left` | fold what you unfolded on this screen, if the cursor is in it; otherwise go back | `root.fold_or_back` |
| `q` `esc` | go back; on the first screen, quit | `root.quit` |
| `tab` | fold / unfold | `root.toggle_section` |
| `shift+tab` | fold every file; again, unfold everything | `root.toggle_all_sections` |
| `g s` | status view, from any view | `root.status` |
| `g r` | refresh | `root.refresh` |

- `left` folds a section you unfolded on this screen (with `right` or `tab`) when the cursor is on it or anywhere inside it, and moves the cursor onto it. So `right` then `left` returns to where you were, whether `right` opened a commit or unfolded a file. On the first screen `left` does not quit.
- `right` on a blame line opens its commit at that line. `enter` opens a file in the editor named by the first of `GITU_SHOW_EDITOR`, `VISUAL`, `EDITOR` and `GIT_EDITOR` that is set, at the hunk or line.
- In `git log -p`, the second `shift+tab` folds every commit and the third unfolds everything.
- `git diff --stat` opens with every file folded to its stat row; `tab` unfolds a file to its diff. A patch asked for with its stat (`git log -p --stat`, `--patch-with-stat`) has each file headed by its stat row, unfolded. `git log --stat` and `git show --stat` show git's own stat. A patch of more than one file that does not fit on the screen, and `git log -p`, open with their files folded (`start-folded = auto`); `start-folded = true` or `false` opens every patch folded or unfolded. A folded file shows its stat row (`file-folded-style = diffstat`), or the row of delta's file header with its name (`file-folded-style = file-style`). A file unfolded with `tab` keeps that row as its header, in line with the folded files around it; once everything is unfolded, as a patch that opens unfolded is, files are headed by delta's file headers, until `shift+tab` folds everything again.

### Staging

| key | action | binding |
|---|---|---|
| `s` `u` `K` | stage, unstage, discard the file, hunk or line | `root.stage`, `root.unstage`, `root.discard` |
| `a` `v` | apply, reverse it | `root.apply`, `root.reverse` |
| `shift+down` / `shift+up` | select lines in a hunk, for the next of these to act on | `root.extend_selection_down` / `root.extend_selection_up` |

What is offered depends on the git command: `git diff` can stage; `git diff --cached` can unstage; `git diff <rev>`, `git show` and `git log -p` can apply and reverse, for example to undo part of a commit. In `git log -p`, each commit's diff is under the commit and can be folded, applied and reversed.

### Changing the git command

These run the git command again and render the view again.

| key | action | binding |
|---|---|---|
| `:` | edit the git command | `root.edit_git_command` |
| `backspace` | hide the file under the cursor | `root.hide_file` |
| `&` | set which files to show | `root.file_patterns` |
| `U` | set the diff context | `root.diff_context` |
| `+` / `-` | wider / narrower diff context | `root.wider_diff_context` / `root.narrower_diff_context` |

- `:` takes only read-only git commands: for example, add `--cached`, `-M` or `-S <text>`, or change `git log` to `git log -p`.
- `&` takes git pathspecs: `src !*_test.go` shows `src` without its tests.
- `U` takes a number of context lines, or `W` for the whole function; an empty answer restores the default. `+` and `-` step by powers of two: from git's 3 to 4, 8, 16, and back down to none.

### delta

| key | action | binding |
|---|---|---|
| `H` | list features, shell commands and views, and set their keys | `root.renderer_features` |
| `S` `L` `#` | side-by-side, line numbers, markdown rendering | `general.diff_renderer.feature_keys` |
| your keys | your features, shell commands and views | `general.diff_renderer.feature_keys` |
| `T` | theme mode | `root.renderer_themes` |

- In the `H` list, `up` / `down` move within a column and `left` / `right` between columns. `space` turns the selected feature on or off and keeps the list open; `enter` does so and closes it, runs a command, or opens a view. Typing a key makes it the selected item's key, and typing its own key removes it.
- In theme mode, `down` / `up` (or `tab` / `shift+tab`) step through the themes and a digit selects one; `ctrl+l` lists every theme, where typing searches. `enter` keeps the theme; `esc` or `q` puts back the one you had.

### Commits and other

| key | action | binding |
|---|---|---|
| `y` | copy the commit's hash | `root.copy_hash` |
| `d` | diff from the commit under the cursor to `HEAD` | `root.diff_to_head` |
| `Y` | list branches and tags | `root.show_refs` |
| `B` | blame the file of the diff line under the cursor | `root.blame` |
| `h` `?` | help | `root.help_menu` |
| `ctrl+z` | suspend; `fg` resumes | `root.suspend` |
| mouse | with `mouse-support`: click selects; a second click folds a section, or does what `enter` does; right-click does what `enter` does; the wheel scrolls | |

Blame is rendered by delta as it renders `git blame` (see delta's `blame-*` options). `--debug` shows the output of the commands the TUI runs.

### Menus

A menu opens with its key, lists what is in it, and closes with `q`, `esc` or `left`. A key starting with `-` turns a git argument on or off for the menu's commands. Bindings in a menu are named as in the [default config](https://github.com/dandavison/delta-tui/blob/main/src/default_config.toml), e.g. `branch_menu.checkout`.

| key | menu | in it |
|---|---|---|
| `b` | branch | `b` checkout a branch, or a GitHub PR by number or URL; `c` checkout new branch, `s` spin off, `m` rename, `K` delete |
| `c` | commit | `c` commit, `a` amend, `e` extend, `f` fixup, `F` instant fixup; `-a` `--all`, `-e` `--allow-empty`, `-v` `--verbose`, `-n` `--no-verify`, `-R` `--reset-author`, `-s` `--signoff` |
| `f` | fetch | `a` all remotes, `p` push remote, `u` upstream, `e` elsewhere; `-p` `--prune`, `-t` `--tags` |
| `F` | pull | `p` push remote, `u` upstream, `e` elsewhere; `-r` `--rebase` |
| `P` | push | `p` push remote, `u` upstream, `e` elsewhere; `-f` `--force-with-lease`, `-F` `--force`, `-h` `--no-verify`, `-n` `--dry-run` |
| `R` | review | `R` the current branch's review, `t` find a thread, `s` sync with GitHub, `o` open the PR on GitHub, `w` walkthrough or diff; see [Code review](#code-review) |
| `l` | log | `l` current branch, `o` other; `-n` limit, `-F` `--grep` |
| `m` | merge | `m` merge, `a` abort, `c` continue; `-f` `--ff-only`, `-n` `--no-ff` |
| `M` | remote | `a` add, `r` rename, `K` remove |
| `r` | rebase | `i` interactive, `e` onto elsewhere, `f` autosquash, `a` abort, `c` continue; `-i` `--interactive`, `-a` `--autosquash`, `-A` `--autostash`, `-k` `--keep-empty`, `-p` `--preserve-merges`, `-d` `--committer-date-is-author-date`, `-h` `--no-verify` |
| `X` | reset | `s` soft, `m` mixed, `h` hard |
| `V` | revert | `V` revert, `a` abort, `c` continue; `-e` `--edit`, `-E` `--no-edit`, `-s` `--signoff` |
| `A` | cherry-pick | `A` cherry-pick, `a` abort, `c` continue; `-e` `--edit`, `-n` `--no-commit`, `-s` `--signoff` |
| `z` | stash | `z` index and worktree, `i` index, `w` worktree, `x` keeping the index, `p` pop, `a` apply, `k` drop; `-u` `--include-untracked`, `-a` `--all` |

- `l l` and `l o` use `log-args`.
- `c a` amends the last commit; `c e` adds what is staged to it without editing its message. `c f` and `c F` open the log to choose the commit to fix up, where moving is as in the log and `enter` chooses (bindings `commit_picker.*`).
- `r i`, `V V` and `A A` act on the commit under the cursor.

### Interactive rebase list

With `sequence.editor` set as in Setup, `git rebase -i` opens its instruction list in the TUI. `r i` and `delta tui rebase <upstream>` open it directly; `r i` with no commit under the cursor opens the log to choose one. Commits are listed newest first, each drawn as the log draws it, with its action in front. Every action but pick is bold red, as each rewrites history.

| key | action | binding |
|---|---|---|
| `p` | pick | `rebase_todo.rebase_todo_pick` |
| `r` | reword | `rebase_todo.rebase_todo_reword` |
| `e` | edit | `rebase_todo.rebase_todo_edit` |
| `s` | squash | `rebase_todo.rebase_todo_squash` |
| `f` | fixup | `rebase_todo.rebase_todo_fixup` |
| `d` | drop | `rebase_todo.rebase_todo_drop` |
| `alt+j` / `alt+k`, `alt+down` / `alt+up` | move the commit down / up | `rebase_todo.rebase_todo_move_down` / `rebase_todo.rebase_todo_move_up` |
| `enter` | start the rebase | `rebase_todo.rebase_todo_start` |
| `q` / `esc` | leave; as git's sequence editor, call the rebase off | `rebase_todo.quit` |

Moving a commit, or marking one and moving on to the next, keeps the commits either side of the cursor in view, so you can see whether to go further.

Movement and folding in the list are bound separately from the main view, as `rebase_todo.move_down` etc.

### Lists and prompts

- A list to choose from, such as the branches to check out, is a finder (see [Live Pipelines](#live-pipelines)) with no command: typing filters it, as `delta filter` does; `down` / `up` (or `ctrl+n` / `ctrl+p`) move; `enter` chooses, or takes what was typed where the list allows that; `esc` / `ctrl+c` cancels. The lists of themes (`T`), features (`H`) and files (`&`) work the same way, and there `tab` / `shift+tab` also move. Bindings: `picker.next`, `picker.previous`, `picker.done`, `picker.cancel`.
- A prompt takes readline keys (`ctrl+a`, `ctrl+e`, `alt+b`, `alt+f`, `ctrl+w`, `ctrl+k`, `ctrl+u`, `ctrl+y`, `ctrl+t`); `enter` answers and `esc` cancels. `up` / `down` step through the history of `:`, `&` and `/`, kept per worktree. A prompt with a default shows it in parentheses, and an empty answer takes it.
- A question ending in `[y/n]` is answered by `y`; any other key answers no.

## Live Pipelines

`,` searches the repository and `.` finds a file. Each opens a finder: a command line, the list of what its command prints below it, and above it a preview of the item under the cursor. `enter` opens the item in the file view (a search result at its line), and `left` there comes back to the finder as you left it.

### The command line

The command line is a shell pipeline, which runs again as you edit it:

```sh
rg foo | sort | head -n 20 | delta filter src
```

- The first command lists the items: rg, grep, git grep, fd, find, ls, or a git command such as `git ls-files` or `git log`.
- Commands after it change what it prints: sort, uniq, head, tail, cut, tr and wc, and rg or grep given no files.
- `delta filter <terms>`, always last, filters the list as you type, as fzf does: terms match fuzzily, `'term` exactly (in quotes, as the shell would read the `'`: `delta filter "'term"`), `^term` at the start, `term$` at the end, and `!term` keeps the lines without the term. With `-e` (`--exact`) terms match exactly, and `'term` fuzzily. Changing only the terms never runs the command again. `delta filter` is a command of its own, which prints the lines of its input that the terms keep.

What the last command prints decides what the list holds, and so what is previewed and what `enter` opens: paths open their file (`fd`, `rg -l`); search results open at their line, drawn by delta (`rg`, `grep -n`); other text is listed as it is. So editing `rg foo` to `rg -l foo` or to `fd foo` changes the list, the preview and what `enter` opens.

The line runs as you edit it only when the TUI is sure it only reads: each command is one it knows, every option is one it knows, none runs other commands or changes files (such as rg's `--pre`, git's `-c` or find's `-delete`), and the line uses no other shell syntax: no `$`, backticks, redirection, `;`, `&&`, `||`, globs or `~`. The TUI runs each command itself, without a shell. While the line runs live it is boxed in bold lines (`finder-live-style`). Otherwise its box is dimmed, and once you stop typing the list says why it won't run, for example:

```
Won't run: rg's --pre runs other commands. Run it in your shell
Won't run: piping to an arbitrary command is not supported. Run it in your shell
Won't run: it uses the shell's >. Run it in your shell
```

A line still being typed, such as one ending with `|` or with a quote not closed, says nothing until `enter`. `enter` on a line that won't run runs nothing: the TUI never runs a command it can't be sure only reads.

### Keys in a finder

| key | action |
|-|-|
| `enter` | open the item, once the list is the output of the line as it is; otherwise run the line |
| `up` / `down`, `ctrl+p` / `ctrl+n` | move the cursor |
| `pageup` / `pagedown` (`fn+up` / `fn+down` on a Mac) | move the cursor a page |
| `left` / `right`, `ctrl+a`, `ctrl+e`, `ctrl+k`, `ctrl+w`, … | edit the line, as in any prompt; `left` and `right` never close the finder |
| `tab` / `shift+tab` | move the text cursor between the end of the command and the end of the filter's terms |
| `alt+up` / `alt+down` | earlier lines, kept per repository |
| `ctrl+l` | switch between the list and a tree of the files it lists |
| `ctrl+r` | replace every match of an rg search in its files with what you type |
| `alt+/` | the command palette: every key of the finder, or of the screen it is opened on, with what it does |
| `esc`, `ctrl+c` | close the finder |

### The tree

`ctrl+l` shows the files the list holds as a tree, as file explorers do, unfolded down to the file under the cursor, and back. `right` unfolds a directory and `left` folds it or goes to the directory above; a directory with no files listed under it shows what is on disk. Typing in the tree gives a path from the repository's root, which `tab` completes from disk: `enter` goes to it, or, after asking, creates it as an empty file, or a directory if it ends with `/`, with any directories it is in. `esc` clears what you typed.

### From the command line

`delta tui rg …`, `delta tui fd …`, `delta tui grep …` and `delta tui git grep …` open search over what the command prints, and `delta tui -- '<command line>'` over any command line given as one argument, such as `delta tui -- 'rg foo | sort'`. When the output is redirected or piped, or the input is piped, or the TUI won't run the line, they run it as it is, with its own output and exit code. So you can alias them:

```sh
alias rg='delta tui rg'
alias fd='delta tui fd'
```

For `git grep`, set delta tui as its pager rather than aliasing git; git starts its pager only when its output is a terminal:

```gitconfig
[pager]
    grep = delta tui
```

Output piped to delta tui is listed too: a list of paths opens as files, grep output as search results.

### Apps

A finder is an app: a live pipeline with its own preview and keys. `files` (`.`) and `search` (`,`) are apps, and so are `prs`, `issues` and `config`, which have no key until you give them one:

```gitconfig
[delta]
    feature-key = prs ctrl+g
    feature-key = issues ctrl+b
```

`delta tui --app <name>` opens an app alone: closing it quits.

You can define your own, over any command, with `app = <name> <part> <value>` lines in git config. For example, a search of Notion, with a `notion` command of your own that searches pages, prints a page as markdown, and writes a page to a markdown file and prints its path:

```gitconfig
[delta]
    app = notion source notion search {query}
    app = notion items json
    app = notion debounce 300ms
    app = notion preview markdown notion show --no-comments {url}
    app = notion enter open $(notion pull {url})
    app = notion ctrl+o run open {url}
    feature-key = notion ctrl+n
```

The parts:

- `source`: a shell command whose output lines are the items, run in the repository's root. `{query}`, a word of its own, is the word you type in its place: the line is the command with your word there, and runs again as you edit it. delta tui passes the word as one argument, never read by a shell, and refuses it where it would make a command it knows run other commands, as `--pre=sh` would in `rg {query}`.
- `items`: `rows` (the default), read by what the command prints, as above; or `json`: each line an object with `display` (what the list shows), optionally `match` (what the filter matches) and `id` (what keeps the cursor on an item when the list is made again), and any other fields.
- `preview`: `file <path> [<line>]`, `markdown <command>` (rendered by delta), or `rows <command>` (shown as the command prints it, colors included).
- a key, such as `enter` or `ctrl+o`: `open <path> [<line>]` opens the file view, `edit <path> [<line>]` your editor, `alt-edit <path> [<line>]` your alt editor, `review <number or URL>` a GitHub PR's review, and `run <command>` runs a shell command. An app's keys take a modifier, as letters are typed into the line.
- `query`: the word the line starts with, selected, so that what you type first replaces it.
- `debounce`: how long typing must stop before the command runs again, such as `300ms`, for a command that calls a remote service.

In a command, `{name}` is the item's field of that name, quoted for the shell (so it must not be inside quotes of the command's own), and `$(<command>)` is what the command prints. The rows of `items rows` have the fields `text`, and for paths and search results `file` and `line`. `delta tui --show-config` lists every app with its parts, and what is wrong with an app's config is shown when the TUI starts.

## Code review

You can write comment threads on the lines of a diff or a file. Use them to review your own changes, a coding agent's changes, or a GitHub PR, and to discuss the code with a coding agent. Comments are stored on your machine. Nothing is sent to GitHub unless you sync a review.

### Writing comments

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

### Reviewing a branch

`R R` opens the current branch's review: the diff of the branch against its base, with its threads. The base is the base of the branch's GitHub PR. If the branch has no PR, it is the repository's default branch on GitHub. A review is shared by all worktrees of the repository.

- `R t` lists the review's threads. Type words to filter the list, and press `enter` to go to a thread.
- `i` on the summary row at the top comments on the whole review.
- `g r` refreshes the review, including what is on GitHub.

### GitHub PRs

GitHub features need the [`gh`](https://cli.github.com/) command, logged in to GitHub. If the branch has a GitHub PR, its review shows the PR's state and description, and other people's review comments.

- Your new comments go into your draft review. `p` makes a comment local-only, or moves it back into the draft review. A local-only comment is never posted. Comments on the PR description and on the whole review are always local-only.
- `R s` syncs the review with GitHub. It copies the PR's reviews from GitHub, and adds the comments in your draft review to your pending review on GitHub. You then submit the review on GitHub. If the branch has no PR, `R s` asks whether to create a draft PR.
- GitHub accepts a comment only on a line within 3 lines of a change. A comment on another line is kept local-only.
- `x` marks a file as viewed on GitHub. `o` opens the comment or line under the cursor on GitHub, and `R o` opens the PR.
- `b b` checks out a PR, given its number or URL.

delta asks before it does anything on GitHub that other people can see. It never pushes or pulls. Before you sync, push the branch so that GitHub has the same commits as your branch. If they differ, a row above the diff shows how, and the command to run where git can run it safely.

### Coding agents

delta does not start coding agents. You run an agent yourself, for example in another terminal, and it waits for messages from delta and replies in the threads:

1. Give the agent the instructions printed by `delta --agent-instructions`, for example as a skill.
2. Ask the agent to listen for messages from delta. It runs `delta tui threads listen`, which waits for a message. The agent listens to the worktree or directory it runs in; if the TUI is in another one, tell the agent which.
3. In the TUI, press `@` on a thread, or anywhere else to send a message about the whole review or file, and type your message. The agent's progress and its reply appear in the thread. The thread's border pulses until the agent replies.

The quickest way to ask an agent about a line is to write your comment and finish it by typing `@@`: this saves the comment and asks the agent to respond to it, in one step. A pasted `@@` is text.

`@<name>` in a message sends it only to the agent that listens with `--agent <name>`. Typing `/` in the empty `@` prompt lists prompts to send: `walkthrough`, `review`, and prompts of your own. In a prompt, `{range}` is replaced with the review's commit range. A prompt starting with `@` is read from that file:

```gitconfig
[delta]
    agent-prompt = bugs Look for bugs in {range}
    agent-prompt = style @~/prompts/style.md
```

To have delta start a command for each message instead, set `send-message-command`. The command runs with `sh -c` in the repository's root, with the message on stdin and `DELTA_BRANCH`, `DELTA_AGENT`, `DELTA_COMMIT`, `DELTA_THREAD` and `DELTA_TARGET` in its environment. What it prints to stdout is posted as the reply when it exits with status 0. A line of JSON on stdout, `{"type":"progress","body":"..."}` or `{"type":"reply","body":"..."}`, updates the thread while it runs. `ctrl+c` stops the command.

### Walkthroughs

A walkthrough is a branch's diff in chapters, in an order that explains the change, with an explanation for each chapter. Ask an agent to write one, for example with the `walkthrough` prompt (`@` then `/`). When a review has a walkthrough for the branch's latest commit, `R R` opens it, and `R w` switches between the walkthrough and the ordinary diff.

### Command line

`delta tui threads` reads, writes and imports comments, and `delta tui review` syncs reviews with GitHub. They are for scripts and agents; see `delta tui threads -h` and `delta tui review -h`.

### Storage

A repository's comments are stored in a SQLite database at `<git dir>/delta/delta.sqlite3`, where `<git dir>` is the main worktree's `.git` directory. Comments on files outside a git repository are stored in `$XDG_DATA_HOME/delta/delta.sqlite3`, or `~/.local/share/delta/delta.sqlite3` if `XDG_DATA_HOME` is not set. Comments that earlier versions of delta stored as JSON files are imported into the database.

### Comment styles

By default, each thread is drawn in a box, in a light or a dark theme for delta's light or dark mode. Comments are drawn with these delta options, which can be set in `[delta]` or in a feature: `comment-style`, `comment-author-style`, `comment-timestamp-style`, `comment-timestamp-format`, `comment-count-style`, `comment-decoration-style`, `comment-link-style`, `comment-editor-style`, `comment-editor-decoration-style`, `comment-draft-style`, `comment-pending-style`, `comment-submitted-style`, `comment-local-only-style`, `comment-pulse-style` and `comment-pulse-timeout` (seconds). `delta tui --show-config` lists them with their values.

## delta features

`S` toggles side-by-side, `L` line numbers and `#` markdown rendering. Each enables or disables the feature whether or not your delta config enables it. This holds for the session; nothing is written to your `[delta]` config. difftastic, which needs [difftastic](https://github.com/Wilfred/difftastic)'s `difft` installed, has no key until you give it one, such as `feature-key = difftastic *`.

`H` lists these, `plus-minus-markers` (which keeps the `+`/`-` at the start of each line, for copying a diff as a patch; delta calls it `keep-plus-minus-markers`), and every feature defined in your git config as `[delta "name"]` (see TUI config), in a column beside your shell commands and views. The keys for using the list are under Keys; a key you give a feature there is saved in git config. Or set them yourself:

```gitconfig
[delta]
    feature-key = side-by-side e
    feature-key = line-numbers none
    feature-key = my-command ctrl+p
```

A feature key set here is used in place of that feature's default key; the other defaults stay. `none` removes a feature's default key. Giving a feature a key that another feature has by default takes it from that feature. A feature key is a character, or a key with modifiers written as bindings write keys, such as `ctrl+p`. A feature key replaces any default binding of the same key. If a binding you set with `bind` uses the same key, or a key sequence that starts with it, the feature key is left out; the TUI shows an error if you set the feature key yourself.

## Color themes

`T` enters theme mode. A row at the bottom of the screen names a theme, and the screen is rendered with it; its keys are listed under Keys. A digit selects the theme of that number, 0 being no theme (your own config as it is), so that two can be compared. Feature keys such as `S` still work, to see a theme side-by-side. A theme you keep is saved in git config.

A theme is overlaid on your delta config, after any features you turned on. The themes are those in your git config, as `delta --show-themes` finds them: features that set `dark` or `light`. To have delta's collection of themes, include its `themes.gitconfig` (see [Custom themes](./custom-themes.md)). Themes for the other background, light or dark, are only in the list.

A theme cannot change a setting made in `[delta]` itself, since those win over every feature. So that themes can restyle what you have styled yourself, put your styles in a feature of your own instead:

```gitconfig
[delta]
    features = my-style
[delta "my-style"]
    file-style = bold cyan
    file-decoration-style = magenta ul
```

delta's builtin features can be offered as themes too:

```gitconfig
[delta]
    diff-renderer-builtin-themes = diff-so-fancy
    # Set by theme mode; or set it yourself.
    diff-renderer-theme = my-theme
```

## Shell commands

Shell commands of your own can be run from a key, with the commit, file or branch under the cursor:

```gitconfig
[delta]
    command = open-pr gh pr view --web {commit}
    command = test-file cargo test -- {file}
```

`H` lists them in a column of their own, and a key is set for one as for a feature; `?` lists it by its name. Or set the key yourself, beside the feature keys:

```gitconfig
[delta]
    feature-key = open-pr p
```

The key runs the command with `sh -c` in the repository's root, so pipes, redirection and the rest of POSIX shell syntax work. It has `COLUMNS` and `DELTA_FEATURES` set as the TUI sets them for the delta it renders with, so a delta it runs renders as the screen is rendered, with the features and theme chosen in the TUI, though without the TUI's folds and counted stat rows. For example, to open the screen's git command as a web page (git drops colors in a pipe, hence `--color=always`):

```gitconfig
[delta]
    command = html {command} --color=always | delta | aha > /tmp/diff.html && open /tmp/diff.html
```

`{commit}`, `{file}` and `{branch}` are filled in, quoted for the shell, from the row under the cursor: a commit, a file or a line of its diff, or a branch (or a commit a branch points to). `{command}` is the git command the screen is showing, as `:` shows it. A command using one that is not there is not run, and the TUI shows which placeholder is missing. The TUI stays usable while the command runs, and renders its views again when it exits.

The command's output is not shown, unless with `--debug`; if a command fails, the TUI shows its exit code. One command runs at a time, and it cannot be cancelled. Commands need `sh`, so they do not run on Windows without one on the `PATH`.

## Views

A view is a `git diff`, `git show` or `git log` of your own, opened from a key, with the commit, file or branch under the cursor:

```gitconfig
[delta]
    view = diff-since git diff {commit}...
    view = word-diff {command} --word-diff
    view = ignore-whitespace {command} -w
    feature-key = diff-since D
    feature-key = word-diff W
    feature-key = ignore-whitespace w
```

The key opens the view on top of the one it is pressed on, as `right` opens a commit, and `left` goes back. `{commit}`, `{file}` and `{branch}` are filled in as for shell commands, but a view is not run by a shell: `{command}` is a word of its own there, standing for the words of the git command the screen is showing, so that a view such as `word-diff` or `ignore-whitespace` above changes the command in view. A view is a git command the TUI shows, run again after each change, and `:`, `U` and `&` change it as they change any other. A view that is not `git diff`, `git show` or `git log` is refused. `H` lists views in a column of their own.

## Log and commit formats

In a log, the cursor stops on each commit and `right` opens it. To do this, the TUI needs to find the first line of each commit. No configuration is needed if that line starts with `commit <hash>` or with the hash. This is true of git's built-in formats except `email`, with or without `--oneline` and `--graph`, and of a format of your own that starts with `%h` or `%H`.

If you use a format of your own whose first line starts with something else, the log opens with an error saying that no commits were found. Set `commit-regex` to a regular expression that matches the first line of each commit and no other line. The TUI takes the first word after the match as the commit hash. For example, for a format whose first line is `▸ <hash> …`:

```gitconfig
[pretty]
    commit-format = tformat:%n%n▸ %h %C(blue)%an %C(blue)%ar%C(auto)%d%C(reset)%n%n    %C(green)%s%C(auto)
[delta]
    commit-regex = ^([*|\\\\/ ]*▸|commit )
```

`[*|\\/ ]*` matches the characters that `--graph` adds at the start of the line, and `commit ` matches git's default format. In git config, write each backslash as two backslashes. If the hash is not the first word after the match, put it in a group named `commit`, for example `commit-regex = \\[(?<commit>[0-9a-f]{7,})\\]$` for a format that ends with `[%h]`.

To use a format only in the TUI, set `log-args` and `show-args`. The TUI adds them to the `git log` and `git show` that it runs itself (`l l`, and `right` on a commit), but not to a `git log` that you type:

```gitconfig
[delta]
    log-args = --pretty=commit-format
    show-args = --pretty=commit-format-full
```

delta renders the lines that match `commit-regex` with `commit-style` and `commit-decoration-style`, for example `commit-decoration-style = blue ol` for a blue line above each commit.

## As git's pager

The TUI finds the git command that started it and runs it again itself, in the same directory, after each change you make. git aliases are recognised.

With `--quit-if-one-screen` (as less's), output that fits on the screen is printed and the TUI exits. That leaves nothing to stage from, so it suits `log` better than `diff`:

```gitconfig
[pager]
    log = delta tui --quit-if-one-screen
```

Other programs that page a diff can use the TUI too, e.g. for `gh pr diff`:

```sh
export GH_PAGER='delta tui'
```

## Markdown rendering

The TUI renders markdown files in the file view (`.`), PR descriptions, and review comments. It also renders new markdown files in diffs while the `render-markdown` feature is enabled. Press `#` to toggle it, or enable it in git config:

```gitconfig
[delta]
    features = render-markdown
```

### Images

With `inline-images = sixel`, an image on a line of its own (`![alt](path)`) is drawn below that line in the file view. This needs a terminal that draws sixel graphics and reports its size in pixels. `inline-image-max-height` sets the largest part of the screen an image can take:

```gitconfig
[delta]
    inline-images = sixel
    inline-image-max-height = 60%
```

A fenced code block can also be drawn as an image, made from the block's text by a command that you set for the block's language. The command runs with `sh -c` in the markdown file's directory, gets the block's text on stdin, and prints the path of an image file. For example, for d2 diagrams:

```gitconfig
[delta]
    image-command = d2 f=$(mktemp -d)/d.png && d2 - "$f" >&2 && echo "$f"
```

`I` on a code block draws it as an image, and pressed again draws it as code. `+` and `-` on the line above an image make it larger or smaller. Images and their sizes are cached in `~/.cache/delta/images` (or `$XDG_CACHE_HOME/delta/images`), so a block whose image is cached is drawn as an image when the file opens. Images not drawn for 30 days are deleted from the cache.

## TUI config

Besides git config, the TUI reads a TOML file, `~/.config/gitu/config.toml` (or `--config <file>`); where both set something, git config wins. The diff renderer is always delta, whatever either sets. See the [default config](https://github.com/dandavison/delta-tui/blob/main/src/default_config.toml) for every setting and binding.

In git config, the TUI's settings are options in delta's config that delta itself does not use, and they are taken as delta takes its own: from `[delta]`, which wins, or from a `[delta "feature"]` section of a feature in force, where a later feature wins over an earlier one. So a feature can hold TUI settings beside delta's, and they are in force while the feature is, including when its key turns it on or off in the TUI. To keep the TUI's settings apart from delta's, put them in a feature of your own:

```gitconfig
[delta]
    features = tui
[delta "tui"]
    start-folded = auto
    file-folded-style = file-style
```

Settings used only when a view opens do not change in views already open when a feature is turned on or off: `hide`, `log-args`, `show-args`, `collapsed-sections` and `start-folded`.

A setting's name is its name in the TOML file with dashes for underscores and dots, less `general`: `[general] start_folded` is `start-folded` and `diff_renderer.features` is `diff-renderer-features`. A style's name ends with `-style`: `[style] menu.active_arg` is `menu-active-arg-style`. `[style] hunk_header` cannot be set in git config, since `hunk-header-style` is delta's own option.

A list is the key given once per item, and takes the items of `[delta]` and of every feature in force. Commands, views and feature keys are lists whose items start with a name, as in `command = open-pr gh pr view --web {commit}`; of two with the same name, the one in `[delta]`, or else in the later feature, wins. A binding is `bind = <menu>.<action> <key>`, one key per item, and the keys given replace the action's default ones. A boolean or number is read as git reads one (`yes`, `4m`). A style is written as delta writes one: attributes, then a foreground and a background color.

Earlier versions of the TUI read its settings from git config's `[delta-tui]` sections. A `[delta-tui]` section in git config is now an error, and the TUI does not start. To convert one, run

```sh
delta tui --migrate-old-config
```

which prints the settings in your `[delta-tui]` sections as a `[delta]` section, to replace them with. This option is temporary: it will be removed in a future release.

Values below are the defaults except where marked as an example.

### Features listed by `H`

```gitconfig
[delta]
    # Features offered by `H`. `*` and `?` match the `[delta "name"]` features
    # in your git config. These are the defaults:
    diff-renderer-features = side-by-side
    diff-renderer-features = line-numbers
    diff-renderer-features = plus-minus-markers
    diff-renderer-features = difftastic
    diff-renderer-features = *
```

### Other settings

```gitconfig
[delta]
    # Arguments to the `git log` run by `l l` and `l o`, also used for the
    # commits in the rebase instruction list. See "Log and commit formats" above.
    # Example:
    log-args = --stat
    # Arguments to the `git show` run by right or enter on a commit and `delta tui
    # show`. Example:
    show-args = --stat
    # Files left out of diff and log views, as git pathspecs. Example:
    hide = *.pb.go
    hide = vendor
    # Open a patch with its files folded: true, false, or auto, which folds a
    # patch of more than one file that does not fit on the screen, and git log -p.
    start-folded = true
    # The row a folded file shows: diffstat, its `git diff --stat` row, or
    # file-style, the row of delta's file header with its name.
    file-folded-style = diffstat
    # Let the cursor stop on unchanged lines.
    visit-context-lines = true
    # Open the status view on the first unstaged file, or else the first staged one.
    status-cursor-on-changes = true
    # false: show only the branch name at the top of the status view.
    verbose-branch-status = true
    # Status view sections that start folded: "branch_status", "untracked",
    # "recent_commits". Example:
    collapsed-sections = branch_status
    # Commits in the status view's Recent commits; 0 removes the section.
    recent-commits-limit = 10
    # Stashes in the status view.
    stash-list-limit = 10
    # Ask before discarding: "line" (always), "hunk", "file" or "never".
    confirm-discard = line
    # Read at most this much of git's output; the rest is dropped.
    max-input-bytes = 2000000
    # External markdown renderer: see "Markdown rendering" above.
    mouse-support = false
    mouse-scroll-lines = 3
    confirm-quit-enabled = false
    # Always show the key help at the bottom of the screen.
    always-show-help-enabled = false
    # Refresh the status view when files change.
    refresh-on-file-change-enabled = true

    # A binding is its menu and action, then a key, once per key; the binding
    # names are in the tables under Keys above. Examples:
    bind = root.quit q
    bind = root.quit ctrl+c
    bind = rebase-todo.rebase-todo-drop d
    bind = rebase-todo.rebase-todo-drop ctrl+k
    bind = commit-menu.--all -A

    # Colors are a name ("blue"), a hex value ("#0086b3") or a 256-color index.
    # Examples:
    cursor-style = blue
    selection-line-style = bold
    section-header-style = yellow
    rebase-todo-squash-style = bold yellow
```

The same in the TOML file:

```toml
[general]
log_args = ["--stat"]
collapsed_sections = ["branch_status"]
confirm_quit.enabled = false
diff_renderer.features = ["side-by-side", "line-numbers", "plus-minus-markers", "my-*"]

[bindings]
root.quit = ["q", "ctrl+c"]

[style]
cursor = { symbol = "▌", fg = "blue" }
rebase_todo.squash = { fg = "yellow", mods = "BOLD" }
```

## Limitations

- delta does not mark merge conflict rows or `\ No newline at end of file` rows, so the TUI does not show them.
- Output beyond `max-input-bytes` is dropped, and a row at the end shows that it was.
- A shell alias (`!…`) is not recognised as the git command it runs.
- Comments are not supported on a repository or data directory on a network filesystem.
