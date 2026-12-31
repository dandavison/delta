# Generating completion files for various shells

Delta can generate completion files for various shells.
Use the `--generate-completion` subcommand to print the completion script to stdout:

```sh
delta --generate-completion <SHELL>
```
`<SHELL>` should be replaced with the lowercase name of the shell for which the script is to be generated.
Currently bash, elvish, fish, powershell and zsh are supported.

The `.deb` packages install the bash, fish and zsh completion files.

The completion files in `etc/completion` were also generated with this function. They are updated at each release, so they may lack options added since the last one.
