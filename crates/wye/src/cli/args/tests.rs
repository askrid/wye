use super::*;
use crate::cli::text::WIDTH;

fn command(name: &str) -> &'static Command {
    COMMANDS.iter().find(|c| c.name == name).unwrap()
}

#[test]
fn options_parse_the_gnu_way() {
    let explain = command("explain");
    let parsed = explain
        .parse(&[
            "req.json",
            "--config=a.toml",
            "--target-model",
            "m1",
            "--target-model=m2",
            "--session",
            "s",
        ])
        .unwrap();
    assert_eq!(parsed.value("config"), Some("a.toml"));
    assert_eq!(parsed.values("target-model"), ["m1", "m2"]);
    assert_eq!(parsed.value("session"), Some("s"));
    assert_eq!(parsed.positional, ["req.json"]);
    let short = explain.parse(&["-c", "a.toml", "-"]).unwrap();
    assert_eq!(short.value("config"), Some("a.toml"));
    assert_eq!(short.positional, ["-"], "`-` is standard input");
    assert_eq!(
        explain.parse(&["-ca.toml", "r"]).unwrap().value("config"),
        Some("a.toml")
    );
    assert_eq!(
        explain
            .parse(&["--", "--weird-name.json"])
            .unwrap()
            .positional,
        ["--weird-name.json"]
    );
}

#[test]
fn mistakes_are_named() {
    let usage = |name: &str, args: &[&str]| match command(name).parse(args) {
        Err(ArgsError::Usage(why)) => why,
        other => panic!("{other:?}"),
    };
    assert_eq!(usage("serve", &["--confg", "x"]), "unknown option --confg");
    assert_eq!(usage("serve", &["-c"]), "--config needs a <path>");
    assert_eq!(usage("serve", &["extra"]), "unexpected argument extra");
    assert_eq!(usage("init", &["--shared=yes"]), "--shared takes no value");
    // A repeated option would leave one of its values unused.
    assert_eq!(
        usage("token issue", &["a", "--models", "x", "--models=y"]),
        "--models given more than once"
    );
    assert_eq!(
        command("serve").parse(&["-c", "x", "--help"]),
        Err(ArgsError::Help)
    );
    // As in `wye token issue "$NAME"` without a NAME: nobody's token.
    for args in [&[""][..], &[" "], &["--", ""]] {
        assert_eq!(
            usage("token issue", args),
            "an argument is empty (a variable that isn't set?)"
        );
    }
    for args in [&["a", "--models", ""][..], &["a", "--models="]] {
        assert_eq!(usage("token issue", args), "--models needs a <list>");
    }
}

#[test]
fn what_follows_a_program_is_the_programs() {
    let run = command("run");
    let parsed = run
        .parse(&["--url", "https://gw", "claude", "-p", "fix", "--url", "x"])
        .unwrap();
    assert_eq!(parsed.value("url"), Some("https://gw"));
    assert_eq!(parsed.positional, ["claude", "-p", "fix", "--url", "x"]);
    for line in [
        &["claude", "--", "--help"][..],
        &["codex", "--help"],
        &["claude", "-p", ""],
    ] {
        assert_eq!(run.parse(line).unwrap().positional, line);
    }
    // In front of the program they are Wye's.
    assert_eq!(run.parse(&["--help", "claude"]), Err(ArgsError::Help));
    assert_eq!(
        run.parse(&["--ulr", "https://gw", "claude"]),
        Err(ArgsError::Usage("unknown option --ulr".into()))
    );
}

#[test]
fn every_command_is_listed_once_and_help_fits_80_columns() {
    let listed: Vec<&str> = GROUPS
        .iter()
        .flat_map(|(_, names)| names.iter().copied())
        .collect();
    for command in COMMANDS {
        let top = command.name.split(' ').next().unwrap();
        assert_eq!(
            listed.iter().filter(|n| **n == top).count(),
            1,
            "{}",
            command.name
        );
        assert_eq!(
            Command::find(&command.name.split(' ').collect::<Vec<_>>())
                .unwrap()
                .0
                .name,
            command.name
        );
        for line in command.help().lines() {
            assert!(line.len() <= WIDTH, "{}: {line}", command.name);
        }
    }
    let mut pages = vec![overview()];
    pages.extend(FAMILIES.iter().map(|(f, _)| family_help(f).unwrap()));
    for page in pages {
        for line in page.lines() {
            assert!(line.len() <= WIDTH, "{line}");
        }
    }
    assert!(!summary("token").is_empty());
}

