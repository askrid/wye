//! The files that a gateway's config is read from. The gateway follows them
//! while it runs, and the commands that print its keys.

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use tokio::sync::watch;

use crate::{
    Gateway, Proxy, Resources,
    cli::{
        Env,
        files::{Found, tilde},
    },
    message,
    startup::{self, key_file_warnings},
};

/// How often the files are looked at. A change counts once a second look
/// finds nothing newer, because half a config can be a valid one that lacks
/// the rest, such as `[auth]`.
const LOOK_EVERY: Duration = Duration::from_secs(1);

/// The config and the files it names.
pub(super) struct ConfigFiles {
    config: File,
    named: Vec<File>,
    /// What every gateway goes through, whatever its config.
    proxy: Option<Arc<Proxy>>,
    /// Their stamps at the last look.
    last: Vec<Option<Stamp>>,
}

/// A file as it was when it was last read; `None` for what couldn't be.
struct File {
    path: PathBuf,
    stamp: Option<Stamp>,
    content: Option<Vec<u8>>,
}

impl File {
    fn read(path: PathBuf) -> Self {
        // The stamp first: a change between the two shows at the next look.
        let stamp = stamp(&path);
        let content = std::fs::read(&path).ok();
        Self {
            path,
            stamp,
            content,
        }
    }
}

impl ConfigFiles {
    /// The config at `path`, which may be missing.
    pub(super) fn new(path: PathBuf, proxy: Option<Arc<Proxy>>) -> Self {
        Self {
            config: File::read(path),
            named: Vec::new(),
            proxy,
            last: Vec::new(),
        }
    }

    /// The config, as `find` reads it, and the gateway it makes.
    pub(super) fn gateway(
        &mut self,
        find: impl FnOnce() -> Result<Found, String>,
    ) -> Result<(Found, Gateway), String> {
        let found = find()?;
        let (config, dir) = (&found.config, found.dir());
        let named = startup::files(config, dir);
        self.named = named.into_iter().map(File::read).collect();
        let resources = found.named(Resources::resolve(config, dir, self.proxy.clone()))?;
        for warning in key_file_warnings(config, dir) {
            message(format_args!("warning: {warning}"));
        }
        let gateway = found.named(Gateway::new(config, resources))?;
        Ok((found, gateway))
    }

    /// Makes a gateway of each change, and puts it in the place of the one in
    /// `gateways`, which listens at `listen`, for as long as that one is
    /// served. A change that no gateway can be made of leaves the old one,
    /// which gets its new keys here too.
    pub(super) fn follow(
        mut self,
        listen: SocketAddr,
        gateways: &watch::Sender<Arc<Gateway>>,
        env: &impl Env,
    ) {
        while !gateways.is_closed() {
            std::thread::sleep(LOOK_EVERY);
            let old = Arc::clone(&gateways.borrow());
            old.renew_keys(SystemTime::now());
            let changed = self.changed();
            if changed.is_empty() {
                continue;
            }
            let shown: Vec<_> = changed.iter().map(|path| tilde(path, env)).collect();
            let shown = shown.join(" and ");
            match self.again(listen) {
                Ok(gateway) => {
                    gateways.send_replace(Arc::new(gateway.after(&old)));
                    message(format_args!("the change to {shown} applies from now on"));
                }
                Err(why) => message(format_args!(
                    "the change to {shown} doesn't apply, and the gateway goes on as before: {why}"
                )),
            }
        }
    }

    /// Looks at the files, and returns those whose content has changed since
    /// they were read, once their stamps are the same at two looks.
    fn changed(&mut self) -> Vec<PathBuf> {
        let files = || std::iter::once(&self.config).chain(&self.named);
        let now: Vec<_> = files().map(|file| stamp(&file.path)).collect();
        let settled = now == self.last;
        self.last = now;
        let mut changed = Vec::new();
        if settled {
            let files = std::iter::once(&mut self.config).chain(&mut self.named);
            for (file, now) in files.zip(&self.last) {
                if file.stamp != *now {
                    let again = File::read(file.path.clone());
                    if again.content != file.content {
                        changed.push(again.path.clone());
                    }
                    *file = again;
                }
            }
        }
        changed
    }

    /// The gateway that the config makes now, for the address `listen`. A
    /// config with another address may lack `[auth]` because that one is only
    /// for this machine, so nothing of it applies here.
    fn again(&mut self, listen: SocketAddr) -> Result<Gateway, String> {
        let path = self.config.path.clone();
        let (found, gateway) = self.gateway(|| Found::at(path))?;
        let now = found.config.server.listen;
        if now != listen {
            return Err(format!(
                "`listen` is {now} now, and the gateway needs a restart to move there"
            ));
        }
        Ok(gateway)
    }
}

