# A Windows Host is Windows end to end

A native Windows Host runs PowerShell for its Terminals and for Stampede's own commands, opens Projects on local drives only, and leaves Linux work to a WSL2 Host beside it.

- Native Windows exists for Projects that live on Windows or need its toolchains.
- No bash dependency: Setup Commands written on a Windows Host are PowerShell, and Templates tell the Agent which shell runs them.
- A WSL2 Host and a Windows Host run side by side on one computer.
- Rejected: Git for Windows' sh for Setup Commands, because it makes Git Bash part of the Toolkit.
- Rejected: opening `\\wsl.localhost` or other network paths as Projects, because git over them is slow and mangles modes and line endings.
