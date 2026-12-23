use std::io::{self, Write};
static HELP: &[(&str, &str)] = include!("../assets/help.rs");

pub fn dispatch(args: &[&str]) -> Option<io::Result<()>> {
    let topic = match args {
        ["help", rest @ ..] => Some(rest),
        [rest @ .., "--help" | "-h"] => Some(rest),
        [] => Some(args),
        _ => None,
    };
    if let Some(words) = topic {
        let name = words.join(" ");
        if let Some((_, doc)) = HELP.iter().find(|(key, _)| *key == name) {
            return Some(
                io::stdout().lock().write_all(
                    doc.replace("@NOCA_HOME@", &std::env::var("HOME").unwrap_or_default())
                        .as_bytes(),
                ),
            );
        }
    }
    if let Some(result) = crate::mcp::dispatch(args) {
        return Some(result);
    }
    if let ["transfer", rest @ ..] = args {
        let argv = rest.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        std::process::exit(noca_transfer::run(&argv));
    }
    if let ["agent-skill", rest @ ..] = args {
        let args = rest.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        std::process::exit(noca_skills::run(&args));
    }
    if let Some((command, json)) = list_options(args) {
        match command.as_slice() {
            ["vm", "list"] => return Some(crate::vm::list(json)),
            ["router", "route", "list"] => return Some(crate::routes::list(json)),
            ["router", "provider", "list"] => return crate::routes::providers(json),
            _ => (),
        }
    }
    let mut words = Vec::new();
    let mut it = args.iter().copied();
    while let Some(arg) = it.next() {
        match arg {
            "-v" | "--verbose" | "--verbose=true" | "--verbose=false" => (),
            "-o" | "--output" | "--config" => {
                if it.next().is_none() {
                    let flag = if arg == "-o" { "'o' in -o" } else { arg };
                    return Some(Err(io::Error::other(format!(
                        "flag needs an argument: {flag}"
                    ))));
                }
            }
            _ if arg.starts_with("--output=") || arg.starts_with("--config=") => (),
            "--" => {
                words.extend(it);
                break;
            }
            _ if arg.starts_with("--") => {
                return Some(Err(io::Error::other(format!(
                    "unknown flag: {}",
                    arg.split('=').next()?
                ))));
            }
            _ if arg.starts_with('-') => {
                return Some(Err(io::Error::other(format!(
                    "unknown shorthand flag: '{}' in {arg}",
                    arg.chars().nth(1)?
                ))));
            }
            _ if words.is_empty() && !matches!(arg, "version" | "actions") => return None,
            _ => words.push(arg),
        }
    }
    match words.as_slice() {
        ["actions", ..] => Some(writeln!(
            io::stdout().lock(),
            "{}",
            include_str!("../assets/actions.md").trim()
        )),
        ["version"] => Some(writeln!(
            io::stdout().lock(),
            "noca {} (commit: {}, built: {})",
            option_env!("NOCA_VERSION").unwrap_or("dev"),
            option_env!("NOCA_COMMIT").unwrap_or("none"),
            option_env!("NOCA_BUILD_DATE").unwrap_or("unknown")
        )),
        ["version", bad, ..] => Some(Err(io::Error::other(format!(
            "unknown command {bad:?} for \"noca version\""
        )))),
        _ => None,
    }
}

// Cobra persistent options may appear on either side of a subcommand.
fn list_options<'a>(args: &[&'a str]) -> Option<(Vec<&'a str>, bool)> {
    if !args.contains(&"list") {
        return None;
    }
    let mut iter = args.iter().copied();
    let mut output = "text";
    let mut words = Vec::new();
    while let Some(word) = iter.next() {
        match word {
            "-o" | "--output" => output = iter.next()?,
            "--config" => {
                iter.next()?;
            }
            "-v" | "--verbose" | "--verbose=true" | "--verbose=false" => (),
            arg if arg.starts_with("--config=") => (),
            arg if arg.starts_with("--output=") => output = arg.strip_prefix("--output=")?,
            arg if arg.starts_with("-o") => {
                output = arg.strip_prefix("-o")?.trim_start_matches('=')
            }
            arg if arg.starts_with('-') => return None,
            arg => words.push(arg),
        }
    }
    Some((words, output.trim().eq_ignore_ascii_case("json")))
}
