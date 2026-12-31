//! Resolves what the configuration references: secrets from the environment
//! and files from disk. Runs before a config serves.

use std::{
    fmt,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
};

use gateway_core::config::{Config, HeaderText, KeySource, ProviderKey, Secret, Upstream};
use rustls::{
    ServerConfig,
    pki_types::{CertificateDer, pem::PemObject},
};

use http::{HeaderMap, HeaderValue};

use crate::{auth::LiveVerifier, proxy::Proxy};

mod certificate;
mod command;
mod google;
mod issuer_keys;
mod renewable;
mod secret;

pub(crate) use certificate::{Validity, https, validity};
pub(crate) use issuer_keys::{issuer_keys, keys_in};
pub(crate) use renewable::{RETRY, Renewable, Tried};

/// Failures that prevent the gateway from starting.
#[derive(Debug)]
pub enum StartupError {
    /// A secret's environment variable is not set, or not UTF-8.
    MissingEnv(String),
    /// A secret's environment variable is set but blank.
    EmptyEnv(String),
    /// A header value from config, by the setting it comes from, holds
    /// characters no HTTP header allows.
    InvalidHeader(&'static str),
    /// A file the configuration names, by the setting that names it.
    File {
        what: &'static str,
        path: PathBuf,
        reason: String,
    },
    /// A command printed no secret, or Google's metadata server gave none, by
    /// the setting that it's for.
    NoSecret { what: &'static str, reason: String },
    /// The OTLP headers are not `key=value,...`.
    InvalidOtlpHeaders,
    /// The keys that an identity provider publishes could not be read.
    IssuerKeys { issuer: String, reason: String },
    /// TLS could not be set up.
    Tls(String),
    /// `server.max_request_body_bytes` does not fit this platform's `usize`.
    BodyLimitTooLarge,
    /// The resources were not resolved from this configuration.
    UpstreamCount,
    /// One of these, in this section or upstream of the config.
    In {
        place: String,
        error: Box<StartupError>,
    },
}

impl fmt::Display for StartupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingEnv(name) => write!(
                f,
                "environment variable {name} is not set or not valid UTF-8"
            ),
            Self::EmptyEnv(name) => write!(f, "environment variable {name} is empty"),
            Self::InvalidHeader(what) => write!(
                f,
                "{what} contains characters not allowed in an HTTP header \
                 (a line break, for example)"
            ),
            Self::InvalidOtlpHeaders => {
                f.write_str("otlp_headers must hold key=value pairs separated by commas")
            }
            Self::File { what, path, reason } => {
                write!(f, "{what} {}: {reason}", path.display())
            }
            Self::NoSecret { what, reason } => write!(f, "{what}: {reason}"),
            Self::IssuerKeys { issuer, reason } => {
                write!(f, "auth: can't read the keys of {issuer}: {reason}")
            }
            Self::Tls(msg) => write!(f, "TLS setup failed: {msg}"),
            Self::BodyLimitTooLarge => {
                f.write_str("server.max_request_body_bytes exceeds this platform's address space")
            }
            Self::UpstreamCount => {
                f.write_str("one set of upstream resources is needed per configured upstream")
            }
            Self::In { place, error } => write!(f, "{place}: {error}"),
        }
    }
}

impl std::error::Error for StartupError {}

impl StartupError {
    /// With the place in the config that it is about.
    fn within(self, place: impl Into<String>) -> Self {
        Self::In {
            place: place.into(),
            error: Box::new(self),
        }
    }

    /// With the upstream it is about, as validation errors name it.
    pub(crate) fn in_upstream(self, upstream: &Upstream) -> Self {
        self.within(format!("upstreams {:?}", upstream.id))
    }
}

