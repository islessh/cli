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
        /// Read an API key from stdin instead of opening the browser.
        #[arg(long)]
        key: bool,
    },
    /// Remove the saved API key
    Logout,
    /// Create a sandbox
    ///
    /// Prints the name. Fails if the name is in use, unless you pass --ensure.
    /// Without NAME, Isles picks one.
    New {
        name: Option<String>,
        /// If you already have this sandbox, use it as it is. Starts it if it is stopped.
        #[arg(long, requires = "name")]
        ensure: bool,
        /// Start from a snapshot instead of the base image.
        #[arg(long, value_name = "SNAPSHOT")]
        from: Option<String>,
        /// Go to sleep after this many seconds without use. 0 means never. The
        /// default is 1800.
        #[arg(long, value_name = "SECONDS")]
        idle: Option<u32>,
        /// Size in units: 1, 2, 4 or 8. 1 unit is 2 vCPUs and 4 GiB of memory.
        /// The default is 1. Use 2 for coding agents.
        #[arg(long, value_name = "UNITS", value_parser = sandbox_size)]
        size: Option<u32>,
        /// Create the sandbox in this environment instead of the default one.
        #[arg(long, value_name = "NAME")]
        environment: Option<String>,
    },
    /// Set how long a sandbox stays running without use
    ///
    /// After SECONDS without use, it goes to sleep. 0 means never. The most is
    /// 604800, which is 7 days.
    Idle { name: String, seconds: u32 },
    /// Change a sandbox's CPU and memory
    ///
    /// A stopped sandbox stays stopped. To resize a running or sleeping one, save
    /// your work and pass --restart. Files on disk are kept.
    Resize {
        name: String,
        /// Size in units: 1, 2, 4 or 8. 1 unit is 2 vCPUs and 4 GiB of memory.
        #[arg(value_parser = sandbox_size)]
        size: u32,
        /// Stop, resize and start the sandbox. This ends its processes.
        #[arg(long)]
        restart: bool,
    },
    /// List sandboxes
    Ls,
    /// Remove sandboxes and their files
    ///
    /// Snapshots of them are kept.
    Rm {
        #[arg(required = true)]
        names: Vec<String>,
    },
    /// Stop a sandbox
    ///
    /// Ends its processes and keeps its files. It stays off until you start it.
    /// Inside a sandbox, NAME is optional.
    Stop { name: Option<String> },
    /// Put a sandbox to sleep
    ///
    /// It wakes the next time you use it. Inside a sandbox, NAME is optional.
    Sleep { name: Option<String> },
    /// Show the organization and API key in use
    ///
    /// Inside a sandbox, shows that sandbox's details instead.
    Whoami,
    /// Start a stopped sandbox or wake a sleeping one
    Start { name: String },
    /// Copy a running or sleeping sandbox
    ///
    /// The copies have the same files, memory and processes. The original keeps
    /// running. Prints the names of the copies.
    Fork {
        name: String,
        /// Names for the copies. Without any, Isles picks them.
        names: Vec<String>,
        /// How many copies to make if you pass no names, up to 64.
        #[arg(short = 'n', long, default_value_t = 1, conflicts_with = "names")]
        count: usize,
    },
    /// Control a sandbox's desktop
    Desktop {
        #[command(subcommand)]
        command: desktop::Command,
    },
    /// Manage snapshots
    ///
    /// Inside a sandbox, `isles snapshot` without a subcommand saves that sandbox.
    Snapshot {
        #[command(subcommand)]
        command: Option<snapshot::Command>,
    },
    /// Show usage and limits
    Usage {
        /// Show running time, snapshot storage and estimated cost for each of
        /// the last N days (UTC), and running time by sandbox. N defaults to 30.
        #[arg(long, value_name = "N", num_args = 0..=1, default_missing_value = "30")]
        days: Option<u32>,
    },
    /// Show balance, spend and prices
    Billing {
        /// Show the newest N payments and charges. N defaults to 20.
        #[arg(long, value_name = "N", num_args = 0..=1, default_missing_value = "20")]
        ledger: Option<u32>,
        /// Set the most to spend in a calendar month (UTC), in dollars, or `off`.
        #[arg(long, value_name = "DOLLARS", conflicts_with = "ledger")]
        cap: Option<String>,
        /// With --cap: cap what this sandbox costs to run, not the organization's spend.
        #[arg(long, value_name = "NAME", requires = "cap")]
        sandbox: Option<String>,
        /// Charge the saved card ADD dollars when the balance falls below BELOW
        /// dollars, such as `5:20`, or `off`.
        #[arg(long, value_name = "BELOW:ADD", conflicts_with_all = ["ledger", "cap"])]
        auto_top_up: Option<String>,
    },
    /// Set outbound network access
    ///
    /// The change applies immediately. Connections made with `isles connection`
    /// work in every mode.
    Egress {
        name: String,
        /// `open` allows everything, `deny` blocks everything, and `allow` allows
        /// only what you list with --domain and --cidr.
        mode: String,
        /// With allow: an IPv4 address or range to allow, such as
        /// `203.0.113.0/24`. Repeatable.
        #[arg(long = "cidr")]
        cidrs: Vec<String>,
        /// With allow: a domain to allow. `example.com` does not include its
        /// subdomains. `*.example.com` allows only those. Repeatable.
        #[arg(long = "domain")]
        domains: Vec<String>,
    },
    /// Print a port's HTTPS address
    ///
    /// If the port is private, the address includes a token, so keep it secret.
    /// Inside a sandbox, NAME is optional, and without PORT this prints the
    /// sandbox's hostname.
    Url {
        #[arg(value_name = "[NAME] PORT", num_args = 0..=2)]
        target: Vec<String>,
    },
    /// Make a port public
    ///
    /// Prints the address. Anyone who has it can then open the port without a
    /// token. Inside a sandbox, NAME is optional.
    Expose {
        #[arg(value_name = "[NAME] PORT", num_args = 1..=2, required = true)]
        target: Vec<String>,
        /// Accept TCP and UDP instead of HTTPS, such as for a database, a game
        /// server or a VPN.
        #[arg(long, conflicts_with = "close")]
        raw: bool,
        /// Make the port private again.
        #[arg(long)]
        close: bool,
    },
    /// List public ports and their addresses
    ///
    /// Inside a sandbox, NAME is optional.
    Ports { name: Option<String> },
    /// Run a command
    ///
    /// Runs one program without a shell, and exits with its exit code. For pipes
    /// or `&&`, run `sh -c '...'`. Wakes the sandbox if it is sleeping.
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
        /// Pass stdin to the command. With -d, keep its stdin open for `isles send`.
        #[arg(short = 'i', long)]
        stdin: bool,
        /// Run in the background and print the process ID.
        #[arg(short = 'd', long)]
        detach: bool,
        /// Fail if the sandbox is sleeping, instead of waking it.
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
    /// Follow the output of a background process
    ///
    /// PROCESS is the process ID from `isles ps`. Ctrl+C stops following, and the
    /// process keeps running. Wakes the sandbox if it is sleeping.
    Attach {
        name: String,
        process: u64,
        /// Send your input to the process. When the input ends, stop following
        /// and leave the process's stdin open.
        #[arg(short = 'i', long)]
        stdin: bool,
        /// Start at the last N lines.
        #[arg(long, value_name = "N")]
        tail: Option<u32>,
        /// Print the output kept so far and exit.
        #[arg(long)]
        no_follow: bool,
        /// Make Ctrl+C interrupt the process, instead of leaving it running.
        #[arg(long)]
        forward_signals: bool,
        /// Fail if the sandbox is sleeping, instead of waking it.
        #[arg(long)]
        no_wake: bool,
    },
    /// List processes started with `isles exec` or the SDK
    ///
    /// Use the ID column with `isles attach`, `send` and `kill`. PID is the
    /// process's Linux PID.
    Ps {
        name: String,
        /// Include exited processes.
        #[arg(short = 'a', long)]
        all: bool,
    },
    /// Stop a process or send it another signal
    ///
    /// PROCESS is the process ID from `isles ps`, not the Linux PID.
    Kill {
        name: String,
        process: u64,
        /// Signal name or number, such as TERM, INT or KILL.
        #[arg(short = 's', long, default_value = "TERM")]
        signal: String,
    },
    /// Send a line to a background process
    ///
    /// Start the process with `isles exec -d -i`, which keeps its stdin open.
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
    /// Write a file to a sandbox
    ///
    /// Copies the local FILE to PATH in the sandbox. Without FILE, reads stdin.
    Write {
        name: String,
        path: String,
        file: Option<PathBuf>,
        /// The file's permissions in octal, such as 644.
        #[arg(long)]
        mode: Option<String>,
    },
    /// Print a file from a sandbox
    Read { name: String, path: String },
    /// Open a shell over SSH
    ///
    /// Passes everything after the name to `ssh`. If the organization has none of
    /// your SSH keys, adds one first, and creates one if you have none.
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
    /// Sandboxes get both as environment variables at their next start.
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
    /// Manage connections to other services
    ///
    /// A connection lets sandboxes use an API without having its key. Isles keeps
    /// the key, and each sandbox gets a token that works only inside it.
    Connection {
        #[command(subcommand)]
        command: connection::Command,
    },
    /// Choose the login of each coding agent
    ///
    /// An agent that uses a connection as its login starts signed in, in every
    /// sandbox of that environment.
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
