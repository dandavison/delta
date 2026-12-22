# Troubleshooting

## Colors differ when git invokes delta as its pager

If `git diff | delta` uses delta's configured colors but `git show`, `git log -p` or `git diff` (with delta as git's pager) uses different colors, check your git configuration for `color.diff` color overrides. Delta reads `color.diff.old` and `color.diff.new` from git config for its `git-minus-style` and `git-plus-style` colors, and other git color overrides can affect the colors git sends to delta.

Inspect any `color.diff` settings with:

```sh
git config --get-regexp '^color\.diff\.'
```

For example, settings such as:

```gitconfig
[color "diff"]
    meta = brightcyan
    old = brightred
    new = brightgreen
```

can override delta's colors. Remove or adjust those settings, or set the corresponding delta `minus-style` and `plus-style` options explicitly.