/// What a gateway needs besides its config: the secrets and files that the
/// config references, loaded with it, and the way out of this network.
#[derive(Debug)]
pub struct Resources {
    /// One per upstream, in `Routes::upstreams` order: the Anthropic
    /// route's, then the OpenAI route's.
    pub upstreams: Vec<UpstreamResources>,
    /// Gateway credential checks, when `[auth]` is configured.
    pub verifier: Option<LiveVerifier>,
    /// Extra headers for OTLP export requests, from `telemetry.otlp_headers`.
    pub otlp_headers: Renewable<HeaderMap>,
    /// The proxy that leads to the providers and the collector, if any.
    pub proxy: Option<Arc<Proxy>>,
    /// The gateway's own certificate and key, from `server.cert_file` and
    /// `server.key_file`.
    pub https: Option<Arc<ServerConfig>>,
}

/// What one upstream's configuration references.
#[derive(Debug)]
pub struct UpstreamResources {
    /// The credential Wye presents upstream.
    pub auth: Renewable<UpstreamAuth>,
    /// The headers that the config adds.
    pub headers: HeaderMap<Renewable<HeaderValue>>,
    /// Root certificates trusted in addition to the built-in roots.
    pub extra_roots: Vec<CertificateDer<'static>>,
}

impl UpstreamResources {
    /// No headers and no extra roots.
    pub fn new(auth: UpstreamAuth) -> Self {
        Self {
            auth: auth.into(),
            headers: HeaderMap::default(),
            extra_roots: Vec::new(),
        }
    }
}

impl Resources {
    /// Loads what `config` references. Relative paths resolve against
    /// `config_dir`. `old` is the verifier of the gateway that this one
    /// replaces, if it does.
    pub fn resolve(
        config: &Config,
        config_dir: &Path,
        proxy: Option<Arc<Proxy>>,
        old: Option<&LiveVerifier>,
    ) -> Result<Self, StartupError> {
        let mut upstreams = Vec::with_capacity(config.routes.upstreams().count());
        for upstream in config.routes.upstreams() {
            let located = |e: StartupError| e.in_upstream(upstream);
            let auth = upstream_auth(upstream, config_dir).map_err(located)?;
            let headers = upstream.headers.iter().map(|(name, text)| {
                let value = upstream_header(text, config_dir)
                    .map_err(|e| e.within(format!("headers {name:?}")))?;
                Ok((name.clone(), value))
            });
            let headers = headers.collect::<Result<_, _>>().map_err(located)?;
            let extra_roots = upstream_roots(upstream, config_dir).map_err(located)?;
            upstreams.push(UpstreamResources {
                auth,
                headers,
                extra_roots,
            });
        }
        let otlp = config.telemetry.otlp.as_ref();
        let otlp_headers = match otlp.and_then(|otlp| otlp.headers.as_ref()) {
            Some(source) => otlp_headers(source, config_dir).map_err(|e| e.within("telemetry"))?,
            None => HeaderMap::new().into(),
        };
        let certificate = config.server.certificate.as_ref();
        Ok(Self {
            upstreams,
            verifier: verifier(config, config_dir, proxy.as_ref(), old)?,
            otlp_headers,
            proxy,
            https: certificate
                .map(|certificate| https(certificate, config_dir))
                .transpose()?,
        })
    }

    /// Every upstream's extra roots: the OTLP exporter trusts them too.
    pub(crate) fn all_extra_roots(&self) -> Vec<CertificateDer<'static>> {
        let mut roots: Vec<CertificateDer<'static>> = Vec::new();
        for cert in self.upstreams.iter().flat_map(|u| &u.extra_roots) {
            if !roots.contains(cert) {
                roots.push(cert.clone());
            }
        }
        roots
    }
}

