# Live Pipelines

`,` searches the repository and `.` finds a file. Each opens a pipeline app: a command line, the list of what its command prints below it, and above it a preview of the item under the cursor. `enter` opens the item in the file view (a search result at its line), and `left` there comes back to the pipeline app as you left it.

## The command line

The command line is a shell pipeline, which runs again as you edit it:

```sh
rg foo | sort | head -n 20 | delta filter src
```

- The first command lists the items: rg, grep, git grep, fd, find, ls, or a git command such as `git ls-files` or `git log`.
- Commands after it change what it prints: sort, uniq, head, tail, cut, tr and wc, and rg or grep given no files.
- `delta filter <terms>`, always last, filters the list as you type, as fzf does: terms match fuzzily, `'term` exactly (in quotes, as the shell would read the `'`: `delta filter "'term"`), `^term` at the start, `term$` at the end, and `!term` keeps the lines without the term. With `-e` (`--exact`) terms match exactly, and `'term` fuzzily. Changing only the terms never runs the command again. `delta filter` is a command of its own, which prints the lines of its input that the terms keep.

What the last command prints decides what the list holds, and so what is previewed and what `enter` opens: paths open their file (`fd`, `rg -l`); search results open at their line, drawn by delta (`rg`, `grep -n`); other text is listed as it is. So editing `rg foo` to `rg -l foo` or to `fd foo` changes the list, the preview and what `enter` opens.

The line runs as you edit it only when the TUI is sure it only reads: each command is one it knows, every option is one it knows, none runs other commands or changes files (such as rg's `--pre`, git's `-c` or find's `-delete`), and the line uses no other shell syntax: no `$`, backticks, redirection, `;`, `&&`, `||`, globs or `~`. The TUI runs each command itself, without a shell. While the line runs live it is boxed in bold lines (`pipeline-live-style`). Otherwise its box is dimmed, and once you stop typing the list says why it won't run, for example:

```
Won't run: rg's --pre runs other commands. Run it in your shell
Won't run: piping to an arbitrary command is not supported. Run it in your shell
Won't run: it uses the shell's >. Run it in your shell
```

A line still being typed, such as one ending with `|` or with a quote not closed, says nothing until `enter`. `enter` on a line that won't run runs nothing: the TUI never runs a command it can't be sure only reads.

## Keys in a pipeline app

| key | action |
|-|-|
| `enter` | open the item, once the list is the output of the line as it is; otherwise run the line |
| `up` / `down`, `ctrl+p` / `ctrl+n` | move the cursor |
| `pageup` / `pagedown` (`fn+up` / `fn+down` on a Mac) | move the cursor a page |
| `left` / `right`, `ctrl+a`, `ctrl+e`, `ctrl+k`, `ctrl+w`, … | edit the line, as in any prompt; `left` and `right` never close the pipeline app |
| `tab` / `shift+tab` | move the text cursor between the end of the command and the end of the filter's terms |
| `alt+up` / `alt+down` | earlier lines, kept per repository |
| `ctrl+l` | switch between the list and a tree of the files it lists |
| `ctrl+r` | replace every match of an rg search in its files with what you type |
| `alt+/` | the command palette: every key of the pipeline app, or of the screen it is opened on, with what it does |
| `esc`, `ctrl+c` | close the pipeline app |

## The tree

`ctrl+l` shows the files the list holds as a tree, as file explorers do, unfolded down to the file under the cursor, and back. `right` unfolds a directory and `left` folds it or goes to the directory above; a directory with no files listed under it shows what is on disk. Typing in the tree gives a path from the repository's root, which `tab` completes from disk: `enter` goes to it, or, after asking, creates it as an empty file, or a directory if it ends with `/`, with any directories it is in. `esc` clears what you typed.

## From the command line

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

## Built-in pipeline apps

The built-in pipeline apps are `files` (`.`), `search` (`,`), and `prs` (GitHub PRs, to check one out and review it), `issues` (GitHub issues) and `config` (the TUI's settings), which have no key until you give them one:

```gitconfig
[delta]
    feature-key = prs ctrl+g
    feature-key = issues ctrl+b
```

`delta tui --app <name>` opens an app alone: closing it quits.
