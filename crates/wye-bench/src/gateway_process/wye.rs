//! How a Wye under test is started: its config for each [`Variant`], the
//! gateway token the authenticated variants present, and the keys in its
//! environment.

use std::path::Path;

use gateway_core::token;

use super::{
    Gateway, Variant,
    launch::{Launch, Setup},
};
use crate::client::Target;

/// Provider key variable for the variants whose upstream holds a key.
const BENCH_PROVIDER_KEY_ENV: &str = "WYE_BENCH_PROVIDER_KEY";
/// [`Variant::Refused`]'s first upstream rejects one request in this many.
const REFUSE_EVERY: u64 = 4;

/// The gateway token of the variants that have `[auth]`.
const TOKEN: &str = "wye_bench";

impl Variant {
    /// Whether callers need [`TOKEN`].
    fn auth(self) -> bool {
        matches!(self, Self::Auth | Self::Models)
    }

    /// Whether the upstream holds a provider key instead of forwarding the
    /// caller's credential: `[auth]` excludes passthrough, and the other
    /// providers' routes and failover take a key.
    fn provider_key(self) -> bool {
        !matches!(self, Self::Plain | Self::Otlp)
    }
}

impl Launch {
    pub(super) async fn wye(program: &str, variant: Variant, setup: &Setup<'_>) -> Self {
        // The refusing first upstream, spawned for this process only.
        let refusing = match variant {
            Variant::Refused => Some(format!(
                "http://{}",
                crate::mock::spawn_refusing(REFUSE_EVERY).await
            )),
            _ => None,
        };
        let mut env = Vec::new();
        if variant.provider_key() {
            // The mock ignores the key.
            env.push((BENCH_PROVIDER_KEY_ENV, "sk-bench-provider".to_owned()));
        }
        let config = wye_config(
            setup.port,
            setup.upstream,
            setup.ca_file.as_deref(),
            variant,
            refusing.as_deref(),
        );
        Self {
            program: program.into(),
            args: vec![
                "serve".into(),
                "--config".into(),
                setup.config(Gateway::Wye(program, variant), "toml", config),
                "--usage-log".into(),
                "-".into(),
            ],
            env,
            health: "/healthz",
            target: match variant {
                Variant::Openai => Target::plain(setup.addr).with_responses(),
                _ if variant.auth() => Target::gateway(
                    setup.addr,
                    "",
                    vec![("authorization", format!("Bearer {TOKEN}"))],
                ),
                _ => Target::plain(setup.addr),
            },
        }
    }
}

/// Wye's config for `variant` in front of `upstream_base_url`; `refusing` is
/// the first upstream of [`Variant::Refused`].
fn wye_config(
    port: u16,
    upstream_base_url: &str,
    ca_file: Option<&Path>,
    variant: Variant,
    refusing: Option<&str>,
) -> String {
    let credential = if variant.provider_key() {
        format!("provider_key = {{ env = \"{BENCH_PROVIDER_KEY_ENV}\" }}")
    } else {
        "provider_key = \"caller\"".to_owned()
    };
    let upstream = match variant {
        Variant::Openai => "[[upstreams]]\nprovider = \"openai\"\nid = \"openai\"".to_owned(),
        // A prefix that no request needs: Bedrock's own would change each
        // model, which takes three allocations more than in the last release's
        // runs, whose requests name a model that stays as it is.
        Variant::Bedrock => "[[upstreams]]\nid = \"bedrock\"\nprovider = \"bedrock\"\n\
                             model_prefix = \"claude\""
            .to_owned(),
        // Two upstreams (both the mock, unless refusing), which fail over:
        // every request body is kept for resending.
        Variant::Failover | Variant::Refused => {
            let (first, standby) = match refusing {
                Some(url) => (url, "\nstandby = true"),
                None => (upstream_base_url, ""),
            };
            format!(
                "[[upstreams]]\nid = \"a\"\nprovider = \"anthropic\"\n\
                 base_url = \"{first}\"\n{credential}\n\
                 [[upstreams]]\nid = \"b\"\nprovider = \"anthropic\"{standby}"
            )
        }
        _ => "[[upstreams]]\nprovider = \"anthropic\"".to_owned(),
    };
    // As in OpenAI's own address, so the requests' paths go on as they came.
    let version = match variant {
        Variant::Openai => "/v1",
        _ => "",
    };
    let mut config = format!(
        "[server]\nlisten = \"127.0.0.1:{port}\"\nshutdown_grace = \"0s\"\n\n\
         {upstream}\nbase_url = \"{upstream_base_url}{version}\"\n{credential}\n"
    );
    if let Some(path) = ca_file {
        config.push_str(&format!("ca_file = {:?}\n", path.display().to_string()));
    }
    // Tuning experiments: extra lines in the last upstream entry without
    // code changes.
    if let Ok(extra) = std::env::var("WYE_BENCH_UPSTREAM") {
        config.push_str(&extra);
        config.push('\n');
    }
    if variant.auth() {
        // Both lists allow the model that requests name.
        let (all, own) = match variant {
            Variant::Models => (
                r#"models = ["claude-opus-*", "claude-haiku-*"]"#,
                r#"models = ["claude-opus-5-5"]"#,
            ),
            _ => ("", ""),
        };
        let hash = token::hash(TOKEN);
        config.push_str(&format!(
            "\n[auth]\n{all}\n[[auth.tokens]]\nname = \"bench\"\nsha256 = \"{hash}\"\n{own}\n"
        ));
    }
    if variant == Variant::Otlp {
        // The mock answers the export POSTs like any request.
        config.push_str(&format!(
            "\n[telemetry]\notlp_endpoint = \"{upstream_base_url}\"\n"
        ));
    }
    config
}
