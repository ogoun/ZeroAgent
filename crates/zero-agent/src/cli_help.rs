//! Translate only static clap help. Argument names, values and structured output stay verbatim.
use clap::{Command, builder::StyledStr};
use std::collections::BTreeMap;

fn map(command: Command, text: &impl Fn(&StyledStr) -> String) -> Command {
    let about = command.get_about().map(text);
    let long = command.get_long_about().map(text);
    let mut command = command;
    if let Some(copy) = about {
        command = command.about(copy);
    }
    if let Some(copy) = long {
        command = command.long_about(copy);
    }
    command
        .mut_args(|mut arg| {
            if let Some(copy) = arg.get_help().map(text) {
                arg = arg.help(copy);
            }
            if let Some(copy) = arg.get_long_help().map(text) {
                arg = arg.long_help(copy);
            }
            arg
        })
        .mut_subcommands(|sub| map(sub, text))
}

type Catalogue = BTreeMap<String, String>;

fn english(command: Command) -> Command {
    let copy: Catalogue = serde_json::from_str(include_str!("help.en.json")).expect("English help");
    map(command, &|s| {
        let key = s.to_string();
        copy.get(&key).cloned().unwrap_or(key)
    })
}

pub fn localized(command: Command) -> Command {
    // Don't deserialize the catalogue on the hot path of a hook or a tool call.
    if std::env::var("ZA_LANG").as_deref() == Ok("ru")
        || !(std::env::args_os().len() <= 1
            || std::env::args_os()
                .skip(1)
                .any(|arg| arg == "--help" || arg == "-h" || arg == "help"))
    {
        return command;
    }
    english(command)
}

#[test]
fn help_catalogue() {
    use clap::CommandFactory;
    use std::cell::RefCell;
    let strings = RefCell::new(Catalogue::new());
    let collect = |s: &StyledStr| {
        let key = s.to_string();
        if key.chars().any(|c| ('\u{0400}'..='\u{04ff}').contains(&c)) {
            strings.borrow_mut().insert(key.clone(), String::new());
        }
        key
    };
    map(super::Cli::command(), &collect);
    if let Some(dir) = std::env::var_os("EXTRACT_CLI_HELP") {
        let file = std::path::PathBuf::from(dir).join(concat!(env!("CARGO_PKG_NAME"), ".json"));
        std::fs::write(file, serde_json::to_string_pretty(&strings).unwrap()).unwrap();
        return;
    }
    strings.borrow_mut().clear();
    map(english(super::Cli::command()), &collect);
    assert!(
        strings.borrow().is_empty(),
        "{:?}",
        strings.borrow().keys().next()
    );
}
