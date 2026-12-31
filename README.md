# Isles CLI

Use `cargo install --path . --locked` to install this checkout. The [installation guide](https://docs.isles.sh) covers published releases. Run `isles login` or supply `ISLES_API_KEY` through your environment.

```sh
isles new web
isles exec web -- uname -a
isles ls
isles stop web
isles resize web 4
isles new --ensure web
isles rm web
```

`isles new web` reserves a globally unique name and fails if it is taken. Use `--ensure` in scripts to reuse and start your existing sandbox. Sleep preserves the session. Stop shuts down the VM while retaining its disk. Removing a sandbox deletes the disk.

Choose size 1 (Micro), 2 (Small, the default), 4 (Medium) or 8 (Large). Each unit gives you 1 vCPU and 2 GiB of memory. For coding agents, use `isles new web --size 4`. A stopped sandbox stays stopped. For a running or sleeping sandbox, save your work and run `isles resize web 4 --restart`. This ends running processes and keeps files on disk. Check the resulting size and state with `isles ls`.

`isles expose web 8080` makes that service public over HTTPS. Add an SSH key with `isles ssh-key add` before using `isles ssh web`. Run `isles --help` for commands and `isles <command> --help` for flags.

[Documentation](https://docs.isles.sh) | [MIT](LICENSE)
