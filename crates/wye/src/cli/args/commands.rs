//! The commands: every command's options, summary, and notes, and how help
//! groups them. The parser and the help both read these tables.
//!
//! A flag one command shares with another is defined here once, so it reads
//! the same everywhere (CONTRIBUTING.md, "Commands").

use super::{Command, Id, Opt};

/// `-c, --config <path>`: the config a command reads, or `init` creates.
const CONFIG: Opt = Opt {
    short: Some('c'),
    ..Opt::value(
        "config",
        "path",
        "The config (default: $WYE_CONFIG, else $WYE_HOME/wye.toml)",
    )
};

/// `--url <url>`: the gateway a client uses.
const URL: Opt = Opt::value(
    "url",
    "url",
    concat!(
        "The gateway (default: $WYE_URL, else http://",
        gateway_core::default_listen!(),
        ")"
    ),
);

/// `--token-file <path>`: the gateway token a client presents.
const TOKEN_FILE: Opt = Opt::value(
    "token-file",
    "path",
    "Read the gateway token from this file (default: the token in $WYE_TOKEN)",
);

/// `-y, --yes`, on a command that asks before it changes something.
const YES: Opt = Opt {
    short: Some('y'),
    ..Opt::flag("yes", "Do it without asking")
};

/// `--dry-run`, on a command that asks before it changes something.
const DRY_RUN: Opt = Opt::flag("dry-run", "Show what it would change; change nothing");

/// A command with no arguments, options, or notes.
const BASE: Command = Command {
    id: Id::Serve,
    name: "",
    summary: "",
    args: "",
    arity: (0, 0),
    options: &[],
    starts_program: false,
    notes: "",
    missing: "",
};

