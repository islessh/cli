//! `isles __commands`: the command tree as JSON, which the docs build turns into reference pages.

use clap::builder::OsStr;
use clap::{Arg, ArgAction, Command};
use serde_json::{Value, json};

pub fn print(mut root: Command) {
    root.build();
    let tree = command(&mut root, "isles");
    println!("{}", serde_json::to_string_pretty(&tree).expect("json"));
}

fn command(cmd: &mut Command, path: &str) -> Value {
    let usage = cmd
        .render_usage()
        .to_string()
        .trim_start_matches("Usage:")
        .trim()
        .to_string();
    let args: Vec<Value> = cmd
        .get_arguments()
        .filter(|arg| !arg.is_hide_set() && !matches!(arg.get_id().as_str(), "help" | "version"))
        .map(argument)
        .collect();
    let subcommands: Vec<Value> = cmd
        .get_subcommands_mut()
        .filter(|sub| !sub.is_hide_set() && sub.get_name() != "help")
        .map(|sub| {
            let path = format!("{path} {}", sub.get_name());
            command(sub, &path)
        })
        .collect();
    json!({
        "name": cmd.get_name(),
        "path": path,
        "about": cmd.get_about().map(ToString::to_string),
        "long_about": cmd.get_long_about().map(ToString::to_string),
        "after_long_help": cmd.get_after_long_help().map(ToString::to_string),
        "usage": usage,
        "aliases": cmd.get_visible_aliases().collect::<Vec<_>>(),
        "subcommand_required": cmd.is_subcommand_required_set(),
        "args": args,
        "subcommands": subcommands,
    })
}

fn argument(arg: &Arg) -> Value {
    let takes_value = matches!(arg.get_action(), ArgAction::Set | ArgAction::Append);
    let multiple = matches!(arg.get_action(), ArgAction::Append)
        || arg.get_num_args().is_some_and(|n| n.max_values() > 1);
    let text = |values: &[OsStr]| {
        let values = values.iter().map(|v| v.to_string_lossy().into_owned());
        if takes_value {
            values.collect()
        } else {
            Vec::new()
        }
    };
    let possible: Vec<Value> = arg
        .get_possible_values()
        .iter()
        .filter(|value| !value.is_hide_set())
        .map(|value| json!({ "name": value.get_name(), "help": value.get_help().map(ToString::to_string) }))
        .collect();
    json!({
        "id": arg.get_id().as_str(),
        "positional": arg.is_positional(),
        "long": arg.get_long(),
        "short": arg.get_short().map(String::from),
        "value_names": arg.get_value_names().unwrap_or_default().iter().map(|v| v.as_str()).collect::<Vec<_>>(),
        "help": arg.get_help().map(ToString::to_string),
        "long_help": arg.get_long_help().map(ToString::to_string),
        "required": arg.is_required_set(),
        "takes_value": takes_value,
        "multiple": multiple,
        "last": arg.is_last_set(),
        "defaults": text(arg.get_default_values()),
        "possible_values": possible,
        "env": arg.get_env().map(|env| env.to_string_lossy().into_owned()),
    })
}
