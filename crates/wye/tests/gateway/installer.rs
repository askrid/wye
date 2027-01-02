//! `scripts/wye-installer.sh`, with stand-ins for the network and for what the
//! machine says it is. Everything else that it runs is the system's own.

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    process::{Command, Output},
};

use wye_testkit::TempDir;

use super::cli::{err, out};

const SCRIPT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../scripts/wye-installer.sh"
);
const LINUX: &str = "x86_64-unknown-linux-gnu";
const MACOS: &str = "x86_64-apple-darwin";
const SYSTEM_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// Copies from the release's folder, and notes what it was asked for.
const CURL: &str = r#"
for url; do :; done
echo "$url" >> "$RELEASE/asked"
while [ "$1" != -o ]; do shift; done
cp "$RELEASE/${url##*/}" "$2" 2>/dev/null || exit 22
"#;

/// Someone's machine, and a release to download from.
struct Machine {
    dir: TempDir,
}

impl Machine {
    /// With Linux on x86_64, and a release for that.
    fn new() -> Self {
        let machine = Self {
            dir: TempDir::new("installer"),
        };
        for folder in ["bin", "home", "release"] {
            fs::create_dir(machine.dir.join(folder)).unwrap();
        }
        machine.stand_in("curl", CURL);
        machine.is("Linux", "x86_64", "");
        machine.publish(LINUX, "echo new");
        machine
    }

    fn stand_in(&self, name: &str, script: &str) {
        let path = self.dir.join("bin").join(name);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn is(&self, system: &str, chip: &str, apple_chip: &str) {
        let uname = format!("[ $1 = -s ] && echo {system} || echo {chip}");
        self.stand_in("uname", &uname);
        self.stand_in("sysctl", &format!("echo {apple_chip}"));
    }

    /// A release for `target` whose program is this script.
    fn publish(&self, target: &str, program: &str) {
        let release = self.dir.join("release");
        let folder = release.join(format!("wye-{target}"));
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("wye"), format!("#!/bin/sh\n{program}\n")).unwrap();
        fs::set_permissions(folder.join("wye"), fs::Permissions::from_mode(0o755)).unwrap();
        let archive = self.archive(target);
        let tar = Command::new("tar")
            .arg("-cJf")
            .arg(&archive)
            .arg("-C")
            .arg(&release)
            .arg(format!("wye-{target}"))
            .output()
            .unwrap();
        assert!(tar.status.success(), "{}", err(&tar));
        let hash = ring::digest::digest(&ring::digest::SHA256, &fs::read(&archive).unwrap());
        let hex: String = hash.as_ref().iter().map(|b| format!("{b:02x}")).collect();
        // As dist writes it.
        let checksum = format!("{hex} *wye-{target}.tar.xz\n");
        fs::write(archive.with_extension("xz.sha256"), checksum).unwrap();
    }

    fn archive(&self, target: &str) -> std::path::PathBuf {
        self.dir.join(format!("release/wye-{target}.tar.xz"))
    }

    /// Runs the script as `curl ... | sh` does, in this person's shell.
    fn install(&self, shell: &str, env: &[(&str, &str)]) -> Output {
        let bin = self.dir.join("bin");
        Command::new("sh")
            .stdin(fs::File::open(SCRIPT).unwrap())
            .env_clear()
            .env("HOME", self.dir.join("home"))
            .env("RELEASE", self.dir.join("release"))
            .env("SHELL", shell)
            .env("PATH", format!("{}:{SYSTEM_PATH}", bin.display()))
            .envs(env.iter().copied())
            .output()
            .unwrap()
    }

    /// What it says, with the home folder as `~`.
    fn says(&self, output: &Output) -> String {
        let home = self.dir.join("home");
        format!("{}{}", err(output), out(output)).replace(home.to_str().unwrap(), "~")
    }

    /// Everything in the home folder.
    fn files(&self) -> Vec<String> {
        let home = self.dir.join("home");
        let found = Command::new("find").arg(&home).output().unwrap();
        let mut files: Vec<_> = out(&found)
            .lines()
            .filter_map(|line| Some(line.strip_prefix(home.to_str()?)?.to_owned()))
            .filter(|name| !name.is_empty())
            .collect();
        files.sort();
        files
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.dir.join("home").join(file)).unwrap()
    }

    /// What was downloaded since the last time.
    fn asked(&self) -> Vec<String> {
        let asked = self.dir.join("release/asked");
        let lines = fs::read_to_string(&asked).unwrap_or_default();
        let _ = fs::remove_file(asked);
        lines.lines().map(str::to_owned).collect()
    }
}

