//! The upstreams a route sends requests to: their providers, base URLs,
//! provider keys, and shares of the route's sessions.

use super::*;

/// One `[[upstreams]]` entry: where a route's requests go and how they
/// authenticate there.
#[derive(Debug, Clone)]
pub struct Upstream {
    /// Names the upstream in usage records, telemetry, prices, and `wye
    /// explain`: as written, else its provider's name ([`Provider::as_str`]).
    pub id: Box<str>,
    /// Share of affinity keys, relative to the route's other upstreams that
    /// are not standby; 1, and unused, for a standby.
    pub weight: u32,
    /// Takes requests only when failover has moved past every upstream of
    /// the route that is not standby, in config order.
    pub standby: bool,
    /// Who operates the endpoint, which decides its authentication and route.
    pub provider: Provider,
    /// The models it serves, as requests name them once an alias is resolved;
    /// `None` for those that no other upstream lists ([`Route::rank`]).
    pub models: Option<Box<[ModelPattern]>>,
    /// What goes in front of a model's name there: as written, else
    /// `anthropic.` on Bedrock.
    pub model_prefix: Option<ModelPrefix>,
    /// The `anthropic-workspace-id` sent with every request, which decides
    /// who pays; always set for [`Provider::ClaudePlatformAws`].
    pub workspace_id: Option<Box<str>>,
    /// `https`, or `http` to a loopback host.
    pub scheme: Scheme,
    /// The API's host and port.
    pub authority: Authority,
    /// What every path of the API begins with, its version included and
    /// without a trailing slash: `/v1`, `/api/v1`, `/v1beta/openai`.
    pub path_prefix: String,
    /// What authenticates requests to the provider.
    pub provider_key: ProviderKey,
    /// PEM file of extra root certificates trusted for the upstream, in
    /// addition to the built-in roots. Relative paths are relative to the
    /// config file.
    pub ca_file: Option<PathBuf>,
    /// For TCP and the TLS handshake together.
    pub connect_timeout: Duration,
    /// From the request sent to the response headers: a non-streaming
    /// generation sends none until it finishes.
    pub response_header_timeout: Duration,
    /// The longest wait for the next bytes of a response body; longer than
    /// the provider's SSE ping interval.
    pub stream_idle_timeout: Duration,
    /// Protocols offered to a TLS upstream.
    pub http_version: UpstreamHttpVersion,
}

/// Who serves an upstream, which decides how Wye authenticates to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    /// Anthropic's API: the key goes in `x-api-key`.
    Anthropic,
    /// Claude Platform on AWS: Anthropic's API, operated by Anthropic in
    /// AWS; the key goes in `Authorization: Bearer`, and every request names
    /// the workspace (`anthropic-workspace-id`).
    ClaudePlatformAws,
    /// Amazon Bedrock's Anthropic Messages endpoint: the Bedrock API key goes
    /// in `x-api-key`, and models have names of its own ([`ModelPrefix`]).
    Bedrock,
    /// OpenAI's API: the key goes in `Authorization: Bearer`.
    OpenAi,
}

impl Provider {
    pub(crate) const ALL: [Self; 4] = [
        Self::Anthropic,
        Self::ClaudePlatformAws,
        Self::Bedrock,
        Self::OpenAi,
    ];

