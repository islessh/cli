mod api;
mod command_tree;
mod commands;
mod credentials;
mod login;
mod node;
mod shell;
mod ssh_agent;
mod ssh_setup;

use std::path::PathBuf;

use anyhow::{anyhow, bail};
use clap::{CommandFactory, Parser, Subcommand};

use api::Api;
use commands::{
    agent, billing, connection, desktop, env, exec, files, key, ports, process, sandbox, snapshot,
    ssh, usage,
};

#[derive(Parser)]
#[command(name = "isles", version, about = "Run and manage sandboxes")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Sign in
    ///
    /// Opens the browser. Without a terminal, reads an API key from stdin.
    Login {
        /// Read an API key from stdin.
        #[arg(long)]
        key: bool,
    },
    /// Remove the saved API key
    Logout,
    /// Create a sandbox
    ///
    /// A name must be available unless --ensure is given.
    New {
        name: Option<String>,
        /// Return the existing sandbox if it already exists.
        #[arg(long, requires = "name")]
        ensure: bool,
        /// Start from a snapshot instead of the base image.
        #[arg(long, value_name = "SNAPSHOT")]
        from: Option<String>,
        /// Put it to sleep after this many idle seconds. It wakes on next use.
        #[arg(long, value_name = "SECONDS")]
        idle: Option<u32>,
        /// Size in units of 2 vCPUs and 4 GiB. Choose 1, 2, 4 or 8. The default
        /// is 1, and 2 is recommended for coding agents.
        #[arg(long, value_name = "UNITS", value_parser = sandbox_size)]
        size: Option<u32>,
        /// Create the sandbox in this environment instead of the default one.
        #[arg(long, value_name = "NAME")]
        environment: Option<String>,
    },
    /// Set the idle time before sleep
    ///
    /// Idle seconds before the sandbox sleeps. 0 means never.
    Idle { name: String, seconds: u32 },
    /// Change a sandbox's CPU and memory
    ///
    /// A stopped sandbox stays stopped. To resize a running or sleeping sandbox,
    /// save your work first and pass --restart. Files on disk are preserved.
    Resize {
        name: String,
        /// Size in units of 2 vCPUs and 4 GiB. Choose 1, 2, 4 or 8.
        #[arg(value_parser = sandbox_size)]
        size: u32,
        /// Allow Isles to stop, resize and restart the sandbox. Ends running processes.
        #[arg(long)]
        restart: bool,
    },
    /// List sandboxes
    Ls,
    /// Remove sandboxes
    Rm {
        #[arg(required = true)]
        names: Vec<String>,
    },
    /// Stop a sandbox
    ///
    /// Ends running processes and keeps files. Omit the name inside the sandbox.
    Stop { name: Option<String> },
    /// Put a sandbox to sleep
    ///
    /// It wakes on next use. Inside a sandbox, NAME is optional.
    Sleep { name: Option<String> },
    /// Show the organization and API key in use
    ///
    /// Inside a sandbox, shows the sandbox instead.
    Whoami,
    /// Boot a stopped sandbox or wake a sleeping one
    Start { name: String },
    /// Copy a running or sleeping sandbox
    ///
    /// Copies its memory too. The original keeps running.
    Fork {
        name: String,
        /// Names for the copies. Without names, Isles generates them.
        names: Vec<String>,
        /// How many copies to make when no names are given.
        #[arg(short = 'n', long, default_value_t = 1, conflicts_with = "names")]
        count: usize,
    },
    /// Drive a sandbox's desktop
    Desktop {
        #[command(subcommand)]
        command: desktop::Command,
    },
    /// Manage snapshots
    ///
    /// Inside a sandbox, `isles snapshot` with no subcommand saves that sandbox.
    Snapshot {
        #[command(subcommand)]
        command: Option<snapshot::Command>,
    },
    /// Show usage against limits
    Usage {
        /// Show running time by day and by sandbox for the last N days, up
        /// to today (UTC). N defaults to 30.
        #[arg(long, value_name = "N", num_args = 0..=1, default_missing_value = "30")]
        days: Option<u32>,
    },
    /// Show balance, spend and prices
    Billing {
        /// Show the newest N ledger entries. N defaults to 20.
        #[arg(long, value_name = "N", num_args = 0..=1, default_missing_value = "20")]
        ledger: Option<u32>,
        /// Cap spend per calendar month (UTC), in dollars, or `off`.
        #[arg(long, value_name = "DOLLARS", conflicts_with = "ledger")]
        cap: Option<String>,
        /// With --cap: cap this sandbox's running cost instead of the organization's spend.
        #[arg(long, value_name = "NAME", requires = "cap")]
        sandbox: Option<String>,
        /// Charge the card on file ADD dollars when the balance falls below
        /// BELOW, or `off`.
        #[arg(long, value_name = "BELOW:ADD", conflicts_with_all = ["ledger", "cap"])]
        auto_top_up: Option<String>,
    },
    /// Set outbound network access
    Egress {
        name: String,
        /// `open`, `deny` or `allow`.
        mode: String,
        /// With allow: an address range that stays reachable. Repeatable.
        #[arg(long = "cidr")]
        cidrs: Vec<String>,
        /// With allow: a domain that stays reachable, with its subdomains. Repeatable.
        #[arg(long = "domain")]
        domains: Vec<String>,
    },
    /// Print a port's HTTPS address
    ///
    /// Until `isles expose` opens the port, the address carries the sandbox's
    /// token. Inside a sandbox, NAME and PORT are optional.
    Url {
        #[arg(value_name = "[NAME] PORT", num_args = 0..=2)]
        target: Vec<String>,
    },
    /// Open a port to the public
    ///
    /// HTTPS by default, raw TCP and UDP with --raw. Inside a sandbox, NAME is
    /// optional.
    Expose {
        #[arg(value_name = "[NAME] PORT", num_args = 1..=2, required = true)]
        target: Vec<String>,
        /// For services that are not HTTP: a database, a game server, a VPN.
        #[arg(long, conflicts_with = "close")]
        raw: bool,
        /// Close the port.
        #[arg(long)]
        close: bool,
    },
    /// List open ports
    ///
    /// Inside a sandbox, NAME is optional.
    Ports { name: Option<String> },
    /// Run a command
    ///
    /// Wakes the sandbox if it is sleeping.
    Exec {
        name: String,
        /// Set an environment variable. Repeatable.
        #[arg(short = 'e', long = "env", value_name = "KEY=VALUE")]
        env: Vec<String>,
        /// Working directory (`~` is the user's home).
        #[arg(long)]
        cwd: Option<String>,
        /// Run as this user, such as `root`, instead of the sandbox's default user.
        #[arg(short = 'u', long)]
        user: Option<String>,
        /// Pass this terminal's stdin to the command. With -d, keep stdin open for `isles send`.
        #[arg(short = 'i', long)]
        stdin: bool,
        /// Run in the background and print the process ID.
        #[arg(short = 'd', long)]
        detach: bool,
        /// Fail if the sandbox is sleeping.
        #[arg(long)]
        no_wake: bool,
        #[arg(
            value_name = "COMMAND",
            required = true,
            trailing_var_arg = true,
            allow_hyphen_values = true
        )]
        argv: Vec<String>,
    },
    /// Follow a background process
    ///
    /// Ctrl+C detaches, and the process keeps running. Wakes the sandbox if it
    /// is sleeping.
    Attach {
        name: String,
        process: u64,
        /// Send this terminal's input. End of input detaches and leaves stdin open.
        #[arg(short = 'i', long)]
        stdin: bool,
        /// Start at the last N lines.
        #[arg(long, value_name = "N")]
        tail: Option<u32>,
        /// Print the buffered output and exit.
        #[arg(long)]
        no_follow: bool,
        /// Send Ctrl+C to the process.
        #[arg(long)]
        forward_signals: bool,
        /// Fail if the sandbox is sleeping.
        #[arg(long)]
        no_wake: bool,
    },
    /// List processes started with exec
    ///
    /// ID is the isles process ID that attach, send and kill take. PID is the
    /// Linux PID.
    Ps {
        name: String,
        /// Include exited processes.
        #[arg(short = 'a', long)]
        all: bool,
    },
    /// Signal a process started with exec
    ///
    /// PROCESS is the isles process ID from `ps`, not the Linux PID.
    Kill {
        name: String,
        process: u64,
        /// Signal name or number, such as TERM, INT or KILL.
        #[arg(short = 's', long, default_value = "TERM")]
        signal: String,
    },
    /// Send a line to a process's stdin
    Send {
        name: String,
        process: u64,
        #[arg(required_unless_present = "eof")]
        text: Option<String>,
        /// Send TEXT without a newline.
        #[arg(short = 'n', long)]
        no_newline: bool,
        /// Close the process's stdin after sending.
        #[arg(long)]
        eof: bool,
    },
    /// Write a file
    ///
    /// From a local file or stdin.
    Write {
        name: String,
        path: String,
        file: Option<PathBuf>,
        /// Permission bits, like 644.
        #[arg(long)]
        mode: Option<String>,
    },
    /// Print a file
    Read { name: String, path: String },
    /// Open a shell over SSH
    ///
    /// Passes everything after the name to ssh unchanged. Adds your SSH key to
    /// the organization when it has none of yours.
    Ssh {
        name: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Manage SSH keys
    SshKey {
        #[command(subcommand)]
        command: ssh::KeyCommand,
    },
    /// Manage API keys
    Key {
        #[command(subcommand)]
        command: key::Command,
    },
    /// Manage variables and secrets
    ///
    /// Sandboxes get them as environment variables at their next start.
    Env {
        #[command(subcommand)]
        command: env::Command,
    },
    /// Manage environments
    ///
    /// An environment is a named set of variables, secrets and connections.
    /// Each sandbox is created in one.
    Environment {
        #[command(subcommand)]
        command: env::EnvironmentCommand,
    },
    /// Manage provider connections
    ///
    /// Isles stores the provider's key. A sandbox gets a token that only works
    /// from inside that sandbox, never the key.
    Connection {
        #[command(subcommand)]
        command: connection::Command,
    },
    /// Choose each coding agent's connection
    ///
    /// Each agent then works in every sandbox without setup.
    Agent {
        #[command(subcommand)]
        command: agent::Command,
    },
    #[command(name = "__commands", hide = true)]
    Tree,
}

