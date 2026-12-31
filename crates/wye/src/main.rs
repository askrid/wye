#[cfg(feature = "alloc-stats")]
#[global_allocator]
static ALLOCATOR: wye::alloc_stats::Counting = wye::alloc_stats::Counting;

use std::{error::Error, ffi::OsString, process::ExitCode};

use wye::cli::{
    self, Exit,
    args::{self, ArgsError, Command, Id},
    emit,
    paint::Paint,
    service,
};

/// Exit status: wrong usage.
const USAGE: u8 = 2;

fn main() -> ExitCode {
    match run(std::env::args_os().skip(1).collect()) {
        Ok(exit) => ExitCode::from(exit as u8),
        Err(e) => {
            eprintln!("{} {e}", Paint::stderr().red("wye:"));
            let usage = matches!(e.downcast_ref(), Some(cli::Error::Usage(_)));
            ExitCode::from(if usage { USAGE } else { Exit::Failed as u8 })
        }
    }
}

fn run(args: Vec<OsString>) -> Result<Exit, Box<dyn Error>> {
    let usage = |why: String| cli::Error::Usage(why);
    let args: Vec<&str> = args
        .iter()
        .map(|a| {
            a.to_str()
                .ok_or_else(|| usage("arguments must be valid UTF-8".into()))
        })
        .collect::<Result<_, _>>()?;
    let help = match args.as_slice() {
        [] | ["--help" | "-h" | "help"] => Some(args::overview()),
        ["--version" | "-V" | "version"] => Some(format!("wye {}\n", env!("CARGO_PKG_VERSION"))),
        ["help" | "--help" | "-h", topic @ ..] => match Command::find(topic) {
            Some((command, _)) => Some(command.help()),
            None => return Err(usage(args::unknown_command(topic)).into()),
        },
        _ => None,
    };
    if let Some(text) = help {
        emit(&Paint::stdout().style(&text));
        return Ok(Exit::Done);
    }
    let Some((command, rest)) = Command::find(&args) else {
        return Err(usage(args::unknown_command(&args)).into());
    };
    let parsed = match command.parse(rest) {
        Ok(parsed) => parsed,
        Err(ArgsError::Help) => {
            emit(&Paint::stdout().style(&command.help()));
            return Ok(Exit::Done);
        }
        Err(ArgsError::Missing(why)) => return Err(usage(why).into()),
        Err(ArgsError::Usage(why)) => {
            return Err(usage(format!(
                "{why}\nusage: {}\nmore: wye {} --help",
                command.usage(),
                command.name
            ))
            .into());
        }
    };
    let env = |name: &str| std::env::var(name).ok();
    let exit = match command.id {
        Id::Serve => cli::serve::run(&parsed, &env),
        Id::Start => service::start(&env)?,
        Id::Stop => service::stop(&env)?,
        Id::Status => service::status(&env)?,
        Id::Check => cli::check::run(&parsed, &env)?,
        Id::Run => cli::run::run(&parsed, &env)?,
        Id::Report => cli::report::run(&parsed, &env)?,
        Id::Init => cli::init::run(&parsed, &env)?,
        Id::Token => cli::token::run(&parsed, &env)?,
        Id::Explain => cli::explain::run(&parsed, &env)?,
    };
    Ok(exit)
}