/// Also the test that the script names this version.
#[test]
fn it_leaves_the_program_and_one_line() {
    let machine = Machine::new();
    let home = machine.dir.join("home");
    let line = format!("\nexport PATH=\"{}/.local/bin:$PATH\"\n", home.display());
    // The second time is an update, on a system without `sha256sum`, in a
    // terminal that doesn't know the line yet.
    for _ in 0..2 {
        let output = machine.install("/bin/bash", &[]);
        assert_eq!(
            machine.says(&output),
            format!(
                "Downloading Wye {} for {LINUX}\n\
                 Installed ~/.local/bin/wye\n\
                 A line in ~/.bashrc puts it on your PATH. Open a new terminal to use it.\n\
                 `wye run claude` starts Claude Code through it. After an update, `wye start`\n\
                 restarts the gateway with the new version.\n",
                env!("CARGO_PKG_VERSION")
            )
        );
        assert!(output.status.success());
        assert_eq!(
            machine.files(),
            ["/.bashrc", "/.local", "/.local/bin", "/.local/bin/wye"]
        );
        assert_eq!(machine.read(".bashrc"), line);
        assert_eq!(machine.read(".local/bin/wye"), "#!/bin/sh\necho new\n");
        machine.stand_in("sha256sum", "exit 127");
    }
}

#[test]
fn what_fails_leaves_the_old_program() {
    let machine = Machine::new();
    machine.install("/bin/zsh", &[]);
    let before = machine.files();
    let fails = |code: i32| {
        let output = machine.install("/bin/zsh", &[]);
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        assert_eq!(machine.files(), before);
        assert_eq!(machine.read(".local/bin/wye"), "#!/bin/sh\necho new\n");
        err(&output)
    };
    machine.publish(LINUX, "echo GLIBC_2.34 not found >&2; exit 1");
    assert_eq!(
        fails(1),
        "GLIBC_2.34 not found\n\
         wye-installer: the program doesn't run here (on Linux it needs glibc 2.34 or newer), \
         so nothing was installed\n"
    );
    machine.publish(LINUX, "echo newer");
    fs::write(machine.archive(LINUX), "something else").unwrap();
    assert_eq!(
        fails(1),
        "wye-installer: the archive doesn't match its checksum, so nothing was installed\n"
    );
    fs::remove_file(machine.archive(LINUX)).unwrap();
    assert_eq!(fails(22), "");
}

#[test]
fn it_picks_the_archive_for_the_machine() {
    let machine = Machine::new();
    fs::remove_file(machine.archive(LINUX)).unwrap();
    for (system, chip, apple_chip, target) in [
        ("Darwin", "arm64", "1", "aarch64-apple-darwin"),
        ("Darwin", "x86_64", "", MACOS),
        // A terminal under Rosetta.
        ("Darwin", "x86_64", "1", "aarch64-apple-darwin"),
        ("Linux", "aarch64", "", "aarch64-unknown-linux-gnu"),
        ("Linux", "x86_64", "", LINUX),
    ] {
        machine.is(system, chip, apple_chip);
        machine.install("/bin/zsh", &[]);
        let version = env!("CARGO_PKG_VERSION");
        assert_eq!(
            machine.asked(),
            [format!(
                "https://github.com/askrid/wye/releases/download/v{version}/wye-{target}.tar.xz"
            )]
        );
    }
    machine.is("FreeBSD", "amd64", "");
    let none = machine.install("/bin/sh", &[]);
    assert_eq!(
        err(&none),
        "wye-installer: there is no build for FreeBSD on amd64, so nothing was installed\n"
    );
    assert_eq!((none.status.code(), machine.asked()), (Some(1), vec![]));
}

#[test]
fn it_says_what_is_left_to_do() {
    const BY_HAND: &str = "Your shell doesn't look there yet. Add ~/.local/bin to your PATH.\n";
    for (system, shell, profile) in [
        ("Darwin", "/bin/zsh", Some(".zshrc")),
        ("Linux", "/usr/bin/zsh", Some(".zshrc")),
        ("Linux", "/usr/bin/fish", Some(".config/fish/config.fish")),
        // Terminals start login shells there, which read other files.
        ("Darwin", "/bin/bash", None),
        ("Linux", "/usr/bin/nu", None),
    ] {
        let machine = Machine::new();
        machine.publish(MACOS, "echo new");
        machine.is(system, "x86_64", "");
        fs::create_dir_all(machine.dir.join("home/.config/fish")).unwrap();
        let said = machine.says(&machine.install(shell, &[]));
        match profile {
            Some(profile) => {
                assert!(
                    said.contains(&format!("A line in ~/{profile} puts")),
                    "{said}"
                );
                assert!(machine.read(profile).contains("/.local/bin"));
            }
            None => assert!(said.contains(BY_HAND), "{said}"),
        }
    }

    // A profile that can't be written.
    let machine = Machine::new();
    fs::create_dir(machine.dir.join("home/.zshrc")).unwrap();
    let said = machine.says(&machine.install("/bin/zsh", &[]));
    assert!(said.contains(BY_HAND), "{said}");

    // A folder that is on the PATH, behind another copy.
    machine.stand_in("wye", "echo old");
    let tools = machine.dir.join("home/tools");
    let tools = tools.to_str().unwrap();
    let path = format!(
        "{}:{tools}:{SYSTEM_PATH}",
        machine.dir.join("bin").display()
    );
    let output = machine.install("/bin/zsh", &[("XDG_BIN_HOME", tools), ("PATH", &path)]);
    let said = machine.says(&output);
    assert!(
        said.contains("Installed ~/tools/wye\nThere is another one, /"),
        "{said}"
    );
    assert!(!said.contains("PATH"), "{said}");
}
