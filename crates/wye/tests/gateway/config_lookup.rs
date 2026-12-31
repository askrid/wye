//! Which config the commands read: the binary, run from a directory holding
//! an API-key `wye.toml`, for a user whose own config forwards a subscription
//! login, with no key in the environment.

use super::cli::{Running, Setup, err, out};

#[test]
fn a_config_in_the_working_directory_applies_only_when_named() {
    let setup = Setup::with_subscription();

    // Every command reads the user's own, which asks for no key.
    let line = Running::spawn(setup.wye(&["serve"])).stderr_line();
    assert!(line.starts_with("wye: listening on"), "{line}");
    assert!(line.contains(", config ~/.wye/wye.toml, "), "{line}");
    let check = out(&setup.run(&["check"]));
    assert!(
        check.starts_with("ok    config: ~/.wye/wye.toml\n"),
        "{check}"
    );
    assert!(!check.contains("WYE_TEST_UNSET"), "{check}");
    assert!(
        check.contains("forwards the caller's own credential"),
        "{check}"
    );
    let request = setup.repo.join("request.json");
    std::fs::write(&request, r#"{"model":"m","max_tokens":1}"#).unwrap();
    let explain = out(&setup.run(&["explain", "request.json"]));
    assert!(
        explain.starts_with("config: ~/.wye/wye.toml\n"),
        "{explain}"
    );
    assert!(!explain.contains("WYE_TEST_UNSET"), "{explain}");

    // Named, it applies, and what is missing says which config asked.
    let line = Running::spawn(setup.wye(&["serve", "-c", "wye.toml"])).stderr_line();
    assert_eq!(
        line,
        "wye: wye.toml: upstreams \"anthropic\": environment variable WYE_TEST_UNSET \
         is not set or not valid UTF-8"
    );
    let check = setup.run(&["check", "-c", "wye.toml"]);
    assert_eq!(check.status.code(), Some(1));
    assert!(
        out(&check).starts_with("ok    config: wye.toml\n"),
        "{}",
        out(&check)
    );
    assert!(out(&check).contains("WYE_TEST_UNSET"), "{}", out(&check));
}

/// Nobody needs a config to start. Every command says that there is none, and
/// that the one in the working directory isn't read.
#[test]
fn without_a_config_the_defaults_apply_and_the_commands_say_so() {
    let setup = Setup::new();
    let request = setup.repo.join("request.json");
    std::fs::write(&request, r#"{"model":"m","max_tokens":1}"#).unwrap();
    let explain = setup.run(&["explain", "request.json"]);
    assert_eq!(explain.status.code(), Some(0), "{}", err(&explain));
    assert!(
        out(&explain).starts_with("config: none at ~/.wye/wye.toml, so the defaults\n"),
        "{}",
        out(&explain)
    );
    let hint = "wye: ./wye.toml is read only when you name it: -c wye.toml\n";
    assert_eq!(err(&explain), hint);
    std::fs::remove_file(setup.repo.join("wye.toml")).unwrap();
    assert_eq!(err(&setup.run(&["explain", "request.json"])), "");
    // The default port may be taken on the machine that runs the tests.
    let line = Running::spawn(setup.wye(&["serve"])).stderr_line();
    assert!(
        line.starts_with("wye: listening on http://127.0.0.1:9930 (")
            && line.contains(", no config at ~/.wye/wye.toml, ")
            || line.starts_with("wye: cannot listen on 127.0.0.1:9930"),
        "{line}"
    );
    // A token's entry needs a file, and the one here has to be named, too.
    let refused =
        "wye: no config at ~/.wye/wye.toml: `wye init --shared` writes one, and -c names another\n";
    assert_eq!(err(&setup.run(&["token", "alice"])), refused);
    std::fs::write(setup.repo.join("wye.toml"), "").unwrap();
    assert_eq!(
        err(&setup.run(&["token", "alice"])),
        format!("{hint}{refused}")
    );
}