/// The credential verifier for `[auth]`, with the identity providers' keys.
/// Published ones that `old` has aren't read again, so a changed config applies
/// while a provider can't be reached. `wye explain` uses it too, so it needs no
/// secrets.
pub fn verifier(
    config: &Config,
    config_dir: &Path,
    proxy: Option<&Arc<Proxy>>,
    old: Option<&LiveVerifier>,
) -> Result<Option<LiveVerifier>, StartupError> {
    let Some(auth) = &config.auth else {
        return Ok(None);
    };
    let keys = auth
        .identity_providers
        .iter()
        .map(
            |provider| match old.and_then(|old| old.published_by(provider)) {
                Some(keys) => Ok(keys),
                None => issuer_keys(provider, config_dir, proxy).map(Arc::new),
            },
        )
        .collect::<Result<_, _>>()?;
    Ok(Some(LiveVerifier::new(auth, keys)))
}

/// Every secret the configuration names, with the setting that names it:
/// each upstream's provider key and headers, and the OTLP headers.
pub(crate) fn secrets(config: &Config) -> Vec<(&'static str, &Secret)> {
    let mut secrets: Vec<(&'static str, &Secret)> = Vec::new();
    for upstream in config.routes.upstreams() {
        if let ProviderKey::Secret(secret) = &upstream.provider_key {
            secrets.push(("provider_key", secret));
        }
        for text in upstream.headers.values() {
            if let HeaderText::Secret(secret) = text {
                secrets.push(("headers", secret));
            }
        }
    }
    let otlp = config.telemetry.otlp.as_ref();
    let headers = otlp.and_then(|otlp| otlp.headers.as_ref());
    secrets.extend(headers.map(|headers| ("telemetry.otlp_headers", headers)));
    secrets
}

/// The files that only the gateway may read, each with its setting: those
/// that hold a secret, and the certificate's private key.
fn secret_files(config: &Config) -> impl Iterator<Item = (&'static str, &PathBuf)> {
    let certificate = config.server.certificate.as_ref();
    secrets(config)
        .into_iter()
        .filter_map(|(what, secret)| match secret {
            Secret::File(path) => Some((what, path)),
            Secret::Env(_) | Secret::Command { .. } | Secret::GoogleAccount => None,
        })
        .chain(certificate.map(|certificate| ("server.key_file", &certificate.key_file)))
}

/// The files [`Resources::resolve`] reads.
pub(crate) fn files(config: &Config, config_dir: &Path) -> Vec<PathBuf> {
    let certificate = config.server.certificate.as_ref();
    let providers = config.auth.iter().flat_map(|auth| &auth.identity_providers);
    let key_sets = providers.filter_map(|provider| match &provider.keys {
        KeySource::File(path) => Some(path),
        KeySource::Published(_) => None,
    });
    let roots = config.routes.upstreams().filter_map(|u| u.ca_file.as_ref());
    secret_files(config)
        .map(|(_, path)| path)
        .chain(certificate.map(|certificate| &certificate.cert_file))
        .chain(key_sets)
        .chain(roots)
        .map(|path| config_dir.join(path))
        .collect()
}

/// The environment variables [`Resources::resolve`] reads secrets from,
/// sorted. A gateway in the background doesn't get the shell's environment,
/// so `wye start` refuses a config that names any.
pub(crate) fn env_secrets(config: &Config) -> Vec<String> {
    let mut names: Vec<String> = secrets(config)
        .into_iter()
        .filter_map(|(_, secret)| match secret {
            Secret::Env(name) => Some(name.clone()),
            Secret::File(_) | Secret::Command { .. } | Secret::GoogleAccount => None,
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

// One resolver per secret, so `wye check` checks exactly what `serve`
// will do with it.

/// The credential Wye presents to `upstream`: its key, which a file or a
/// command (in `config_dir`) may give, or the caller's own. An error names
/// the setting relative to the upstream.
pub(crate) fn upstream_auth(
    upstream: &Upstream,
    config_dir: &Path,
) -> Result<Renewable<UpstreamAuth>, StartupError> {
    match &upstream.provider_key {
        ProviderKey::Secret(secret) => {
            let auth = if upstream.takes_only_bearer() {
                UpstreamAuth::bearer
            } else {
                UpstreamAuth::key_or_token
            };
            secret::renewable(secret, config_dir, "provider_key", auth)
        }
        ProviderKey::ForwardCaller => Ok(UpstreamAuth::ForwardCaller.into()),
        ProviderKey::None => Ok(UpstreamAuth::None.into()),
    }
}

/// The value of one of an upstream's `headers`. An error doesn't name the
/// header.
pub(crate) fn upstream_header(
    text: &HeaderText,
    config_dir: &Path,
) -> Result<Renewable<HeaderValue>, StartupError> {
    match text {
        HeaderText::Plain(value) => Ok(value.clone().into()),
        HeaderText::Secret(source) => {
            secret::renewable(source, config_dir, "value", |text| secret(text, "value"))
        }
    }
}

/// Extra OTLP export headers.
pub(crate) fn otlp_headers(
    source: &Secret,
    config_dir: &Path,
) -> Result<Renewable<HeaderMap>, StartupError> {
    secret::renewable(source, config_dir, "otlp_headers", |spec| {
        parse_headers(spec).ok_or(StartupError::InvalidOtlpHeaders)
    })
}

/// Whether [`Resources::resolve`] depends on more than files: on a command,
/// which could ask for a password, or on Google's metadata server or an
/// identity provider, which could be out of reach. `wye status` waits for none
/// of them.
pub(crate) fn asks_others(config: &Config) -> bool {
    let mut providers = config.auth.iter().flat_map(|auth| &auth.identity_providers);
    let mut secrets = secrets(config).into_iter();
    secrets.any(|(_, secret)| matches!(secret, Secret::Command { .. } | Secret::GoogleAccount))
        || providers.any(|provider| matches!(provider.keys, KeySource::Published(_)))
}

/// Why the secret file `path` is open to more than its owner, with the
/// command that closes it; `None` when only its owner may read or write it
/// (or it cannot be read, which reading it reports).
pub(crate) fn open_to_others(path: &Path) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path).ok()?.permissions().mode() & 0o777;
        (mode & 0o077 != 0).then(|| {
            let path = path.display();
            format!("{path} is open to group or others (mode {mode:o}): chmod 600 {path}")
        })
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// How messages name the setting of the gateway's own address, and of the one
/// for Prometheus.
pub(crate) const LISTEN: &str = "`listen` under [server]";
pub(crate) const PROMETHEUS_LISTEN: &str = "`prometheus_listen` under [telemetry]";

/// The addresses that a gateway with `config` listens at, each with its
/// setting.
pub(crate) fn addresses(config: &Config) -> impl Iterator<Item = (SocketAddr, &'static str)> {
    let prometheus = config.telemetry.prometheus_listen;
    std::iter::once((config.server.listen, LISTEN))
        .chain(prometheus.map(|address| (address, PROMETHEUS_LISTEN)))
}

/// Why the gateway can't listen on `address`, which may be an IP alone, and
/// which `setting` names.
pub(crate) fn cannot_listen(
    address: impl fmt::Display,
    setting: &str,
    e: &std::io::Error,
) -> String {
    let why = match e.kind() {
        std::io::ErrorKind::AddrInUse => format!(
            "the port is in use. `wye status` shows whether another wye has it. If not, set \
             another port with {setting} in the config"
        ),
        _ => e.to_string(),
    };
    format!("cannot listen on {address}: {why}")
}

/// Each secret file (relative to `config_dir`) that group or others may
/// open, and the command that closes it: `serve` warns of each, and `wye
/// check` fails on it.
pub(crate) fn key_file_warnings(config: &Config, config_dir: &Path) -> Vec<String> {
    secret_files(config)
        .filter_map(|(what, path)| {
            let why = open_to_others(&config_dir.join(path))?;
            Some(format!("{what} {why}"))
        })
        .collect()
}

/// The root certificates `upstream` trusts besides the built-in ones.
pub(crate) fn upstream_roots(
    upstream: &Upstream,
    config_dir: &Path,
) -> Result<Vec<CertificateDer<'static>>, StartupError> {
    match &upstream.ca_file {
        Some(path) => load_certificates("ca_file", &config_dir.join(path)),
        None => Ok(Vec::new()),
    }
}

/// The certificates in the file at `path`, which the setting `what` names.
fn load_certificates(
    what: &'static str,
    path: &Path,
) -> Result<Vec<CertificateDer<'static>>, StartupError> {
    let error = file_error(what, path);
    let certs = CertificateDer::pem_file_iter(path)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .map_err(|e| error(e.to_string()))?;
    if certs.is_empty() {
        return Err(error("no PEM certificates found".into()));
    }
    Ok(certs)
}

fn file_error(what: &'static str, path: &Path) -> impl Fn(String) -> StartupError {
    move |reason| StartupError::File {
        what,
        path: path.to_owned(),
        reason,
    }
}

/// What every JSON Web Token begins with: `{"` in base64.
const JWT: &str = "eyJ";

/// Credential Wye presents upstream.
#[derive(Clone)]
pub enum UpstreamAuth {
    /// Replace the caller's credential headers with this `x-api-key` value.
    ApiKey(HeaderValue),
    /// Replace the caller's credential headers with this `Authorization`
    /// value, `Bearer` and the key.
    Bearer(HeaderValue),
    /// Forward the caller's credential headers unchanged.
    ForwardCaller,
    /// Remove the caller's credential headers and send none.
    None,
}

impl UpstreamAuth {
    /// `key` sent as `x-api-key`; `Err` if no header may carry it.
    pub fn api_key(key: &str) -> Result<Self, StartupError> {
        Ok(Self::ApiKey(secret(key, "provider_key")?))
    }

    /// `key` sent as `Authorization: Bearer`; `Err` if no header may carry it.
    pub fn bearer(key: &str) -> Result<Self, StartupError> {
        let value = format!("Bearer {key}");
        Ok(Self::Bearer(secret(&value, "provider_key")?))
    }

    /// `key` where most services with Anthropic's API look for it: an access
    /// token in `Authorization`, and anything else in `x-api-key`. The tokens
    /// are Anthropic's own, which last for an hour or so, and those of an
    /// identity provider, such as Microsoft's for Foundry.
    fn key_or_token(key: &str) -> Result<Self, StartupError> {
        let is_token = key.starts_with("sk-ant-oat") || key.starts_with(JWT);
        if is_token {
            Self::bearer(key)
        } else {
            Self::api_key(key)
        }
    }
}

/// A header's `value` that no output shows. `what` names its setting in an
/// error.
fn secret(value: &str, what: &'static str) -> Result<HeaderValue, StartupError> {
    let mut value = HeaderValue::from_str(value).map_err(|_| StartupError::InvalidHeader(what))?;
    value.set_sensitive(true);
    Ok(value)
}

impl fmt::Debug for UpstreamAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ApiKey(_) => f.write_str("ApiKey(<redacted>)"),
            Self::Bearer(_) => f.write_str("Bearer(<redacted>)"),
            Self::ForwardCaller => f.write_str("ForwardCaller"),
            Self::None => f.write_str("None"),
        }
    }
}

