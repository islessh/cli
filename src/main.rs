mod api;
mod commands;
mod credentials;
mod node;

use std::path::PathBuf;

use anyhow::{anyhow, bail};
use clap::{Parser, Subcommand};

use api::Api;
use commands::{
    agent, billing, connection, desktop, env, exec, files, key, sandbox, snapshot, ssh, usage,
};

#[derive(Parser)]
#[command(name = "isles", version, about = "Run and manage sandboxes")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Save an API key for later commands. Reads it from stdin.
    Login,
    /// Remove the key saved by `login`.
    Logout,
    /// Create a sandbox, or return the existing one with that name.
    New {
        name: Option<String>,
        /// Start from a snapshot instead of the base image.
        #[arg(long, value_name = "SNAPSHOT")]
        from: Option<String>,
        /// Put it to sleep after this many idle seconds. It wakes on next use.
        #[arg(long, value_name = "SECONDS")]
        idle: Option<u32>,
        /// Size in units of 2 vCPUs and 4 GiB: 1, 2, 4 or 8.
        #[arg(long, value_name = "UNITS")]
        size: Option<u32>,
        /// Create it in this environment: its variables and secrets are
        /// applied over the default environment's.
        #[arg(long, value_name = "NAME")]
        environment: Option<String>,
    },
    /// Set how long a sandbox may sit idle before it is put to sleep. 0 means never.
    Idle { name: String, seconds: u32 },
    /// List sandboxes.
    Ls,
    /// Remove sandboxes and everything in them.
    Rm {
        #[arg(required = true)]
        names: Vec<String>,
    },
    /// Freeze a sandbox and free its memory. Inside a sandbox the name may be
    /// omitted: it stops itself, and stays stopped until its owner starts it.
    Stop { name: Option<String> },
    /// Inside a sandbox: put it to sleep now. It wakes on next use.
    Sleep,
    /// Inside a sandbox: print its name, its org and what it exposes.
    Whoami,
    /// Resume a stopped sandbox where it left off.
    Start { name: String },
    /// Copy a running sandbox, memory included. The original keeps running.
    Fork {
        name: String,
        /// Names for the copies. Without any, names are generated.
        names: Vec<String>,
        /// How many copies to make when no names are given.
        #[arg(short = 'n', long, default_value_t = 1)]
        count: usize,
    },
    /// See and drive a sandbox's desktop: screenshots, pointer and keyboard.
    Desktop {
        #[command(subcommand)]
        command: desktop::Command,
    },
    /// Save, list and remove snapshots. Inside a sandbox, with no subcommand:
    /// save the sandbox itself.
    Snapshot {
        #[command(subcommand)]
        command: Option<snapshot::Command>,
    },
    /// Show the org's usage against its limits: sandboxes, snapshots and
    /// snapshot storage. With --days, show running time per day instead.
    Usage {
        /// Show running time by day and by sandbox for the last N days, up
        /// to today (UTC). N defaults to 30.
        #[arg(long, value_name = "N", num_args = 0..=1, default_missing_value = "30")]
        days: Option<u32>,
    },
    /// Show the org's balance, tier, limit and prices. With --ledger, show
    /// payments, credits and charges instead.
    Billing {
        /// Show the newest N ledger entries. N defaults to 20.
        #[arg(long, value_name = "N", num_args = 0..=1, default_missing_value = "20")]
        ledger: Option<u32>,
    },
    /// Set what a sandbox may connect out to.
    Egress {
        name: String,
        /// open, deny or allow.
        mode: String,
        /// With allow: an address range that stays reachable. Repeatable.
        #[arg(long = "cidr")]
        cidrs: Vec<String>,
        /// With allow: a domain that stays reachable, with its subdomains. Repeatable.
        #[arg(long = "domain")]
        domains: Vec<String>,
    },
    /// Print the HTTPS address of a port in a sandbox: `isles url NAME PORT`.
    /// Inside a sandbox the name may be omitted, and so may the port, which
    /// prints the sandbox's hostname.
    Url {
        #[arg(value_name = "[NAME] PORT", num_args = 0..=2)]
        target: Vec<String>,
    },
    /// Expose a port publicly and print its address: over HTTPS with no token
    /// needed, or with --raw over TCP and UDP at a dedicated address.
    /// `isles expose NAME PORT`; inside a sandbox the name may be omitted.
    Expose {
        #[arg(value_name = "[NAME] PORT", num_args = 1..=2, required = true)]
        target: Vec<String>,
        /// For services that are not HTTP: a database, a game server, a VPN.
        #[arg(long, conflicts_with = "close")]
        raw: bool,
        /// Stop exposing the port, however it was exposed.
        #[arg(long)]
        close: bool,
    },
    /// Run a command in a sandbox.
    Exec {
        name: String,
        /// Set an environment variable. Repeatable.
        #[arg(short = 'e', long = "env", value_name = "KEY=VALUE")]
        env: Vec<String>,
        /// Working directory.
        #[arg(long)]
        cwd: Option<String>,
        /// Run as this user, such as `root`, instead of the sandbox's default user.
        #[arg(short = 'u', long)]
        user: Option<String>,
        /// Pass this terminal's stdin to the command.
        #[arg(short = 'i', long)]
        stdin: bool,
        /// Start it and return at once, printing a process ID for `attach`.
        #[arg(short = 'd', long)]
        detach: bool,
        #[arg(last = true, required = true)]
        argv: Vec<String>,
    },
    /// Follow a process started earlier, from the oldest output still buffered.
    Attach {
        name: String,
        process: u64,
        /// Pass this terminal's stdin to the process.
        #[arg(short = 'i', long)]
        stdin: bool,
    },
    /// Write a file in a sandbox, from a local file or stdin.
    Write {
        name: String,
        path: String,
        file: Option<PathBuf>,
        /// Permission bits, like 644.
        #[arg(long)]
        mode: Option<String>,
    },
    /// Print a file from a sandbox.
    Read { name: String, path: String },
    /// Open a shell in a sandbox over SSH, or run what follows the name.
    /// Needs a key added with `isles ssh-key add`. Arguments are passed to ssh unchanged.
    Ssh {
        name: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Add, list and remove the SSH keys that can log in to sandboxes.
    SshKey {
        #[command(subcommand)]
        command: ssh::KeyCommand,
    },
    /// Create, list and revoke API keys and their permissions.
    Key {
        #[command(subcommand)]
        command: key::Command,
    },
    /// List, set and remove the variables and secrets sandboxes get as
    /// environment variables. By default they apply to every sandbox; with
    /// --environment, to sandboxes created in that environment; with
    /// --sandbox, to that sandbox only. A sandbox picks them up at its next start.
    Env {
        #[command(subcommand)]
        command: env::Command,
    },
    /// Create, list and remove environments, and see their versions. An
    /// environment is a named set of variables and secrets a sandbox can be
    /// created in.
    Environment {
        #[command(subcommand)]
        command: env::EnvironmentCommand,
    },
    /// Store a provider's key with Isles and let sandboxes use it without
    /// holding it: they get a token that only works from inside them.
    Connection {
        #[command(subcommand)]
        command: connection::Command,
    },
    /// Choose which connection each coding agent runs on, so that it works in
    /// every sandbox without manual setup.
    Agent {
        #[command(subcommand)]
        command: agent::Command,
    },
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let outcome = match cli.command {
        Command::Login => api::login().await.map(|()| 0),
        Command::Logout => api::logout().map(|()| 0),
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
        Some(name) => Ok((Api::from_env()?, format!("/v1/sandboxes/{name}"))),
        None if api::in_sandbox() => Ok((Api::for_this_sandbox()?, "/v1/self".into())),
        None => bail!("missing sandbox name; it can only be omitted inside a sandbox"),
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
            sandbox::url(&api, &path, port).await?;
            return Ok(0);
        }
        Command::Expose { target, raw, close } => {
            let (name, port) = name_and_port(target)?;
            let (api, path) = locate(name)?;
            let Some(port) = port else {
                bail!("missing port")
            };
            sandbox::expose(&api, &path, port, *raw, *close).await?;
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
        Command::Sleep | Command::Whoami => {
            if !api::in_sandbox() {
                bail!("this command only works inside a sandbox");
            }
            let api = Api::for_this_sandbox()?;
            if matches!(command, Command::Sleep) {
                sandbox::sleep(&api).await?;
            } else {
                sandbox::whoami(&api).await?;
            }
            return Ok(0);
        }
        _ => {}
    }

    let api = Api::from_env()?;
    match command {
        Command::Login
        | Command::Logout
        | Command::Stop { .. }
        | Command::Sleep
        | Command::Whoami
        | Command::Url { .. }
        | Command::Expose { .. }
        | Command::Snapshot { command: None } => {
            unreachable!("handled above")
        }
        Command::New {
            name,
            from,
            idle,
            size,
            environment,
        } => sandbox::new(&api, name, from, idle, size, environment).await?,
        Command::Idle { name, seconds } => sandbox::idle(&api, &name, seconds).await?,
        Command::Ls => sandbox::list(&api).await?,
        Command::Rm { names } => sandbox::remove(&api, names).await?,
        Command::Start { name } => sandbox::start(&api, &name).await?,
        Command::Fork { name, names, count } => sandbox::fork(&api, &name, names, count).await?,
        Command::Snapshot {
            command: Some(command),
        } => snapshot::run(&api, command).await?,
        Command::Usage { days: None } => usage::show(&api).await?,
        Command::Usage { days: Some(days) } => usage::by_day(&api, days).await?,
        Command::Billing { ledger: None } => billing::show(&api).await?,
        Command::Billing {
            ledger: Some(limit),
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
            argv,
        } => {
            let start = exec::Start::Spawn {
                argv,
                env,
                cwd: cwd.unwrap_or_default(),
                stdin,
                user: user.unwrap_or_default(),
            };
            return exec::run(&api, &name, start, stdin, detach).await;
        }
        Command::Attach {
            name,
            process,
            stdin,
        } => {
            let start = exec::Start::Attach {
                process,
                from_seq: 0,
            };
            return exec::run(&api, &name, start, stdin, false).await;
        }
        Command::Write {
            name,
            path,
            file,
            mode,
        } => files::write(&api, &name, &path, file, mode).await?,
        Command::Read { name, path } => files::read(&api, &name, &path).await?,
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
