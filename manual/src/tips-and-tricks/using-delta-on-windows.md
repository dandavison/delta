# Using Delta on Windows

Delta works on Windows. However, it is essential to use a recent version of `less.exe`: you can download one from <https://github.com/jftuga/less-Windows/releases/latest>. If you see incorrect colors and/or strange characters in Delta output, then it is probably because Delta is picking up an old version of `less.exe` on your system.

If you have more than one copy of `less.exe`, run these commands in the same PowerShell session you use for Git:

```powershell
Get-Command less.exe -All -CommandType Application | Select-Object -ExpandProperty Source
less.exe --version
```

The first command lists the copies on your `PATH` in search order. The second reports the version of the one PowerShell runs. If an older copy comes first, move the directory containing the newer one earlier in `PATH` and check again.
