# Side-by-side view

```gitconfig
[delta]
    side-by-side = true
```

By default, side-by-side view has line-numbers activated, and has syntax highlighting in both the left and right panels: [[config](./delta-configs-used-in-screenshots.md#side-by-side-view)]

<table><tr><td><img width=800px src="https://user-images.githubusercontent.com/52205/87230973-412eb900-c381-11ea-8aec-cc200290bd1b.png" alt="image" /></td></tr></table>

Optionally, set a minimum terminal width to enable side-by-side mode only when the terminal is wide enough. If the terminal is narrower, delta falls back to unified diff:

```gitconfig
[delta]
    side-by-side = 140   # enable side-by-side only when terminal is at least 140 columns
```

Or from the command line:

```sh
delta --side-by-side=140
```

If `--width` is set, the minimum applies to that width instead of the terminal width. This matters when delta's output does not go to a terminal, so delta cannot measure it: a program that captures delta's output can pass the width with `--width`.

Setting `side-by-side = 0` disables side-by-side mode.

Side-by-side view helps to compare removed lines with the lines that replaced them, but a hunk that only adds lines leaves the left panel empty, and a hunk that only removes lines leaves the right panel empty. To display only the hunks that both remove and add lines side-by-side, and the others in a single column, use `hunk`:

```gitconfig
[delta]
    side-by-side = hunk
```

An added or deleted file is then displayed in a single column, using the full terminal width. The single-column hunks show line numbers whenever the side-by-side hunks do, using the same `line-numbers-left-format` and `line-numbers-right-format` as without side-by-side. To set formats only for the side-by-side panels, put them in a `[delta "side-by-side"]` section. As in unified mode, delta does not wrap long lines in the single-column hunks.

`hunk` can be combined with a minimum terminal width, separated by a comma. Below that width, every hunk is displayed in a single column:

```gitconfig
[delta]
    side-by-side = hunk,140
```

Or from the command line: `delta --side-by-side=hunk,140`.

To activate and deactivate side-by-side view from the command line, consider using the [`DELTA_FEATURES`](./features-named-groups-of-settings.md) environment variable. For example:

```sh
export DELTA_FEATURES=+side-by-side # activate
export DELTA_FEATURES=+             # deactivate
```

This works when `side-by-side` is not set in the main `[delta]` section. `DELTA_FEATURES=+side-by-side` turns side-by-side on even if `[delta]` has `side-by-side = false`, but `DELTA_FEATURES=+` does not turn it off if `[delta]` turns it on.

To disable the line numbers in side-by-side view, but keep a vertical delimiter line between the left and right panels, use the line-numbers format options. For example:

```gitconfig
[delta]
    side-by-side = true
    line-numbers-left-format = ""
    line-numbers-right-format = "│ "
```

Long lines are wrapped if they do not fit in side-by-side mode.
In the image below, the long deleted line in the left panel overflows by a small amount, and the wrapped content is right-aligned in the next line.
In contrast, the long replacement line in the right panel overflows by almost an entire line, and so the wrapped content is left aligned in the next line. The arrow markers and ellipsis explain when and how text has been wrapped.

<table><tr><td><img width=600px src="https://user-images.githubusercontent.com/52205/139064537-f8479504-16d3-429a-b4f6-d0122438adaa.png" alt="image" /></td></tr></table>

For control over the details of line wrapping, see `--wrap-max-lines`, `--wrap-left-symbol`, `--wrap-right-symbol`, `--wrap-right-percent`, `--wrap-right-prefix-symbol`, `--inline-hint-style`.
Line wrapping was implemented by @th1000s.