/// The commands, in the order help lists them.
pub const COMMANDS: &[Command] = &[
    Command {
        id: Id::Serve,
        name: "serve",
        summary: "Run the gateway in the foreground",
        options: &[
            CONFIG,
            Opt::value(
                "usage-log",
                "path",
                "Append usage records to this file, not stdout (default: stdout)",
            ),
        ],
        notes: "One JSON usage record per request on stdout, or in the --usage-log file, \
                which at 64 MiB is renamed beside itself with the UTC time and never \
                deleted. Messages go to stderr. `wye service install` passes \
                --usage-log $WYE_HOME/usage.jsonl.",
        ..BASE
    },
    Command {
        id: Id::ServiceInstall,
        name: "service install",
        summary: "Run the gateway in the background, now and at every login",
        options: &[CONFIG, YES, DRY_RUN],
        notes: "On macOS a LaunchAgent (launchd), on Linux a systemd user unit: both run \
                as you, without sudo. Shows what it writes and runs, and asks first; \
                --dry-run also shows the file.",
        ..BASE
    },
    Command {
        id: Id::ServiceStatus,
        name: "service status",
        summary: "Show whether the background gateway is installed and answering",
        ..BASE
    },
    Command {
        id: Id::ServiceRestart,
        name: "service restart",
        summary: "Restart the background gateway, after checking its config",
        notes: "Run it after editing the config or updating wye. It starts a stopped service \
                too, and rewrites the definition first if this wye or the config's drain and \
                grace call for it. The service keeps running the wye that installed it, at \
                its path; install again to change that.",
        ..BASE
    },
    Command {
        id: Id::ServiceUninstall,
        name: "service uninstall",
        summary: "Stop the background gateway and remove it",
        options: &[YES, DRY_RUN],
        notes: "Shows what it stops and removes, and asks first. The config, the usage \
                log, and the message log stay.",
        ..BASE
    },
    Command {
        id: Id::Doctor,
        name: "doctor",
        summary: "Check a config's secrets, files, and upstreams",
        options: &[CONFIG],
        ..BASE
    },
    Command {
        id: Id::Run,
        name: "run",
        summary: "Start a program through the gateway",
        args: "<program> [<args>...]",
        arity: (1, usize::MAX),
        options: &[URL, TOKEN_FILE],
        starts_program: true,
        notes: "Everything after the program's name goes to the program. claude, codex, \
                goose and opencode get the address in their own ways, and any other \
                program in ANTHROPIC_BASE_URL and OPENAI_BASE_URL. Without a token the \
                program sends its own login or key. A gateway beyond this machine must be \
                https. The exit status is the program's.",
        missing: "what to start, as in `wye run claude`",
    },
    Command {
        id: Id::Report,
        name: "report",
        summary: "Summarize a usage log",
        args: "[<usage-log>...]",
        arity: (0, usize::MAX),
        options: &[Opt::value(
            "since",
            "when",
            concat!(
                "Records from then on: a time ago (",
                gateway_core::duration_syntax!(),
                ") or a UTC date (2026-11-01)"
            ),
        )],
        notes: "Reads $WYE_HOME/usage.jsonl, the usage log `wye service install` keeps, and \
                its rotated files (usage-*.jsonl), unless given others; `-` reads \
                standard input, as in `cat replica-*.jsonl | wye report -`.",
        ..BASE
    },
    Command {
        id: Id::Init,
        name: "init",
        summary: "Write a starter config and policy tests",
        options: &[
            CONFIG,
            Opt {
                repeats: true,
                ..Opt::value(
                    "provider-key",
                    "provider",
                    "The gateway holds an API key for anthropic or openai, in a file next to \
                     the config; repeat it for both",
                )
            },
            Opt::flag(
                "shared",
                "Reachable from other machines: gateway tokens, a signing key, and the keys of \
                 --provider-key from the environment",
            ),
        ],
        notes: "By default the config is for you on this machine. It has Anthropic and OpenAI \
                in it, the login or API key a caller sends goes through, and the gateway \
                holds none. With --provider-key it has only the providers named. A shared \
                gateway's config belongs in the repository it is reviewed in: -c wye.toml \
                there. Sample policy tests go in policy-tests, next to the config, for \
                `wye policy-test`. Never overwrites a file.",
        ..BASE
    },
    Command {
        id: Id::TokenKeygen,
        name: "token keygen",
        summary: "Make a signing key for gateway tokens",
        options: &[Opt::value(
            "out",
            "path",
            "Write the key to this new file, readable only by you (default: \
             $WYE_HOME/signing.key)",
        )],
        notes: "Prints the line to put under [auth]: signing_keys with its public half. \
                `wye init --shared` makes the first key; this one is for rotation.",
        ..BASE
    },
    Command {
        id: Id::TokenIssue,
        name: "token issue",
        summary: "Issue a gateway token",
        args: "<subject>",
        arity: (1, 1),
        options: &[
            CONFIG,
            Opt::value(
                "signing-key",
                "path",
                "The signing key (default: $WYE_HOME/signing.key)",
            ),
            Opt::value(
                "ttl",
                "duration",
                concat!(
                    "Lifetime: ",
                    gateway_core::duration_syntax!(),
                    " (default: the config's longest)"
                ),
            ),
            Opt::value(
                "models",
                "list",
                "Models it may use: names, or prefixes ending in *",
            ),
            Opt::value("max-output-tokens", "n", "A lower output-token ceiling"),
            Opt::value(
                "out",
                "path",
                "Write the token to this new file, readable only by you (default: stdout)",
            ),
        ],
        notes: "The audience and the longest lifetime come from the config's [auth]. The \
                issuer is always `wye`, and the key is named by its thumbprint.",
        missing: "who the token is for, as in `wye token issue alice --out alice.token`",
        ..BASE
    },
    Command {
        id: Id::Explain,
        name: "explain",
        summary: "Show what the gateway would do with one request",
        args: "<request.json>",
        // A missing request is named by `explain` itself, which can point at a
        // sample next to the config.
        arity: (0, 1),
        options: &[
            CONFIG,
            TOKEN_FILE,
            Opt::value("session", "id", "The client's session id"),
            Opt::value("endpoint", "path", "The endpoint (default: /v1/messages)"),
            Opt {
                short: Some('H'),
                repeats: true,
                ..Opt::value(
                    "header",
                    "'name: value'",
                    "A request header (default: a local client's Host, the listen address)",
                )
            },
            Opt {
                repeats: true,
                ..Opt::value(
                    "target-model",
                    "model",
                    "Check against this model instead of [upgrade_check]",
                )
            },
        ],
        notes: "Offline: calls what the server calls. `-` reads the request from standard \
                input. --header and --target-model can be given more than once. A gateway \
                token in a header counts as it does at the gateway.",
        ..BASE
    },
    Command {
        id: Id::PolicyTest,
        name: "policy-test",
        summary: "Check sample requests against expected decisions",
        args: "[<dir>]",
        arity: (0, 1),
        options: &[CONFIG],
        notes: "Each <name>.json is a request and <name>.expect.toml its decision. The \
                default directory is policy-tests, next to the config, where `wye init` \
                writes samples. It reads the identity providers' key sets too, as the \
                gateway does, and no secret, so CI needs no credentials.",
        ..BASE
    },
    Command {
        id: Id::PolicyDiff,
        name: "policy-diff",
        summary: "Show what a config change widens or narrows",
        args: "<old> <new>",
        arity: (2, 2),
        missing: "the configs before and after a change, as in \
                  `wye policy-diff ../base/wye.toml wye.toml` after \
                  `git worktree add ../base main`",
        notes: "It widens access when it lets anyone do more, or sends requests or \
                records to an address that got none before. The exit status is then 3.",
        ..BASE
    },
    Command {
        id: Id::Probe,
        name: "probe",
        summary: "Check that a gateway or URL answers 2xx",
        args: "[<url>]",
        arity: (0, 1),
        notes: "The default is the gateway `wye run` would use: $WYE_URL, else this \
                machine's. A URL without a path names a gateway, and asks its /healthz; \
                give /readyz for a load balancer's view. For images without curl.",
        ..BASE
    },
];

/// Commands with subcommands, as the command list shows them.
pub(super) const FAMILIES: &[(&str, &str)] = &[
    (
        "service",
        "Run the gateway in the background (launchd or systemd, as you)",
    ),
    ("token", "Make signing keys and gateway tokens"),
];

/// The command list, grouped.
pub(super) const GROUPS: &[(&str, &[&str])] = &[
    ("Serve", &["serve", "service"]),
    ("Use", &["run", "report"]),
    ("Set up", &["init", "token"]),
    (
        "Check",
        &["doctor", "explain", "policy-test", "policy-diff", "probe"],
    ),
];