fn main() {
    // Parsing the arguments takes just over 1 MiB of stack in an unoptimized
    // build, and the main thread has 1 MiB on Windows.
    let worker = std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(|| {
            let runtime =
                tokio::runtime::Runtime::new().expect("could not start the async runtime");
            runtime.block_on(start())
        })
        .expect("could not start the main thread");
    if worker.join().is_err() {
        std::process::exit(101);
    }
}

async fn start() {
    let cli = Cli::parse();
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let outcome = match cli.command {
        Command::Login { key } => login::run(key).await.map(|()| 0),
        Command::Logout => api::logout().map(|()| 0),
        Command::Tree => {
            command_tree::print(Cli::command());
            Ok(0)
        }
        command => run(command).await,
    };
    // exit() rather than return: a thread blocked reading stdin would keep the process alive.
    match outcome {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("error: {e:#}");
            std::process::exit(1)
        }
    }
}

/// The client and API path for a sandbox. With no name, inside a sandbox,
/// that is the sandbox's own node, which needs no key.
fn locate(name: Option<&str>) -> anyhow::Result<(Api, String)> {
    match name {
        Some(name) => Ok((Api::from_env()?, sandbox::path(name)?)),
        None if api::in_sandbox() => Ok((Api::for_this_sandbox()?, "/v1/self".into())),
        None => bail!("missing sandbox name: pass one, or run the command inside a sandbox"),
    }
}

