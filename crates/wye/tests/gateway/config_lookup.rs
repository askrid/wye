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
    // Its policy tests are looked for next to it.
    let tested = err(&setup.run(&["policy-test"]));
    assert!(tested.contains("/.wye/policy-tests: "), "{tested}");
    let doctor = out(&setup.run(&["doctor"]));
    assert!(doctor.starts_with("config: ~/.wye/wye.toml\n"), "{doctor}");
    assert!(!doctor.contains("WYE_TEST_UNSET"), "{doctor}");
    assert!(
        doctor.contains("forwards the caller's own credential"),
        "{doctor}"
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
    let doctor = setup.run(&["doctor", "-c", "wye.toml"]);
    assert_eq!(doctor.status.code(), Some(1));
    assert!(
        out(&doctor).starts_with("config: wye.toml\n"),
        "{}",
        out(&doctor)
    );
    assert!(out(&doctor).contains("WYE_TEST_UNSET"), "{}", out(&doctor));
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
    // Tokens are for a gateway that asks for them, so not for the defaults.
    assert_eq!(
        err(&setup.run(&["token", "issue", "alice"])),
        "wye: no config at ~/.wye/wye.toml: write one with `wye init`, or pass -c <path>\n"
    );
}
