#[cfg(feature = "alloc-stats")]
#[global_allocator]
static ALLOCATOR: wye::alloc_stats::Counting = wye::alloc_stats::Counting;

use std::{error::Error, ffi::OsString, process::ExitCode, sync::Arc, time::Duration};

use gateway_core::duration::show;
use wye::{
    Gateway, Resources, UsageFile, UsageOut,
    cli::{
        self, Env, Exit,
        args::{self, ArgsError, Command, Id, Parsed},
        emit,
        files::{self, Found},
        paint::Paint,
        service, token,
    },
};

/// How long `serve` waits, after the server stopped, for blocking work such
/// as a usage-log write to finish before the process exits anyway.
const STOP_WAIT: Duration = Duration::from_secs(1);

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
        ["help" | "--help" | "-h", topic @ ..] => Some(help_for(topic).map_err(usage)?),
        [family] | [family, "--help" | "-h" | "help"] => args::family_help(family),
        [family, "help", sub] => Some(help_for(&[family, sub]).map_err(usage)?),
        _ => None,
    };
    if let Some(text) = help {
        emit(&Paint::stdout().style(&text));
        return Ok(Exit::Done);
    }
    let Some((command, rest)) = Command::find(&args) else {
        return Err(usage(unknown(&args)).into());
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
        Id::Serve => match serve(&parsed, &env) {
            Ok(()) => Exit::Done,
            Err(why) => {
                wye::message(why);
                Exit::Failed
            }
        },
        Id::Start => service::start(&env)?,
        Id::Stop => service::stop(&env)?,
        Id::Status => service::status(&env)?,
        Id::Doctor => cli::doctor::run(&parsed, &env)?,
        Id::Run => cli::run::run(&parsed, &env)?,
        Id::Report => cli::report::run(&parsed, &env)?,
        Id::Init => cli::init::run(&parsed, &env)?,
        Id::TokenKeygen => token::run_keygen(&parsed, &env)?,
        Id::TokenIssue => token::run_issue(&parsed, &env)?,
        Id::Explain => cli::explain::run(&parsed, &env)?,
        Id::PolicyTest => cli::policy_test::run(&parsed, &env)?,
        Id::PolicyDiff => cli::policy_diff::run(&parsed)?,
    };
    Ok(exit)
}

/// `wye help <command>`: that command's help.
fn help_for(topic: &[&str]) -> Result<String, String> {
    if let [family] = topic
        && let Some(help) = args::family_help(family)
    {
        return Ok(help);
    }
    match Command::find(topic) {
        Some((command, [])) => Ok(command.help()),
        _ => Err(unknown(topic)),
    }
}

/// The error for a command `args` does not name.
fn unknown(args: &[&str]) -> String {
    match args {
        [family, sub, ..] if args::family_help(family).is_some() => {
            format!("unknown command `{family} {sub}`; see `wye {family} --help`")
        }
        [first, ..] => args::unknown_command(first),
        [] => args::overview(),
    }
}

/// `wye serve`. Whatever it has to say, an error too, goes to the message log.
fn serve(parsed: &Parsed<'_>, env: &impl Env) -> Result<(), Box<dyn Error>> {
    let found = Found::new(parsed, env)?;
    let config = &found.config;
    let resources = found.named(Resources::resolve(config, found.dir()))?;
    for warning in wye::key_file_warnings(config, found.dir()) {
        wye::message(format_args!("warning: {warning}"));
    }
    let gateway = Arc::new(found.named(Gateway::new(config, resources))?);
    let (usage_out, usage_shown) = match parsed.value("usage-log") {
        Some("-") => (UsageOut::Stream(tokio::io::stdout()), "stdout".to_owned()),
        path => {
            let log = path.map_or_else(|| files::usage_log(env), |path| Ok(path.into()))?;
            let shown = files::tilde(&log, env);
            let file = UsageFile::open(&log).map_err(|e| {
                format!(
                    "cannot open the usage log {shown}: {e}; --usage-log names another file, \
                     or - for stdout"
                )
            })?;
            (UsageOut::File(file), shown)
        }
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let flushed = runtime.block_on(async {
        let listen = config.server.listen;
        let listener = tokio::net::TcpListener::bind(listen)
            .await
            .map_err(|e| wye::cannot_listen(listen, &e))?;
        wye::message(format_args!(
            "{}http://{} (version {}, {} {}, usage log {usage_shown})",
            wye::LISTENING,
            listener.local_addr()?,
            env!("CARGO_PKG_VERSION"),
            if found.written {
                "config"
            } else {
                "no config at"
            },
            files::tilde(&found.path, env),
        ));
        let longest = config.server.drain_delay + config.server.shutdown_grace;
        let shutdown = async {
            stop_signal().await;
            wye::message(format_args!(
                "stopping; open requests have {} to finish (a second Ctrl-C ends them now)",
                show(longest)
            ));
        };
        let flushed = wye::serve(listener, gateway, shutdown, stop_signal(), usage_out).await;
        Ok::<_, Box<dyn Error>>(flushed)
    })?;
    // A write to a stdout nobody reads blocks its thread for good: dropping the
    // runtime would wait on it.
    runtime.shutdown_timeout(STOP_WAIT);
    if !flushed {
        wye::message("the end of the usage log is missing: nothing reads it, or the disk hangs");
    }
    wye::message(wye::STOPPED);
    Ok(())
}

/// Resolves when the process is asked to stop: by Ctrl-C, or by the SIGTERM
/// of a service manager.
async fn stop_signal() {
    #[cfg(unix)]
    {
        let Ok(mut term) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        else {
            let _ = tokio::signal::ctrl_c().await;
            return;
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}
