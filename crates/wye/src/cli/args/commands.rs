//! The commands: every command's options, summary, and notes, and how help
//! groups them. The parser and the help both read these tables.
//!
//! A flag one command shares with another is defined here once, so it reads
//! the same everywhere (CONTRIBUTING.md, "Commands").

use super::{Command, Id, Opt};

/// `-c, --config <path>`: the config a command reads, or `init` creates.
const CONFIG: Opt = Opt {
    short: Some('c'),
    ..Opt::value("config", "path", "The config (default: $WYE_HOME/wye.toml)")
};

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
                "Where to keep the usage log, or - for stdout (default: $WYE_HOME/usage.jsonl)",
            ),
        ],
        notes: "Without a config, the defaults apply. A change to the config applies within \
                two seconds, but a new address to listen on needs a restart. Each request \
                adds one line of JSON to the usage log. At 64 MiB the log is renamed beside \
                itself with the UTC time, and never deleted. Messages go to stderr.",
        ..BASE
    },
    Command {
        id: Id::Start,
        name: "start",
        summary: "Run the gateway in the background, now and at every login",
        notes: "It's a service of your own: a LaunchAgent on macOS, a systemd user unit on \
                Linux. The config is the one in $WYE_HOME, and a change to it applies by \
                itself. Run `wye start` again after an update of wye or for a new address \
                to listen on, and it restarts the gateway. Answers in progress have the \
                config's shutdown_grace to finish, and new requests are refused until then.",
        ..BASE
    },
    Command {
        id: Id::Stop,
        name: "stop",
        summary: "Stop the gateway in the background and remove the service",
        notes: "Your config and logs stay.",
        ..BASE
    },
    Command {
        id: Id::Status,
        name: "status",
        summary: "Show whether the gateway runs, and where its files are",
        notes: "With $WYE_URL set, it asks that gateway. The exit status is 3 when none \
                answers, so a script or a container's health check can use it.",
        ..BASE
    },
    Command {
        id: Id::Run,
        name: "run",
        summary: "Start a program through the gateway",
        args: "<program> [<args>...]",
        arity: (1, usize::MAX),
        options: &[],
        starts_program: true,
        notes: "Everything after the program's name goes to the program. claude, codex, \
                goose and opencode get the address in their own ways, and any other \
                program in ANTHROPIC_BASE_URL and OPENAI_BASE_URL. If the gateway isn't \
                running, wye offers to start it. $WYE_URL names one on another machine, \
                which must be https. Without $WYE_TOKEN the program sends its own login or \
                key. The exit status is the program's.",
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
        notes: "Reads $WYE_HOME/usage.jsonl, the usage log that `wye serve` keeps, and \
                its rotated files (usage-*.jsonl), unless given others; `-` reads \
                standard input, as in `cat replica-*.jsonl | wye report -`.",
        ..BASE
    },
    Command {
        id: Id::Init,
        name: "init",
        summary: "Write a config to start from",
        options: &[
            CONFIG,
            Opt::flag(
                "shared",
                "For a gateway on a server: open to other machines, each caller with a token, \
                 and the providers' API keys from the environment",
            ),
        ],
        notes: "On your own machine Wye needs no config, and this one says what it does \
                without, for you to change. It never overwrites a file.",
        ..BASE
    },
    Command {
        id: Id::Token,
        name: "token",
        summary: "Make a token for a person or a service",
        args: "<name>",
        arity: (1, 1),
        options: &[CONFIG],
        notes: "Prints the token, and adds its hash to the config, as [[auth.tokens]] with \
                the name. The gateway takes the token until you delete that entry, or until \
                the day in it, if you add one, as in expires = 2027-04-01. An entry can also \
                have models and max_output_tokens of its own.",
        missing: "who gets the token, as in `wye token alice`",
        ..BASE
    },
    Command {
        id: Id::Check,
        name: "check",
        summary: "Check a config, its keys, and its policy tests",
        options: &[
            CONFIG,
            Opt::flag("offline", "Leave out the keys and the network, as in CI"),
            Opt::value(
                "against",
                "config",
                "Also show what has changed since this config",
            ),
        ],
        notes: "It asks each provider whether it answers, without a key, so nothing is \
                billed. A policy test is a request with the decision it should get: \
                <name>.json and <name>.expect.toml in policy-tests, next to the config. The \
                exit status is 1 if a check fails. It is 3 if a change since --against \
                lets anyone do more, or sends requests or records to an address that got \
                none before.",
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
];

/// The command list, grouped by who runs them.
pub(super) const GROUPS: &[(&str, &[&str])] = &[
    (
        "On your own machine",
        &["run", "start", "stop", "status", "report"],
    ),
    (
        "On a server",
        &["serve", "init", "token", "check", "explain"],
    ),
];
