//! The shipped example configs. `examples/wye.toml` is the configuration
//! reference, so it must parse as it stands and with every section enabled.

use super::*;

const REFERENCE: &str = include_str!("../../../../../examples/wye.toml");
const TEAM: &str = include_str!("../../../../../examples/team/wye.toml");
const APP: &str = include_str!("../../../../../examples/app/wye.toml");

/// The reference with every setting that is off turned on: a line that begins
/// with `#` and no space. Its one upstream can have neither of the two that
/// stay off.
fn every_setting_on() -> String {
    const NOT_HERE: [&str; 2] = ["forward_caller_credential", "workspace_id"];
    let mut on = String::new();
    for line in REFERENCE.lines() {
        let setting = line.strip_prefix('#').filter(|setting| {
            !setting.is_empty()
                && !setting.starts_with(' ')
                && !NOT_HERE.iter().any(|name| setting.starts_with(name))
        });
        on.push_str(setting.unwrap_or(line));
        on.push('\n');
    }
    on.replace("<printed by wye token keygen>", PUBLIC_KEY)
}

#[test]
fn the_examples_parse_as_they_stand() {
    for example in [REFERENCE, TEAM, APP] {
        Config::from_toml_str(example).unwrap();
    }
}

/// The reference's live options are set to their defaults, so that every key
/// shows: it must run exactly as its required lines alone.
#[test]
fn the_reference_sets_only_defaults() {
    const REQUIRED: &str = "[[upstreams]]\nprovider = \"anthropic\"\n\
                            provider_key = { env = \"ANTHROPIC_API_KEY\" }\n";
    let reference = Config::from_toml_str(REFERENCE).unwrap();
    let required = Config::from_toml_str(REQUIRED).unwrap();
    assert_eq!(
        format!("{:?}", reference.server),
        format!("{:?}", required.server)
    );
    assert_eq!(
        format!("{:?}", reference.routes),
        format!("{:?}", required.routes)
    );
}

#[test]
fn the_reference_parses_with_every_setting_on() {
    let on = every_setting_on();
    Config::from_toml_str(&on).unwrap_or_else(|e| panic!("{e}\n{on}"));
}

/// The parser lists the settings a table takes when it refuses one it does
/// not know, and the reference has each of them.
#[test]
fn the_reference_has_every_setting() {
    let on = every_setting_on();
    let known = |at: usize| -> Vec<String> {
        let mut config = on.clone();
        config.insert_str(at, "unheard_of = 0\n");
        let error = Config::from_toml_str(&config).unwrap_err().to_string();
        let (_, names) = error.split_once("`unheard_of`, expected ").unwrap();
        // The last name is the table's.
        let names = names.split(" in `").next().unwrap().split('`');
        names.skip(1).step_by(2).map(str::to_owned).collect()
    };
    let has_table = |name: &str| {
        on.contains(&format!("\n[{name}]\n")) || on.contains(&format!("\n[[{name}]]\n"))
    };
    for table in known(0) {
        assert!(has_table(&table), "[{table}] is missing");
    }
    let tables: Vec<usize> = on.match_indices("\n[").map(|(at, _)| at + 1).collect();
    for (i, &start) in tables.iter().enumerate() {
        let table = &on[start..tables.get(i + 1).copied().unwrap_or(on.len())];
        let header = table.lines().next().unwrap();
        let name = header.trim_matches(['[', ']']);
        for setting in known(start + header.len() + 1) {
            let written = format!("{setting} = ");
            let here = |line: &str| line.trim_start_matches('#').starts_with(&written);
            assert!(
                table.lines().any(here) || has_table(&format!("{name}.{setting}")),
                "{setting} is missing in {header}"
            );
        }
    }
}

/// What the documentation shows of a config works. A part of one gets what it
/// leaves to the rest: an upstream, and tokens where it listens beyond this
/// machine. Of the blocks that name their file, only a `wye.toml` is a config.
#[test]
fn the_documented_configs_parse() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let pages = std::fs::read_dir(format!("{root}/docs")).unwrap();
    let mut files = vec![format!("{root}/README.md").into()];
    files.extend(pages.map(|page| page.unwrap().path()));
    let mut found = 0;
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for sample in text.split("```toml").skip(1) {
            let (name, sample) = sample.split_once('\n').unwrap();
            if !name.is_empty() && !name.ends_with("wye.toml") {
                continue;
            }
            let mut config = sample.split("```").next().unwrap().to_owned();
            if !config.contains("[[upstreams]]") {
                config.push_str(
                    "[[upstreams]]\nprovider = \"anthropic\"\nprovider_key = { env = \"KEY\" }\n",
                );
            }
            if config.contains("listen = \"0.0.0.0:") && !config.contains("[auth]") {
                config.push_str(&format!(
                    "[auth]\naudience = \"wye\"\nsigning_keys = [\"{PUBLIC_KEY}\"]\n"
                ));
            }
            Config::from_toml_str(&config)
                .unwrap_or_else(|e| panic!("{}: {e}\n{config}", file.display()));
            found += 1;
        }
    }
    assert!(found > 10, "found {found} configs");
}