#[test]
fn help_shows_options_with_their_values() {
    let help = command("serve").help();
    assert!(help.starts_with("Run the gateway in the foreground.\n\nUsage: wye serve [options]\n"));
    assert!(
        help.contains(
            "  -c, --config <path>       The config (default: $WYE_HOME/wye.toml, or without\n"
        ),
        "{help}"
    );
    assert!(
        help.contains("  -h, --help                Show this help\n"),
        "{help}"
    );
}

#[test]
fn a_shared_flag_reads_the_same_in_every_command() {
    for (i, a) in COMMANDS.iter().enumerate() {
        for b in COMMANDS.iter().skip(i + 1) {
            for x in a.options {
                // `--out` names the secret each command makes, and its default.
                let Some(y) = b
                    .options
                    .iter()
                    .find(|y| y.long == x.long && x.long != "out")
                else {
                    continue;
                };
                assert_eq!(
                    (x.short, x.value, x.help),
                    (y.short, y.value, y.help),
                    "--{} in {} and {}",
                    x.long,
                    a.name,
                    b.name
                );
            }
        }
    }
    let takes = |long: &str| {
        COMMANDS
            .iter()
            .filter(|c| c.options.iter().any(|o| o.long == long))
            .map(|c| c.name)
            .collect::<Vec<_>>()
    };
    assert_eq!(takes("token-file"), ["run", "explain"]);
    assert_eq!(takes("yes"), ["service install", "service uninstall"]);
    assert!(takes("config").contains(&"init"));
}

#[test]
fn a_typo_gets_the_closest_command() {
    assert_eq!(
        unknown_command("srve"),
        "unknown command `srve`; did you mean `serve`?"
    );
    assert_eq!(
        unknown_command("frobnicate"),
        "unknown command `frobnicate`; see `wye --help`"
    );
    assert_eq!(
        unknown_command("-c"),
        "options go after the command: `wye <command> -c`"
    );
    assert_eq!(
        unknown_command("--version"),
        "`wye --version` takes no arguments"
    );
    assert_eq!(
        unknown_command("claude"),
        "`wye claude` is now `wye run claude`, and everything after the name goes to claude, \
         without `--`"
    );
}

#[test]
fn a_missing_argument_is_one_line_that_says_what_to_run() {
    assert_eq!(
        command("token issue").parse(&[]),
        Err(ArgsError::Missing(
            "missing <subject>: who the token is for, as in \
             `wye token issue alice --out alice.token`"
                .into()
        ))
    );
    assert_eq!(
        command("run").parse(&["--url", "https://gw"]),
        Err(ArgsError::Missing(
            "missing <program>: what to start, as in `wye run claude`".into()
        ))
    );
    let Err(ArgsError::Missing(diff)) = command("policy-diff").parse(&["old.toml"]) else {
        panic!("policy-diff takes two configs");
    };
    assert!(
        diff.starts_with("missing <old> <new>: ") && diff.contains("`wye policy-diff "),
        "{diff}"
    );
    // Every command that requires an argument says what it is.
    for command in COMMANDS.iter().filter(|c| c.arity.0 > 0) {
        assert!(command.missing.contains("`wye "), "{}", command.name);
    }
}

#[test]
fn every_command_has_its_own_id() {
    // BASE's placeholder id would otherwise hide a command that set none.
    for (i, a) in COMMANDS.iter().enumerate() {
        for b in COMMANDS.iter().skip(i + 1) {
            assert_ne!(a.id, b.id, "{} and {}", a.name, b.name);
        }
    }
}
