//! `wye serve`: the gateway itself, in the foreground.

use std::{error::Error, sync::Arc, time::Duration};

use gateway_core::duration::show;

use super::{
    Env, Exit,
    args::Parsed,
    files::{self, Found},
};
use crate::{
    Gateway, LISTENING, Resources, STOPPED, message, server,
    startup::{cannot_listen, key_file_warnings},
    usage_log::{UsageFile, UsageOut},
};

/// How long it waits, after the server stopped, for blocking work such as a
/// usage-log write to finish before the process exits anyway.
const STOP_WAIT: Duration = Duration::from_secs(1);

/// `wye serve`. Whatever it has to say, an error too, goes to the message log.
pub fn run(parsed: &Parsed<'_>, env: &impl Env) -> Exit {
    match serve(parsed, env) {
        Ok(()) => Exit::Done,
        Err(why) => {
            message(why);
            Exit::Failed
        }
    }
}

fn serve(parsed: &Parsed<'_>, env: &impl Env) -> Result<(), Box<dyn Error>> {
    let found = Found::new(parsed, env)?;
    let config = &found.config;
    let resources = found.named(Resources::resolve(config, found.dir()))?;
    for warning in key_file_warnings(config, found.dir()) {
        message(format_args!("warning: {warning}"));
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
            .map_err(|e| cannot_listen(listen, &e))?;
        message(format_args!(
            "{LISTENING}http://{} (version {}, {} {}, usage log {usage_shown})",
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
            message(format_args!(
                "stopping; open requests have {} to finish (a second Ctrl-C ends them now)",
                show(longest)
            ));
        };
        let flushed = server::serve(listener, gateway, shutdown, stop_signal(), usage_out).await;
        Ok::<_, Box<dyn Error>>(flushed)
    })?;
    // A write to a stdout nobody reads blocks its thread for good: dropping the
    // runtime would wait on it.
    runtime.shutdown_timeout(STOP_WAIT);
    if !flushed {
        message("the end of the usage log is missing: nothing reads it, or the disk hangs");
    }
    message(STOPPED);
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
