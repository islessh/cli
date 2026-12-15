# isles

The command-line tool for [Isles](https://isles.sh) sandboxes.

## Install

macOS and Linux:

```sh
curl -fsSL https://isles.sh/install.sh | sh
```

Windows (Command Prompt or PowerShell):

```powershell
powershell -c "irm https://isles.sh/install.ps1 | iex"
```

From source:

```sh
cargo install --git https://github.com/islessh/cli
```

The install scripts put the binary in `~/.local/bin` (`%LOCALAPPDATA%\isles\bin`
on Windows). Set `ISLES_INSTALL_DIR` to install somewhere else, or
`ISLES_VERSION` to install a specific release.

## Quick start

```sh
isles login                        # sign in through the browser
isles new web                      # create a sandbox named web
isles exec web -- uname -a         # run a command in it
isles expose web 8080              # print a public HTTPS address for port 8080
isles ssh web                      # needs a key added with `isles ssh-key add`
isles remove web
```

`isles --help` lists every command, and `isles <command> --help` its options.

## Documentation

https://docs.isles.sh

## License

[MIT](LICENSE)
