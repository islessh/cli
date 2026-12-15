//! Arguments a Windows shell changed on the way in: Git Bash turns Unix paths
//! into Windows ones, and PowerShell splits `-name:value` after `--`.

use anyhow::bail;

fn normalized(path: &str) -> String {
    path.replace('\\', "/").to_ascii_lowercase()
}

fn is_windows_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() > 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\')
}

/// Where Git for Windows is installed, which Git Bash puts in front of paths.
fn git_roots() -> Vec<String> {
    let mut roots = vec!["c:/program files/git".to_string()];
    for var in ["EXEPATH", "SHELL"] {
        let Ok(value) = std::env::var(var) else {
            continue;
        };
        let mut path = normalized(&value).trim_end_matches('/').to_string();
        while let Some(parent) = ["/bash.exe", "/bin", "/usr"]
            .iter()
            .find_map(|suffix| path.strip_suffix(suffix))
        {
            path = parent.to_string();
        }
        if is_windows_path(&path) {
            roots.push(path);
        }
    }
    roots
}

/// Refuses a sandbox path that Git Bash rewrote into a Windows one.
pub fn check_path(what: &str, value: &str) -> anyhow::Result<()> {
    if !cfg!(windows) || !is_windows_path(value) {
        return Ok(());
    }
    let lower = normalized(value);
    for root in git_roots() {
        if lower
            .strip_prefix(&root)
            .is_some_and(|rest| rest.starts_with('/'))
        {
            let original = &value.replace('\\', "/")[root.len()..];
            bail!(
                "{what} {value} is {original} rewritten by Git Bash: set MSYS_NO_PATHCONV=1 or write it as /{original}"
            );
        }
    }
    Ok(())
}

/// The same for a working directory, which is never a path on this machine.
pub fn check_cwd(value: &str) -> anyhow::Result<()> {
    check_path("--cwd", value)?;
    if !cfg!(windows) || !is_windows_path(value) {
        return Ok(());
    }
    let home = std::env::var("USERPROFILE")
        .map(|home| normalized(&home))
        .unwrap_or_default();
    match normalized(value).strip_prefix(&home) {
        Some(rest) if !home.is_empty() && rest.starts_with('/') => {
            let rest = &value.replace('\\', "/")[home.len()..];
            bail!(
                "--cwd {value} is ~{rest} expanded on this machine: write '~{rest}' in quotes for the sandbox user's home"
            )
        }
        _ => bail!(
            "--cwd {value} is a path on this machine: give a path in the sandbox, such as /home/user/app"
        ),
    }
}

/// PowerShell passes `-XX:+UseZGC` as `-XX:` and `+UseZGC` when it comes after `--`.
pub fn warn_split(argv: &[String]) {
    if !cfg!(windows) || !std::env::args().any(|arg| arg == "--") {
        return;
    }
    for pair in argv.windows(2) {
        let (first, next) = (&pair[0], &pair[1]);
        let name = first
            .strip_prefix('-')
            .and_then(|rest| rest.strip_suffix(':'));
        if name.is_some_and(|name| !name.is_empty() && !name.contains(':')) {
            eprintln!(
                "warning: PowerShell splits {first}{next} into two arguments after `--`: write '{first}{next}' in quotes or leave out the `--`"
            );
        }
    }
}
