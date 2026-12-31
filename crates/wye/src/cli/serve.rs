//! `wye serve`: the gateway itself, in the foreground.

use std::{error::Error, net::SocketAddr, sync::Arc, time::Duration};

use gateway_core::duration::show;
use tokio::{net::TcpListener, sync::watch};

use super::{
    Env, Exit,
    args::Parsed,
    files::{self, Found},
};
use crate::{
    LISTENING, METRICS_AT, STOPPED, THROUGH, message,
    proxy::Proxy,
    server::{self, metrics_url},
    startup::{LISTEN, PROMETHEUS_LISTEN, addresses, cannot_listen},
    usage_log::{UsageFile, UsageOut},
};

mod config_files;

use config_files::ConfigFiles;

/// How long it waits, after the server stopped, for blocking work such as a
/// usage-log write to finish before the process exits anyway.
const STOP_WAIT: Duration = Duration::from_secs(1);

/// `wye serve`. Whatever it has to say, an error too, goes to the message log.
pub fn run(parsed: &Parsed<'_>, env: impl Env + Copy + Send + 'static) -> Exit {
    match serve(parsed, env) {
        Ok(()) => Exit::Done,
        Err(why) => {
            message(why);
            Exit::Failed
        }
    }
}

fn serve(parsed: &Parsed<'_>, env: impl Env + Copy + Send + 'static) -> Result<(), Box<dyn Error>> {
    let proxy = Proxy::from_env(env)?;
    let mut config_files = ConfigFiles::new(files::config_path(parsed, &env)?, proxy.clone());
    let (found, gateway) = config_files.gateway(|| Found::new(parsed, &env), None)?;
    let (usage_out, usage_shown) = match parsed.value("usage-log") {
        Some("-") => (UsageOut::Stream(tokio::io::stdout()), "stdout".to_owned()),
        path => {
            let log = path.map_or_else(|| files::usage_log(&env), |path| Ok(path.into()))?;
            let shown = files::tilde(&log, &env);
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
        let listen = async |address: SocketAddr, setting| {
            let listener = TcpListener::bind(address).await;
            listener.map_err(|e| cannot_listen(address, setting, &e))
        };
        let listener = listen(found.config.server.listen, LISTEN).await?;
        let mut metrics_at = String::new();
        let metrics_listener = match found.config.telemetry.prometheus_listen {
            Some(address) => {
                let listener = listen(address, PROMETHEUS_LISTEN).await?;
                metrics_at = format!("{METRICS_AT}{}", metrics_url(listener.local_addr()?));
                Some(listener)
            }
            None => None,
        };
        message(format_args!(
            "{LISTENING}{}://{} (version {}, {} {}, usage log {usage_shown}{metrics_at}{})",
            match found.config.server.certificate {
                Some(_) => "https",
                None => "http",
            },
            listener.local_addr()?,
            env!("CARGO_PKG_VERSION"),
            if found.written {
                "config"
            } else {
                "no config at"
            },
            files::tilde(&found.path, &env),
            proxy.map_or(String::new(), |proxy| format!("{THROUGH}{proxy}")),
        ));
        let (gateways, current) = watch::channel(Arc::new(gateway));
        // A thread of its own, because a file on a disk that hangs would hold
        // up the requests.
        let listens: Vec<_> = addresses(&found.config).collect();
        std::thread::spawn(move || config_files.follow(&listens, &gateways, &env));
        let served = current.clone();
        let shutdown = async {
            stop_signal().await;
            let longest = {
                let gateway = current.borrow();
                gateway.drain_delay + gateway.shutdown_grace
            };
            message(format_args!(
                "stopping; open requests have {} to finish (a second Ctrl-C ends them now)",
                show(longest)
            ));
        };
        let flushed = server::serve(
            listener,
            metrics_listener,
            served,
            shutdown,
            stop_signal(),
            usage_out,
        );
        Ok::<_, Box<dyn Error>>(flushed.await)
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
