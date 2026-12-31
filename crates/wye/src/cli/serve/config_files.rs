//! The files that a gateway's config is read from. The gateway follows them
//! while it runs, and the commands and identity providers that it gets keys
//! from.

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use tokio::sync::watch;

use crate::{
    Gateway, Proxy, Resources,
    auth::LiveVerifier,
    cli::{
        Env,
        files::{Found, tilde},
    },
    message,
    startup::{self, RETRY, addresses, key_file_warnings},
};

/// How often the files are looked at. A change counts once a second look
/// finds nothing newer, because half a config can be a valid one that lacks
/// the rest, such as `[auth]`.
const LOOK_EVERY: Duration = Duration::from_secs(1);

/// An address that the gateway listens at, and the setting that names it.
type Listens = (SocketAddr, &'static str);

/// The config and the files it names.
pub(super) struct ConfigFiles {
    config: File,
    named: Vec<File>,
    /// What every gateway goes through, whatever its config.
    proxy: Option<Arc<Proxy>>,
    /// Their stamps at the last look.
    last: Vec<Option<Stamp>>,
    /// The change that no gateway could be made of.
    waiting: Option<Waiting>,
}

/// A change that doesn't apply yet.
struct Waiting {
    files: Vec<PathBuf>,
    /// When it's tried again. The reason may not be in a file, such as an
    /// identity provider that doesn't answer.
    again: Instant,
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
            waiting: None,
        }
    }

    /// The config, as `find` reads it, and the gateway it makes, in the place
    /// of the one whose verifier is `old`, if there is one.
    pub(super) fn gateway(
        &mut self,
        find: impl FnOnce() -> Result<Found, String>,
        old: Option<&LiveVerifier>,
    ) -> Result<(Found, Gateway), String> {
        let found = find()?;
        let (config, dir) = (&found.config, found.dir());
        let named = startup::files(config, dir);
        self.named = named.into_iter().map(File::read).collect();
        let resources = Resources::resolve(config, dir, self.proxy.clone(), old);
        let gateway = found.named(Gateway::new(config, found.named(resources)?))?;
        for warning in key_file_warnings(config, dir) {
            message(format_args!("warning: {warning}"));
        }
        Ok((found, gateway))
    }

    /// Makes a gateway of each change, and puts it in the place of the one in
    /// `gateways`, which listens at `listens`, for as long as that one is
    /// served. A change that no gateway can be made of leaves the old one,
    /// which gets its new keys here too.
    pub(super) fn follow(
        mut self,
        listens: &[Listens],
        gateways: &watch::Sender<Arc<Gateway>>,
        env: &impl Env,
    ) {
        while !gateways.is_closed() {
            std::thread::sleep(LOOK_EVERY);
            let old = Arc::clone(&gateways.borrow());
            old.renew_keys(SystemTime::now());
            let next = self.next(Instant::now(), listens, old.verifier.as_ref());
            let Some((files, gateway)) = next else {
                continue;
            };
            let shown: Vec<_> = files.iter().map(|path| tilde(path, env)).collect();
            let shown = shown.join(" and ");
            match gateway {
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

    /// The files that have changed, and the gateway they make at `now`, or why
    /// they make none. That is tried again later, and only the first try says
    /// why.
    fn next(
        &mut self,
        now: Instant,
        listens: &[Listens],
        old: Option<&LiveVerifier>,
    ) -> Option<(Vec<PathBuf>, Result<Gateway, String>)> {
        let mut files = self.changed();
        let news = !files.is_empty();
        let waiting = self.waiting.take_if(|waiting| news || waiting.again <= now);
        if !news && waiting.is_none() {
            return None;
        }
        for file in waiting.into_iter().flat_map(|waiting| waiting.files) {
            if !files.contains(&file) {
                files.push(file);
            }
        }
        let gateway = self.again(listens, old);
        if gateway.is_err() {
            self.waiting = Some(Waiting {
                files: files.clone(),
                again: now + RETRY,
            });
        }
        (news || gateway.is_ok()).then_some((files, gateway))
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

    /// The gateway that the config makes now, for the addresses `listens`. A
    /// config with another address may lack `[auth]` because that one is only
    /// for this machine, so nothing of it applies here.
    fn again(
        &mut self,
        listens: &[Listens],
        old: Option<&LiveVerifier>,
    ) -> Result<Gateway, String> {
        let path = self.config.path.clone();
        let find = || {
            let found = Found::at(path)?;
            let now: Vec<_> = addresses(&found.config).collect();
            if let Some((address, setting)) = now.iter().find(|at| !listens.contains(at)) {
                return Err(format!(
                    "{setting} is {address} now, and the gateway needs a restart to listen there"
                ));
            }
            if let Some((address, setting)) = listens.iter().find(|at| !now.contains(at)) {
                return Err(format!(
                    "{setting} is gone, and the gateway needs a restart to leave {address}"
                ));
            }
            Ok(found)
        };
        self.gateway(find, old).map(|(_, gateway)| gateway)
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

    use gateway_core::config::DEFAULT_LISTEN;
    use wye_testkit::{
        TempDir, TestCa,
        jwt::{IdpKey, Publisher, jwks},
    };

    use super::*;

    /// Where a gateway without a config listens.
    const HERE: &[Listens] = &[(DEFAULT_LISTEN, startup::LISTEN)];

    /// The files of a gateway that has just started.
    fn started(path: PathBuf) -> ConfigFiles {
        let mut files = ConfigFiles::new(path.clone(), None);
        files
            .gateway(|| Found::home(&home(&path)), None)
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
            let mut look = || self.next(Instant::now(), HERE, None);
            assert!(look().is_none(), "it may still be written");
            let (changed, gateway) = look().unwrap();
            assert!(look().is_none(), "each change counts once");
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

        // Now the change before this one applies too.
        std::fs::write(&ca, TestCa::generate().ca_pem()).unwrap();
        let both = vec![ca.clone(), config.clone()];
        assert_eq!(files.after_change(), (both, Ok(2)));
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

    /// A config that lets in who has a token of `publisher`, with more
    /// `lines`.
    fn trusting(publisher: &Publisher, lines: &str) -> String {
        format!(
            "[[upstreams]]\nprovider = \"anthropic\"\nprovider_key = {{ command = \"echo sk\" }}\n\
             [[auth.identity_providers]]\nissuer = \"{}\"\naudience = \"wye\"\n{lines}",
            publisher.issuer
        )
    }

    /// What a change needs may come later, and not as a file.
    #[test]
    fn a_change_is_tried_again_until_it_applies() {
        let publisher = Publisher::of(jwks(&[(&IdpKey::rs256(), "a")]));
        publisher.publish(None);
        let dir = TempDir::new("tried-again");
        let config = dir.join("wye.toml");
        let mut files = started(config.clone());
        std::fs::write(&config, trusting(&publisher, "")).unwrap();
        let start = Instant::now();
        let mut next = |seconds| {
            let now = start + Duration::from_secs(seconds);
            files.next(now, HERE, None)
        };
        assert!(next(0).is_none(), "it may still be written");
        let (changed, gateway) = next(1).unwrap();
        assert_eq!(changed, [&*config]);
        let why = gateway.err().unwrap();
        assert!(why.contains("/keys answered 503"), "{why}");

        assert!(next(60).is_none() && publisher.reads() == 1, "not yet");
        assert!(next(61).is_none(), "it still fails, which was said");
        assert_eq!(publisher.reads(), 2);
        publisher.publish(Some(jwks(&[(&IdpKey::rs256(), "a")])));
        assert!(next(120).is_none(), "a minute after the last try");
        let (changed, gateway) = next(121).unwrap();
        assert!(gateway.is_ok() && changed == [config]);
        assert!(next(999).is_none(), "it applies");
    }

    /// Whether `gateway` knows an identity provider's key by the id `kid`.
    fn knows(gateway: &Gateway, kid: &str) -> bool {
        let verifier = gateway.verifier.as_ref().unwrap().current();
        format!("{verifier:?}").contains(&format!("{kid:?}"))
    }

    /// A token may have to go at once, whether or not the sign-in works.
    #[test]
    fn a_change_applies_while_an_identity_provider_is_down() {
        let publisher = Publisher::of(jwks(&[(&IdpKey::rs256(), "a")]));
        let dir = TempDir::new("provider-down");
        let config = dir.join("wye.toml");
        std::fs::write(&config, trusting(&publisher, "")).unwrap();
        let mut files = ConfigFiles::new(config.clone(), None);
        let (_, old) = files.gateway(|| Found::at(config.clone()), None).unwrap();
        publisher.publish(Some(jwks(&[(&IdpKey::rs256(), "b")])));
        assert!(knows(&old, "a") && !knows(&old, "b"));
        old.renew_keys(SystemTime::now() + Duration::from_secs(300));
        publisher.publish(None);

        let mut after = |lines: &str| {
            std::fs::write(&config, trusting(&publisher, lines)).unwrap();
            files.again(HERE, old.verifier.as_ref())
        };
        let gateway = after("subject_claim = \"email\"\n").unwrap();
        assert!(knows(&gateway, "b") && publisher.reads() == 2);
        // The old gateway hasn't the keys for another algorithm.
        let why = after("algorithm = \"ES256\"\n").err().unwrap();
        assert!(why.contains("/keys answered 503"), "{why}");
    }

    /// The old gateway has older keys than the file.
    #[test]
    fn keys_in_a_file_are_read_for_each_gateway() {
        let publisher = Publisher::of(String::new());
        let dir = TempDir::new("key-file");
        let save = |kid| {
            let keys = jwks(&[(&IdpKey::rs256(), kid)]);
            std::fs::write(dir.join("idp.jwks"), keys).unwrap();
        };
        let config = dir.join("wye.toml");
        std::fs::write(&config, trusting(&publisher, "jwks_file = \"idp.jwks\"\n")).unwrap();
        save("a");
        let mut files = ConfigFiles::new(config.clone(), None);
        let (_, old) = files.gateway(|| Found::at(config), None).unwrap();
        save("b");
        let gateway = files.again(HERE, old.verifier.as_ref());
        assert!(knows(&old, "a") && knows(&gateway.unwrap(), "b"));
        assert_eq!(publisher.reads(), 0, "nobody is asked for them");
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
            "`listen` under [server] is 127.0.0.1:9931 now, and the gateway needs a restart to \
             listen there"
        );
    }

    /// Prometheus' address is opened and closed only by a restart too.
    #[test]
    fn a_new_address_for_prometheus_needs_a_restart() {
        let dir = TempDir::new("prometheus-moved");
        let config = dir.join("wye.toml");
        let mut files = started(config.clone());
        let at = |port: u16| (([127, 0, 0, 1], port).into(), startup::PROMETHEUS_LISTEN);
        let mut now = |port: Option<u16>, listens: &[Listens]| {
            let telemetry = port.map_or(String::new(), |port| {
                format!("[telemetry]\nprometheus_listen = \"127.0.0.1:{port}\"\n")
            });
            std::fs::write(&config, telemetry).unwrap();
            files.again(listens, None).map(|_| ())
        };
        let with_prometheus = [HERE[0], at(9931)];
        assert_eq!(now(Some(9931), &with_prometheus), Ok(()));
        assert_eq!(now(None, HERE), Ok(()));
        let moved = "`prometheus_listen` under [telemetry] is 127.0.0.1:9932 now, and the \
                     gateway needs a restart to listen there";
        for listens in [HERE, &with_prometheus] {
            assert_eq!(now(Some(9932), listens).unwrap_err(), moved);
        }
        assert_eq!(
            now(None, &with_prometheus).unwrap_err(),
            "`prometheus_listen` under [telemetry] is gone, and the gateway needs a restart to \
             leave 127.0.0.1:9931"
        );
    }
}