/// Parses `key1=value1,key2=value2` (the `OTEL_EXPORTER_OTLP_HEADERS` format,
/// where a space in a value is `%20`) into headers whose values are marked
/// sensitive.
fn parse_headers(spec: &str) -> Option<HeaderMap> {
    let mut headers = HeaderMap::new();
    for pair in spec.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (name, value) = pair.split_once('=')?;
        let name = http::HeaderName::from_bytes(name.trim().as_bytes()).ok()?;
        let mut value = HeaderValue::from_bytes(&percent_decoded(value.trim())).ok()?;
        value.set_sensitive(true);
        headers.append(name, value);
    }
    Some(headers)
}

/// `text` with every `%` and two hex digits replaced by the byte they name.
pub(crate) fn percent_decoded(text: &str) -> Vec<u8> {
    let mut parts = text.split('%');
    let mut out = parts.next().unwrap_or_default().as_bytes().to_vec();
    for part in parts {
        let rest = match part.split_at_checked(2) {
            Some((hex, rest)) if hex.bytes().all(|b| b.is_ascii_hexdigit()) => {
                out.extend(u8::from_str_radix(hex, 16));
                rest
            }
            _ => {
                out.push(b'%');
                part
            }
        };
        out.extend_from_slice(rest.as_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_parse_and_are_sensitive() {
        let headers = parse_headers("api-key=secret, x-team = research").unwrap();
        assert_eq!(headers["api-key"], "secret");
        assert!(headers["api-key"].is_sensitive());
        assert_eq!(headers["x-team"], "research");
        // As vendors publish it, and a key that only looks like it.
        let headers = parse_headers("Authorization=Basic%20YTpi%3D%3d,k=5%,l=%+1%zz%é").unwrap();
        assert_eq!(headers["authorization"], "Basic YTpi==");
        assert_eq!(headers["k"], "5%");
        assert_eq!(headers["l"], "%+1%zz%é".as_bytes());
        assert!(parse_headers("two-lines=a%0Ab").is_none());
        assert!(parse_headers("no-equals-sign").is_none());
        assert!(parse_headers("").unwrap().is_empty());
    }

    #[test]
    fn an_error_names_the_upstream_it_is_about() {
        let config = |upstream: &str| {
            Config::from_toml_str(&format!(
                "[[upstreams]]\nprovider = \"anthropic\"\n{upstream}"
            ))
            .unwrap()
        };
        let error = |upstream: &str| {
            let dir = Path::new("/nonexistent-wye-dir");
            Resources::resolve(&config(upstream), dir, None, None)
                .unwrap_err()
                .to_string()
        };
        let file = error("provider_key = { file = \"missing.key\" }");
        let missing = "upstreams \"anthropic\": provider_key /nonexistent-wye-dir/missing.key: ";
        assert!(file.starts_with(missing), "{file}");
        assert_eq!(
            error("id = \"b\"\nprovider_key = { env = \"WYE_SURELY_UNSET\" }"),
            "upstreams \"b\": environment variable WYE_SURELY_UNSET is not set or not valid UTF-8"
        );
        assert_eq!(
            error("headers = { x-a = { env = \"WYE_SURELY_UNSET\" } }"),
            "upstreams \"anthropic\": headers \"x-a\": environment variable WYE_SURELY_UNSET is \
             not set or not valid UTF-8"
        );
        // Its certificates are read here and used only by the connections.
        let config = config("id = \"b\"\nprovider_key = \"caller\"");
        let mut resources = Resources::resolve(&config, Path::new(""), None, None).unwrap();
        resources.upstreams[0].extra_roots = vec![vec![0].into()];
        let ca = crate::Gateway::new(&config, resources).err().unwrap();
        assert!(
            ca.to_string()
                .starts_with("upstreams \"b\": TLS setup failed: invalid CA certificate: "),
            "{ca}"
        );
    }

    /// Every secret takes either source; a file is read relative to the
    /// config and trimmed, as a provider key's is.
    #[test]
    fn the_otlp_headers_come_from_a_file_too() {
        let dir = wye_testkit::TempDir::new("secret-files");
        let config = Config::from_toml_str(
            "[[upstreams]]\nprovider = \"anthropic\"\nprovider_key = \"caller\"\n\
             [telemetry]\notlp_endpoint = \"http://127.0.0.1:4318\"\n\
             otlp_headers = { file = \"otlp.headers\" }\n",
        )
        .unwrap();
        std::fs::write(dir.join("otlp.headers"), "api-key=secret\n").unwrap();
        let resources = Resources::resolve(&config, &dir, None, None).unwrap();
        assert_eq!(resources.otlp_headers.get()["api-key"], "secret");

        std::fs::remove_file(dir.join("otlp.headers")).unwrap();
        let missing = Resources::resolve(&config, &dir, None, None)
            .unwrap_err()
            .to_string();
        assert!(
            missing.starts_with(&format!(
                "telemetry: otlp_headers {}: ",
                dir.join("otlp.headers").display()
            )),
            "{missing}"
        );
    }

    #[test]
    fn a_headers_value_is_hidden() {
        let dir = wye_testkit::TempDir::new("header-values");
        std::fs::write(dir.join("token"), "SECRET\n").unwrap();
        let config = Config::from_toml_str(
            "[[upstreams]]\nprovider = \"anthropic\"\n\
             headers = { x-a = \"SECRET\", x-b = { file = \"token\" } }\n",
        )
        .unwrap();
        let resources = Resources::resolve(&config, &dir, None, None).unwrap();
        let headers = &resources.upstreams[0].headers;
        for name in ["x-a", "x-b"] {
            assert_eq!(headers[name].get(), "SECRET");
        }
        assert!(!format!("{headers:?}").contains("SECRET"));
    }

    /// Which header a provider reads depends on it, and on the kind of key.
    #[test]
    fn a_key_goes_in_the_header_that_its_provider_reads() {
        let dir = wye_testkit::TempDir::new("key-headers");
        let foundry = "provider = \"anthropic\"\n\
                       base_url = \"https://r.services.ai.azure.com/anthropic\"";
        let anthropics_in_googles = "provider = \"anthropic\"\n\
             base_url = \"https://claude.googleapis.com/v1/projects/p/locations/global/\
             workspaces/wrkspc_1/invoke\"";
        for (entry, key, bearer) in [
            ("provider = \"anthropic\"", "sk-ant-api03-x", false),
            ("provider = \"anthropic\"", "sk-ant-oat01-x", true),
            (foundry, "0123456789abcdef", false),
            (foundry, "eyJ0eXAiOiJKV1QiLCJhbGciOi", true),
            (anthropics_in_googles, "ya29.x", true),
            (
                "provider = \"bedrock\"\nbase_url = \"https://b.example\"",
                "bedrock-api-key-x",
                false,
            ),
            (
                "provider = \"claude-platform-aws\"\nbase_url = \"https://c.example\"\n\
                 workspace_id = \"wrkspc_1\"",
                "aws-external-anthropic-api-key-x",
                true,
            ),
            (
                "provider = \"vertex\"\nbase_url = \"https://v.example/projects/p/locations/l\"",
                "ya29.x",
                true,
            ),
            ("provider = \"openai\"", "sk-proj-x", true),
        ] {
            std::fs::write(dir.join("key"), key).unwrap();
            let config = Config::from_toml_str(&format!(
                "[[upstreams]]\n{entry}\nprovider_key = {{ file = \"key\" }}\n"
            ))
            .unwrap();
            let upstream = config.routes.upstreams().next().unwrap();
            let sent = match upstream_auth(upstream, &dir).unwrap().get() {
                UpstreamAuth::ApiKey(key) => (key, false),
                UpstreamAuth::Bearer(key) => (key, true),
                other => panic!("{other:?}"),
            };
            let value = if bearer {
                format!("Bearer {key}")
            } else {
                key.to_owned()
            };
            assert_eq!(sent, (value.parse().unwrap(), bearer), "{entry}, {key}");
        }
    }

    #[test]
    fn api_key_debug_is_redacted() {
        let auth = UpstreamAuth::api_key("sk-secret").unwrap();
        assert_eq!(format!("{auth:?}"), "ApiKey(<redacted>)");
        let auth = UpstreamAuth::bearer("sk-secret").unwrap();
        assert_eq!(format!("{auth:?}"), "Bearer(<redacted>)");
    }
}
