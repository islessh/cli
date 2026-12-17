# Isles CLI

Use `cargo install --path . --locked` to install this checkout. The [installation guide](https://docs.isles.sh) covers published releases. Run `isles login` or supply `ISLES_API_KEY` through your environment.

```sh
isles new web
isles exec web -- uname -a
isles ls
isles stop web
isles new --ensure web
isles rm web
```

`isles new web` reserves a globally unique name and fails if it is taken. Use `--ensure` in scripts to reuse and start your existing sandbox. Sleep preserves the session. Stop shuts down the VM while retaining its disk. Removing a sandbox deletes the disk.

`isles expose web 8080` makes that service public over HTTPS. Add an SSH key with `isles ssh-key add` before using `isles ssh web`. Run `isles --help` for commands and `isles <command> --help` for flags.

[Documentation](https://docs.isles.sh) · [MIT](LICENSE)
