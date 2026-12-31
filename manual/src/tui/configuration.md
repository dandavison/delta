# TUI configuration

## delta features

`S` toggles side-by-side, `L` line numbers and `#` markdown rendering. Each enables or disables the feature whether or not your delta config enables it. This holds for the session; nothing is written to your `[delta]` config. difftastic, which needs [difftastic](https://github.com/Wilfred/difftastic)'s `difft` installed, has no key until you give it one, such as `feature-key = difftastic *`.

`H` lists these, `plus-minus-markers` (which keeps the `+`/`-` at the start of each line, for copying a diff as a patch; delta calls it `keep-plus-minus-markers`), and every feature defined in your git config as `[delta "name"]` (see TUI config), in a column beside your shell commands and views. The keys for using the list are in the [key reference](./keys.md#keys); a key you give a feature there is saved in git config. Or set them yourself:

```gitconfig
[delta]
    feature-key = side-by-side e
    feature-key = line-numbers none
    feature-key = my-command ctrl+p
```

A feature key set here is used in place of that feature's default key; the other defaults stay. `none` removes a feature's default key. Giving a feature a key that another feature has by default takes it from that feature. A feature key is a character, or a key with modifiers written as bindings write keys, such as `ctrl+p`. A feature key replaces any default binding of the same key. If a binding you set with `bind` uses the same key, or a key sequence that starts with it, the feature key is left out; the TUI shows an error if you set the feature key yourself.

## Color themes

`T` enters theme mode. A row at the bottom of the screen names a theme, and the screen is rendered with it; its keys are listed under Keys. A digit selects the theme of that number, 0 being no theme (your own config as it is), so that two can be compared. Feature keys such as `S` still work, to see a theme side-by-side. A theme you keep is saved in git config.

A theme is overlaid on your delta config, after any features you turned on. The themes are those in your git config, as `delta --show-themes` finds them: features that set `dark` or `light`. To have delta's collection of themes, include its `themes.gitconfig` (see [Custom themes](../custom-themes.md)). Themes for the other background, light or dark, are only in the list.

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
