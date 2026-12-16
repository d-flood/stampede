Inspect this Project's checkout on the Home Host and draft its Cloud Setup for the user to review and commit.

## Inspect the Project

- List ignored paths with git (for example, `git ls-files --others --ignored --exclude-standard`). Identify the files the Project needs at run time, such as env files and local config. Never carry dependencies or build output.
- Identify the tools and versions the Project uses, its package managers and the services it expects, such as a database.
- Read the Project's README and existing setup scripts. Reuse its own setup commands where they fit.

## Know the Cloud Host

It is a Fly.io Sprite:

- Ubuntu on x86_64, 8 CPUs, 16 GB memory, 100 GB disk, user `sprite` with passwordless sudo.
- systemd runs, so a daemon that apt installs, such as `docker.io` or `redis-server`, starts then and again whenever the Cloud Host does.
- Language runtimes are managed with mise.
- Don't assume any other tool is there. Have the recipe check for each one it needs and install it if missing.
- Stampede has already put the repository, the carried files, the Agents and the GitHub login in place before the Cloud Setup runs.

## Write the Cloud Setup

At the repository root, write `.stampede/cloud-setup.toml` with this shape, adapted to the Project:

```toml
carry = [".env", "config/local.toml"]  # ignored paths, relative to the repository root
run = "./scripts/cloud-setup"          # one command, run with sh in the worktree on the Cloud Host
```

Keep `run` non-interactive, safe to run twice, and exit non-zero on failure. Include no secrets in the recipe; secrets travel through `carry`, not as literal values.

Write only the Cloud Setup file, plus one script in the repository if the recipe is too long for a single inline command. Do not modify other files.

Do not commit or create a Cloud Host. Tell the user to review and commit the Cloud Setup, then try it by making a worktree on a Cloud Host from that branch.
