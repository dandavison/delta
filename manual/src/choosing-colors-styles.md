# Choosing colors (styles)

Delta asks your terminal for its background color each time it runs, and chooses default colors
for a dark or light background. So if your terminal switches between dark and light themes, delta
switches with it.

To use your own settings for each, put them in `[delta "dark"]` and `[delta "light"]` sections,
e.g.

```gitconfig
[delta "dark"]
    syntax-theme = Coldark-Dark
[delta "light"]
    syntax-theme = GitHub
```

Any delta option can go in these sections; see [Custom themes](./custom-themes.md).

Delta cannot find out the background color when its output is piped (see `--detect-dark-light`),
or when it runs inside a program that does not answer its question, such as `lazygit`.
It then uses dark colors, unless your `syntax-theme` is a light theme. In these cases, tell delta
which to use with `dark` or `light`:

```gitconfig
[delta]
    dark = true
```

or on the command line, e.g. in lazygit's pager setting: `delta --paging=never --light`.
[`delta tui`](./tui.md), delta's own git client, asks the terminal before it starts, so it does
follow your terminal.

All options that have a name like `--*-style` work in the same way. It is very similar to how
colors/styles are specified in a gitconfig file:
<https://git-scm.com/docs/git-config#Documentation/git-config.txt-color>

Here's an example:

```gitconfig
[delta]
    minus-style = red bold ul "#ffeeee"
```

That means: For removed lines, set the foreground (text) color to 'red', make it bold and underlined, and set the background color to `#ffeeee`.

For full details, see the `STYLES` section in [`delta --help`](./full---help-output.md).
