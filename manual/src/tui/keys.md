# Keys

Everything the TUI does. `h` or `?` shows what is available for the row under the cursor. `? k` followed by a key lists the actions bound to that key, in the order they are tried, and marks with `*` the one that would run at the cursor.

A binding is rebound in the TUI config by the name in the last column, e.g. `bind = root.hide-file ctrl+k` in `[delta]`. A key can be bound to several actions: pressing it runs the first of them that applies at the cursor. For example, `+` widens the diff context, but on an image it makes the image larger. A binding you set is tried before the default bindings of the same key. Two of your bindings conflict when one key sequence starts with the other, as `g` and `g r` do; the TUI then shows an error and leaves out the second.

## Moving and searching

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
| `,` | search the repository (see [Live Pipelines](./pipelines.md#live-pipelines)) | `root.search_repo` |

A search is a regex over the text on screen, and moves to the first match as you type; `enter` keeps it and `esc` goes back to where you were. Case is ignored unless the search has a capital. A match inside a fold is unfolded.

## Opening, folding and going back

| key | action | binding |
|---|---|---|
| `right` | open the commit, branch, tag, stash or blame line as `git show`; unfold a folded file or hunk | `root.show_or_unfold` |
| `enter` | open the commit, branch, tag, stash or blame line as `git show`; open a file, hunk or line in your editor | `root.show` |
| `alt+enter` | open a file, hunk or line in the editor set by `alt-editor` | `root.show_in_alt_editor` |
| `.` | open the file under the cursor whole, at the cursor's line; with no file under the cursor, find a file (see [Live Pipelines](./pipelines.md#live-pipelines)) | `root.open_file` |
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

## Staging

| key | action | binding |
|---|---|---|
| `s` `u` `K` | stage, unstage, discard the file, hunk or line | `root.stage`, `root.unstage`, `root.discard` |
| `a` `v` | apply, reverse it | `root.apply`, `root.reverse` |
| `shift+down` / `shift+up` | select lines in a hunk, for the next of these to act on | `root.extend_selection_down` / `root.extend_selection_up` |

What is offered depends on the git command: `git diff` can stage; `git diff --cached` can unstage; `git diff <rev>`, `git show` and `git log -p` can apply and reverse, for example to undo part of a commit. In `git log -p`, each commit's diff is under the commit and can be folded, applied and reversed.

## Changing the git command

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

## delta

| key | action | binding |
|---|---|---|
| `H` | list features, shell commands and views, and set their keys | `root.renderer_features` |
| `S` `L` `#` | side-by-side, line numbers, markdown rendering | `general.diff_renderer.feature_keys` |
| your keys | your features, shell commands and views | `general.diff_renderer.feature_keys` |
| `T` | theme mode | `root.renderer_themes` |

- In the `H` list, `up` / `down` move within a column and `left` / `right` between columns. `space` turns the selected feature on or off and keeps the list open; `enter` does so and closes it, runs a command, or opens a view. Typing a key makes it the selected item's key, and typing its own key removes it.
- In theme mode, `down` / `up` (or `tab` / `shift+tab`) step through the themes and a digit selects one; `ctrl+l` lists every theme, where typing searches. `enter` keeps the theme; `esc` or `q` puts back the one you had.

## Commits and other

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

## Menus

A menu opens with its key, lists what is in it, and closes with `q`, `esc` or `left`. A key starting with `-` turns a git argument on or off for the menu's commands. Bindings in a menu are named as in the [default config](https://github.com/dandavison/delta-tui/blob/main/src/default_config.toml), e.g. `branch_menu.checkout`.

| key | menu | in it |
|---|---|---|
| `b` | branch | `b` checkout a branch, or a GitHub PR by number or URL; `c` checkout new branch, `s` spin off, `m` rename, `K` delete |
| `c` | commit | `c` commit, `a` amend, `e` extend, `f` fixup, `F` instant fixup; `-a` `--all`, `-e` `--allow-empty`, `-v` `--verbose`, `-n` `--no-verify`, `-R` `--reset-author`, `-s` `--signoff` |
| `f` | fetch | `a` all remotes, `p` push remote, `u` upstream, `e` elsewhere; `-p` `--prune`, `-t` `--tags` |
| `F` | pull | `p` push remote, `u` upstream, `e` elsewhere; `-r` `--rebase` |
| `P` | push | `p` push remote, `u` upstream, `e` elsewhere; `-f` `--force-with-lease`, `-F` `--force`, `-h` `--no-verify`, `-n` `--dry-run` |
| `R` | review | `R` the current branch's review, `t` find a thread, `s` sync with GitHub, `o` open the PR on GitHub, `w` walkthrough or diff; see [Code review](./code-review.md#code-review) |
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

## Interactive rebase list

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

## Lists and prompts

- A list to choose from, such as the branches to check out, is a pipeline app (see [Live Pipelines](./pipelines.md#live-pipelines)) whose first stage is the list: typing filters it, as `delta filter` does; `down` / `up` (or `ctrl+n` / `ctrl+p`) move; `enter` chooses, or takes what was typed where the list allows that; `esc` / `ctrl+c` cancels. The lists of themes (`T`), features (`H`) and files (`&`) work the same way, and there `tab` / `shift+tab` also move. Bindings: `picker.next`, `picker.previous`, `picker.done`, `picker.cancel`.
- A prompt takes readline keys (`ctrl+a`, `ctrl+e`, `alt+b`, `alt+f`, `ctrl+w`, `ctrl+k`, `ctrl+u`, `ctrl+y`, `ctrl+t`); `enter` answers and `esc` cancels. `up` / `down` step through the history of `:`, `&` and `/`, kept per worktree. A prompt with a default shows it in parentheses, and an empty answer takes it.
- A question ending in `[y/n]` is answered yes by `y`, and `enter` does nothing; one ending in `[Y/n]` is answered yes by `y` or `enter`. Any other key answers no.