/// What differs whenever a file has changed: which file the path leads to,
/// and when its content, owner or permissions last changed.
#[cfg(unix)]
type Stamp = (u64, u64, i64, i64);

#[cfg(unix)]
fn stamp(path: &Path) -> Option<Stamp> {
    use std::os::unix::fs::MetadataExt;
    let file = std::fs::metadata(path).ok()?;
    Some((file.dev(), file.ino(), file.ctime(), file.ctime_nsec()))
}

#[cfg(not(unix))]
type Stamp = (std::time::SystemTime, u64);

#[cfg(not(unix))]
fn stamp(path: &Path) -> Option<Stamp> {
    let file = std::fs::metadata(path).ok()?;
    Some((file.modified().ok()?, file.len()))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use wye_testkit::{TempDir, TestCa};

    use super::*;

    const LISTEN: &str = "127.0.0.1:9930";

    /// The files of a gateway that has just started.
    fn started(path: PathBuf) -> ConfigFiles {
        let mut files = ConfigFiles::new(path.clone(), None);
        files
            .gateway(|| Found::home(&home(&path)))
            .map(|_| ())
            .unwrap();
        // The first look, which has none before it.
        assert!(files.changed().is_empty());
        files
    }

    /// The environment in which `path` is the config in the home directory.
    fn home(path: &Path) -> impl Env + use<> {
        let home = path.parent().unwrap().display().to_string();
        move |name: &str| (name == "WYE_HOME").then(|| home.clone())
    }

    impl ConfigFiles {
        /// What a change comes to at the second look: the files that changed,
        /// and the most connections of the gateway they make, or why there is
        /// none.
        fn after_change(&mut self) -> (Vec<PathBuf>, Result<usize, String>) {
            assert!(self.changed().is_empty(), "it may still be written");
            let changed = self.changed();
            assert!(self.changed().is_empty(), "each change counts once");
            let gateway = self.again(LISTEN.parse().unwrap());
            (changed, gateway.map(|gateway| gateway.max_connections))
        }
    }

    #[test]
    fn a_change_to_any_file_makes_another_gateway() {
        let dir = TempDir::new("follow");
        let (config, ca) = (dir.join("wye.toml"), dir.join("ca.pem"));
        // Without a config, one that appears is a change too.
        let mut files = started(config.clone());
        let text = |requests: usize| {
            format!(
                "[server]\nmax_concurrent_requests = {requests}\n[[upstreams]]\n\
                 provider = \"anthropic\"\nprovider_key = \"caller\"\nca_file = \"ca.pem\"\n"
            )
        };
        std::fs::write(&config, text(1)).unwrap();
        let (changed, why) = files.after_change();
        assert_eq!(changed, [&*config]);
        let why = why.unwrap_err();
        assert!(why.contains("ca.pem"), "not there yet: {why}");

        std::fs::write(&ca, TestCa::generate().ca_pem()).unwrap();
        assert_eq!(files.after_change(), (vec![ca.clone()], Ok(2)));
        std::fs::write(&ca, TestCa::generate().ca_pem()).unwrap();
        std::fs::write(&config, text(3)).unwrap();
        assert_eq!(files.after_change(), (vec![config.clone(), ca], Ok(6)));

        // A file that is written again as it was isn't a change.
        std::fs::write(&config, text(3)).unwrap();
        assert!(files.changed().is_empty() && files.changed().is_empty());

        std::fs::remove_file(&config).unwrap();
        let (changed, why) = files.after_change();
        assert_eq!(changed, [&*config]);
        let why = why.unwrap_err();
        assert!(why.starts_with("cannot read "), "not the defaults: {why}");
        std::fs::write(&config, text(4)).unwrap();
        assert_eq!(files.after_change(), (vec![config], Ok(8)));
    }

    /// The start of a config can be a config.
    #[test]
    fn a_config_is_not_read_while_it_is_written() {
        let dir = TempDir::new("half-written");
        let config = dir.join("wye.toml");
        let mut files = started(config.clone());
        for text in ["", "[server]\n", "[server]\nmax_concurrent_requests = 5\n"] {
            std::fs::write(&config, text).unwrap();
            assert!(files.changed().is_empty(), "{text}");
        }
        assert_eq!(files.changed(), [config]);
    }

    /// The address is the reason why a config without `[auth]` is valid.
    #[test]
    fn a_config_for_another_address_does_not_apply() {
        let dir = TempDir::new("moved");
        let config = dir.join("wye.toml");
        let mut files = started(config.clone());
        std::fs::write(&config, "[server]\nlisten = \"127.0.0.1:9931\"\n").unwrap();
        let (_, why) = files.after_change();
        assert_eq!(
            why.unwrap_err(),
            "`listen` is 127.0.0.1:9931 now, and the gateway needs a restart to move there"
        );
    }
}