    /// The provider `name` is in config.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.as_str() == name)
    }

    /// The route whose API the provider speaks.
    pub fn route(self) -> RouteId {
        match self {
            Self::Anthropic | Self::ClaudePlatformAws | Self::Bedrock => RouteId::Anthropic,
            Self::OpenAi => RouteId::OpenAi,
        }
    }

    /// The provider that a request refused before an upstream was chosen is
    /// recorded under: the first that speaks `route`'s API.
    pub fn of_route(route: RouteId) -> Self {
        match route {
            RouteId::Anthropic => Self::Anthropic,
            RouteId::OpenAi => Self::OpenAi,
        }
    }

    /// Its name in config, and the id of an upstream written without one.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::ClaudePlatformAws => "claude-platform-aws",
            Self::Bedrock => "bedrock",
            Self::OpenAi => "openai",
        }
    }

    /// The `base_url` of an upstream written without one, as the provider's
    /// SDK has it; `None` where the URL names a region, so config must.
    pub(crate) fn default_base_url(self) -> Option<&'static str> {
        match self {
            Self::Anthropic => Some("https://api.anthropic.com"),
            Self::OpenAi => Some("https://api.openai.com/v1"),
            Self::Bedrock | Self::ClaudePlatformAws => None,
        }
    }

    /// The variable that the provider's SDK reads its key from, if `host` is
    /// the provider's own address rather than another service with its API.
    pub(crate) fn own_key(self, host: &Authority) -> Option<&'static str> {
        let own: Uri = self.default_base_url()?.parse().ok()?;
        if own.authority() != Some(host) {
            return None;
        }
        match self {
            Self::Anthropic => Some("ANTHROPIC_API_KEY"),
            Self::OpenAi => Some("OPENAI_API_KEY"),
            Self::Bedrock | Self::ClaudePlatformAws => None,
        }
    }

    /// The OpenTelemetry `gen_ai.provider.name`: Claude Platform on AWS is
    /// Anthropic's own API, so it reads `anthropic`.
    pub fn otel_name(self) -> &'static str {
        match self {
            Self::Anthropic | Self::ClaudePlatformAws => "anthropic",
            Self::Bedrock => "aws.bedrock",
            Self::OpenAi => "openai",
        }
    }

    /// Whether the provider key goes as `Authorization: Bearer` rather than
    /// `x-api-key`.
    pub fn bearer_key(self) -> bool {
        matches!(self, Self::OpenAi | Self::ClaudePlatformAws)
    }

    /// How the key is sent, for diagnostics.
    pub fn key_header(self) -> &'static str {
        if self.bearer_key() {
            "Authorization: Bearer"
        } else {
            "x-api-key"
        }
    }

    /// The `model_prefix` of an upstream written without one.
    pub(crate) fn default_model_prefix(self) -> Option<&'static str> {
        match self {
            Self::Bedrock => Some("anthropic."),
            Self::Anthropic | Self::ClaudePlatformAws | Self::OpenAi => None,
        }
    }
}

/// What an upstream puts in front of a model's name, for a provider that has
/// the model under a longer one: `anthropic.`, `us.anthropic.`, `openai/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelPrefix {
    text: Box<str>,
    /// Bedrock: only `claude-…` gets it. Any other name is one of Bedrock's
    /// own already, such as `global.anthropic.claude-opus-5-6` or an
    /// inference profile's ARN.
    claude_only: bool,
}

impl ModelPrefix {
    pub(crate) fn new(text: &str, provider: Provider) -> Self {
        Self {
            text: text.into(),
            claude_only: provider == Provider::Bedrock,
        }
    }

    /// The prefix if `model` needs it, which a name that begins with it does
    /// not.
    pub fn needed_by(&self, model: &str) -> Option<&str> {
        let bare =
            !model.starts_with(&*self.text) && (!self.claude_only || model.starts_with("claude-"));
        bare.then_some(&*self.text)
    }
}

impl fmt::Display for ModelPrefix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// Protocols Wye offers a TLS upstream through ALPN.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpstreamHttpVersion {
    /// HTTP/2 when the upstream offers it, else HTTP/1.1 (the default).
    Auto,
    /// HTTP/1.1 only: no HTTP/2 flow control on uploads, one connection
    /// per concurrent request.
    Http1,
}

/// The key a request gets at an upstream: a configured secret, or whatever
/// login or key the caller sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderKey {
    /// Read with the config, from the environment or a file.
    Secret(Secret),
    /// The caller's own login or key, unchanged (without `[auth]` only).
    ForwardCaller,
    /// No key, for a provider on this machine; the caller's credential does
    /// not go there either.
    None,
}

/// Where the key comes from: `$NAME`, a file, or the caller.
impl fmt::Display for ProviderKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Secret(secret) => secret.fmt(f),
            Self::ForwardCaller => f.write_str("the caller's own"),
            Self::None => f.write_str("none"),
        }
    }
}

impl Upstream {
    /// Where the API's paths begin, its version included, as reports show
    /// it: `https://api.anthropic.com/v1`.
    pub fn api_url(&self) -> String {
        format!("{}://{}{}", self.scheme, self.authority, self.path_prefix)
    }
}
