# Isles CLI

Use `cargo install --path . --locked` to install this checkout. The [installation guide](https://docs.isles.sh) covers published releases. Run `isles login` or supply `ISLES_API_KEY` through your environment.

```sh
isles new web
isles exec web -- uname -a
isles ls
isles stop web
isles resize web 2
isles new --ensure web
isles rm web
```

`isles new web` reserves a globally unique name and fails if it is taken. Use `--ensure` in scripts to reuse and start your existing sandbox. Sleep preserves the session. Stop shuts down the VM while retaining its disk. Removing a sandbox deletes the disk.

Choose size 1, 2, 4 or 8. Each unit gives you 2 vCPUs and 4 GiB of memory. The default is 1, and 2 is recommended for coding agents: `isles new web --size 2`. A stopped sandbox stays stopped. For a running or sleeping sandbox, save your work and run `isles resize web 2 --restart`. This ends running processes and keeps files on disk. Check the resulting size and state with `isles ls`.

`isles expose web 8080` makes that service public over HTTPS. Add an SSH key with `isles ssh-key add` before using `isles ssh web`. Run `isles --help` for commands and `isles <command> --help` for flags.

[Documentation](https://docs.isles.sh) | [MIT](LICENSE)
