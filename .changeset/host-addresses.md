---
bump: minor
---
A Host now refuses requests not addressed to one of its own names, so web pages you visit cannot reach it. To use a reverse proxy, another VPN name or an SSH tunnel on another port, list it under `addresses` in config, e.g. `addresses = ["stampede.example.com"]`.
