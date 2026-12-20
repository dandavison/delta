# Get started

[Install](./installation.md) delta and add this to your `~/.gitconfig`:

```gitconfig
[core]
    pager = delta

[interactive]
    diffFilter = delta --color-only

[delta]
    navigate = true  # use n and N to move between diff sections
    dark = true      # or `light = true`, or omit for auto-detection

[merge]
    conflictStyle = zdiff3
```

`delta tui` is an interactive git client and pager whose diffs are rendered by delta. You can stage single lines from delta's output in any layout, run git operations, write comment threads to review your own or a coding agent's changes, discuss them with the agent, and review GitHub PRs. To use it as git's pager, add:

```gitconfig
[pager]
    diff = delta tui
    show = delta tui
    log = delta tui
    status = delta tui
```

See [TUI mode](./tui.md) for everything it can do.