/// Splits `[NAME] PORT`. A lone word is the port: sandbox names are never numbers.
fn name_and_port(target: &[String]) -> anyhow::Result<(Option<&str>, Option<u16>)> {
    let port = |word: &String| {
        let port = word.parse::<u16>().ok().filter(|port| *port != 0);
        port.ok_or_else(|| anyhow!("{word} is not a port: expected a number from 1 to 65535"))
    };
    match target {
        [] => Ok((None, None)),
        [word] => Ok((None, Some(port(word)?))),
        [name, word] => Ok((Some(name), Some(port(word)?))),
        _ => bail!("expected a sandbox name and a port"),
    }
}

fn sandbox_size(input: &str) -> Result<u32, &'static str> {
    match input.parse() {
        Ok(size @ (1 | 2 | 4 | 8)) => Ok(size),
        _ => Err("choose a size of 1, 2, 4 or 8"),
    }
}

async fn run(command: Command) -> anyhow::Result<i32> {
    // These may target the sandbox they run in, which needs no API key.
    match &command {
        Command::Stop { name } => {
            let (api, path) = locate(name.as_deref())?;
            sandbox::stop(&api, &path).await?;
            return Ok(0);
        }
        Command::Url { target } => {
            let (name, port) = name_and_port(target)?;
            let (api, path) = locate(name)?;
            ports::url(&api, &path, port).await?;
            return Ok(0);
        }
        Command::Expose { target, raw, close } => {
            let (name, port) = name_and_port(target)?;
            let (api, path) = locate(name)?;
            let Some(port) = port else {
                bail!("missing port")
            };
            ports::expose(&api, &path, port, *raw, *close).await?;
            return Ok(0);
        }
        Command::Snapshot { command: None } => {
            let (api, path) = locate(None)?;
            snapshot::save(&api, &path).await?;
            return Ok(0);
        }
        Command::Snapshot {
            command: Some(snapshot::Command::New { name }),
        } => {
            let (api, path) = locate(name.as_deref())?;
            snapshot::save(&api, &path).await?;
            return Ok(0);
        }
        Command::Ports { name } => {
            let (api, path) = locate(name.as_deref())?;
            ports::list(&api, &path).await?;
            return Ok(0);
        }
        Command::Sleep { name: None } | Command::Whoami if api::in_sandbox() => {
            let api = Api::for_this_sandbox()?;
            if matches!(command, Command::Whoami) {
                sandbox::whoami(&api).await?;
            } else {
                sandbox::sleep(&api).await?;
            }
            return Ok(0);
        }
        Command::Sleep { name: None } => {
            bail!("missing sandbox name: pass one, or run the command inside a sandbox")
        }
        _ => {}
    }

    let api = Api::from_env()?;
    match command {
        Command::Login { .. }
        | Command::Logout
        | Command::Tree
        | Command::Stop { .. }
        | Command::Sleep { name: None }
        | Command::Url { .. }
        | Command::Expose { .. }
        | Command::Ports { .. }
        | Command::Snapshot { command: None } => {
            unreachable!("handled above")
        }
        Command::Sleep { name: Some(name) } => sandbox::sleep_named(&api, &name).await?,
        Command::Whoami => sandbox::signed_in(&api).await?,
        Command::New {
            name,
            ensure,
            from,
            idle,
            size,
            environment,
        } => sandbox::new(&api, name, from, idle, size, environment, ensure).await?,
        Command::Idle { name, seconds } => sandbox::idle(&api, &name, seconds).await?,
        Command::Resize {
            name,
            size,
            restart,
        } => sandbox::resize(&api, &name, size, restart).await?,
        Command::Ls => sandbox::list(&api).await?,
        Command::Rm { names } => sandbox::remove(&api, names).await?,
        Command::Start { name } => sandbox::start(&api, &name).await?,
        Command::Fork { name, names, count } => sandbox::fork(&api, &name, names, count).await?,
        Command::Snapshot {
            command: Some(command),
        } => snapshot::run(&api, command).await?,
        Command::Usage { days: None } => usage::show(&api).await?,
        Command::Usage { days: Some(days) } => usage::by_day(&api, days).await?,
        Command::Billing {
            cap: Some(dollars),
            sandbox,
            ..
        } => billing::cap(&api, &dollars, sandbox.as_deref()).await?,
        Command::Billing {
            auto_top_up: Some(setting),
            ..
        } => billing::auto_top_up(&api, &setting).await?,
        Command::Billing { ledger: None, .. } => billing::show(&api).await?,
        Command::Billing {
            ledger: Some(limit),
            ..
        } => billing::ledger(&api, limit).await?,
        Command::Desktop { command } => desktop::run(&api, command).await?,
        Command::Egress {
            name,
            mode,
            cidrs,
            domains,
        } => sandbox::egress(&api, &name, mode, cidrs, domains).await?,
        Command::Exec {
            name,
            env,
            cwd,
            user,
            stdin,
            detach,
            no_wake,
            argv,
        } => {
            if let Some(cwd) = &cwd {
                shell::check_cwd(cwd)?;
            }
            for arg in &argv {
                shell::check_path("argument", arg)?;
            }
            shell::warn_split(&argv);
            let start = exec::Start::Spawn {
                argv,
                env,
                cwd: cwd.unwrap_or_default(),
                stdin,
                user: user.unwrap_or_default(),
            };
            let options = exec::Options {
                stdin: stdin && !detach,
                detach,
                forward_signals: true,
                no_wake,
            };
            return exec::run(&api, &name, start, options).await;
        }
        Command::Attach {
            name,
            process,
            stdin,
            tail,
            no_follow,
            forward_signals,
            no_wake,
        } => {
            let start = exec::Start::Attach {
                process,
                from_seq: 0,
                tail,
                follow: !no_follow,
            };
            let options = exec::Options {
                stdin,
                detach: false,
                forward_signals,
                no_wake,
            };
            return exec::run(&api, &name, start, options).await;
        }
        Command::Ps { name, all } => process::list(&api, &name, all).await?,
        Command::Kill {
            name,
            process,
            signal,
        } => process::kill(&api, &name, process, &signal).await?,
        Command::Send {
            name,
            process,
            text,
            no_newline,
            eof,
        } => process::send(&api, &name, process, text, !no_newline, eof).await?,
        Command::Write {
            name,
            path,
            file,
            mode,
        } => {
            shell::check_path("path", &path)?;
            files::write(&api, &name, &path, file, mode).await?
        }
        Command::Read { name, path } => {
            shell::check_path("path", &path)?;
            files::read(&api, &name, &path).await?
        }
        Command::Ssh { name, args } => return ssh::connect(&api, &name, args).await,
        Command::SshKey { command } => ssh::keys(&api, command).await?,
        Command::Key { command } => key::run(&api, command).await?,
        Command::Env { command } => env::run(&api, command).await?,
        Command::Environment { command } => env::environments(&api, command).await?,
        Command::Connection { command } => connection::run(&api, command).await?,
        Command::Agent { command } => agent::run(&api, command).await?,
    }
    Ok(0)
}
