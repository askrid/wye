//! What the system's service manager is told: the definition that `wye start`
//! writes for it, and the commands that load and unload the service. Nothing
//! is read or run here.

use std::path::{Path, PathBuf};

/// The service's launchd label.
const LABEL: &str = "dev.wye.gateway";
/// The systemd unit.
const UNIT: &str = "wye.service";
/// Stands in every definition that Wye wrote, 0.2's among them.
const MARK: &str = "Written by wye";
/// The service's open-file limit, soft and hard. Each client connection
/// takes a file descriptor, and so does its upstream connection while a
/// request is in flight: about twice the open connections, which are at
/// most twice `server.max_concurrent_requests` (20,000 by default). Without
/// it, launchd starts the service with 256 and systemd with 1024. launchd
/// sets it even above `kern.maxfilesperproc` (122,880 on a 2026 Mac), which
/// still caps what the process opens; systemd's default hard limit is
/// 524,288.
const OPEN_FILES: u32 = 65_536;

/// Commands to run, each as program and arguments.
pub(super) type Commands = Vec<Vec<String>>;

/// The service manager of this operating system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Manager {
    /// launchd, on macOS: a LaunchAgent.
    Launchd,
    /// systemd, on Linux: a user unit.
    Systemd,
}

impl Manager {
    /// This system's manager.
    pub fn here() -> Result<Self, String> {
        if cfg!(target_os = "macos") {
            Ok(Self::Launchd)
        } else if cfg!(target_os = "linux") {
            Ok(Self::Systemd)
        } else {
            Err(
                "Wye runs in the background with launchd on macOS and systemd on Linux. \
                 Anywhere else, run `wye serve` under your own service manager"
                    .into(),
            )
        }
    }

    /// Where the definition lives.
    pub fn file(self, user_home: &Path) -> PathBuf {
        match self {
            Self::Launchd => user_home
                .join("Library/LaunchAgents")
                .join(format!("{LABEL}.plist")),
            Self::Systemd => user_home.join(".config/systemd/user").join(UNIT),
        }
    }

    /// How long the service that `definition` made may take to stop, in
    /// seconds; `None` if Wye didn't write it.
    pub(super) fn stop_secs(self, definition: &str) -> Option<u64> {
        let (before, after) = match self {
            Self::Launchd => ("<key>ExitTimeOut</key><integer>", "</integer>"),
            Self::Systemd => ("\nTimeoutStopSec=", "\n"),
        };
        let (_, rest) = definition
            .split_once(MARK)
            .and_then(|(_, rest)| rest.split_once(before))?;
        rest.split_once(after)?.0.parse().ok()
    }

    /// The commands that start the service from the definition in `file`,
    /// whether it runs or not.
    pub(super) fn start(self, uid: &str, file: &Path) -> Commands {
        match self {
            Self::Launchd => {
                let mut commands = self.stop(uid);
                commands.push(command(&[
                    "launchctl",
                    "bootstrap",
                    &format!("gui/{uid}"),
                    &file.display().to_string(),
                ]));
                commands
            }
            Self::Systemd => vec![
                command(&["systemctl", "--user", "daemon-reload"]),
                command(&["systemctl", "--user", "enable", UNIT]),
                command(&["systemctl", "--user", "restart", UNIT]),
            ],
        }
    }

    /// The commands that stop the service and keep it from starting again.
    pub(super) fn stop(self, uid: &str) -> Commands {
        vec![match self {
            Self::Launchd => command(&["launchctl", "bootout", &format!("gui/{uid}/{LABEL}")]),
            Self::Systemd => command(&["systemctl", "--user", "disable", "--now", UNIT]),
        }]
    }
}

fn command(words: &[&str]) -> Vec<String> {
    words.iter().map(|&word| word.to_owned()).collect()
}

/// The service: `wye serve`, without a flag. So it has the same files as
/// every other command, and `wye start` has nothing to keep in step.
#[derive(Debug, Clone)]
pub struct Definition {
    /// The wye it runs.
    pub program: PathBuf,
    /// `$WYE_HOME`, if it is set.
    pub wye_home: Option<PathBuf>,
    /// The variables that name the proxy, if there is one.
    pub proxy: Vec<(&'static str, String)>,
    /// The message log, where its stderr is appended. Its stdout goes there
    /// too: it writes nothing there, and what it ever did would be a message
    /// worth keeping beside the others.
    pub messages: PathBuf,
    /// How long the manager waits for it to stop, in seconds.
    pub stop_secs: u64,
}

impl Definition {
    /// The definition in `manager`'s words.
    pub fn text(&self, manager: Manager) -> Result<String, String> {
        let text = |path: &Path| {
            path.to_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("{} is not valid UTF-8", path.display()))
        };
        let program = text(&self.program)?;
        let messages = text(&self.messages)?;
        let wye_home = self.wye_home.as_deref().map(text).transpose()?;
        let wye_home = wye_home.map(|home| ("WYE_HOME", home));
        let variables = wye_home.iter().chain(&self.proxy);
        let stop_secs = self.stop_secs;
        Ok(match manager {
            Manager::Launchd => {
                let (program, messages) = (xml(&program), xml(&messages));
                let variables: String = variables
                    .map(|(name, value)| {
                        let value = xml(value);
                        format!("\x20   <key>{name}</key><string>{value}</string>\n")
                    })
                    .collect();
                format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
                     <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
                     \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
                     <!-- {MARK} start; wye stop removes it. -->\n\
                     <plist version=\"1.0\">\n<dict>\n\
                     \x20 <key>Label</key><string>{LABEL}</string>\n\
                     \x20 <key>ProgramArguments</key>\n\x20 <array>\n\
                     \x20   <string>{program}</string>\n\x20   <string>serve</string>\n\
                     \x20 </array>\n\
                     \x20 <key>EnvironmentVariables</key>\n\x20 <dict>\n{variables}\x20 </dict>\n\
                     \x20 <key>RunAtLoad</key><true/>\n\x20 <key>KeepAlive</key><true/>\n\
                     \x20 <key>StandardOutPath</key><string>{messages}</string>\n\
                     \x20 <key>StandardErrorPath</key><string>{messages}</string>\n\
                     \x20 <key>ExitTimeOut</key><integer>{stop_secs}</integer>\n\
                     \x20 <key>SoftResourceLimits</key>\n\x20 <dict>\n\
                     \x20   <key>NumberOfFiles</key><integer>{OPEN_FILES}</integer>\n\x20 </dict>\n\
                     \x20 <key>HardResourceLimits</key>\n\x20 <dict>\n\
                     \x20   <key>NumberOfFiles</key><integer>{OPEN_FILES}</integer>\n\x20 </dict>\n\
                     </dict>\n</plist>\n"
                )
            }
            Manager::Systemd => {
                // It splits a line at spaces, reads quotes, and replaces what
                // follows a `$` or a `%`; only the last can be written twice.
                let word = |path: String| {
                    if path.contains(|c: char| c.is_whitespace() || "\"'\\$".contains(c)) {
                        return Err(format!(
                            "{path}: a path with spaces, quotes, or $; systemd needs one without"
                        ));
                    }
                    Ok(path.replace('%', "%%"))
                };
                let (program, messages) = (word(program)?, word(messages)?);
                // Here it takes any value, in quotes.
                let variables: String = variables
                    .map(|(name, value)| {
                        let value = value.replace('\\', "\\\\").replace('"', "\\\"");
                        format!("Environment=\"{name}={}\"\n", value.replace('%', "%%"))
                    })
                    .collect();
                // It gives up after 5 starts within 10 seconds. Without
                // `RestartSec`, a gateway that can't start yet, such as one
                // whose port is still in use, has those in one second.
                format!(
                    "# {MARK} start; wye stop removes it.\n\
                     [Unit]\nDescription=Wye gateway\n\n\
                     [Service]\nExecStart={program} serve\n{variables}\
                     Restart=on-failure\nRestartSec=5\n\
                     StandardOutput=append:{messages}\nStandardError=append:{messages}\n\
                     TimeoutStopSec={stop_secs}\nLimitNOFILE={OPEN_FILES}\n\n\
                     [Install]\nWantedBy=default.target\n"
                )
            }
        })
    }
}

/// `text` escaped for a plist's `<string>`.
fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn definition(home: &str) -> Definition {
        Definition {
            program: format!("{home}/.local/bin/wye").into(),
            wye_home: None,
            proxy: Vec::new(),
            messages: format!("{home}/.wye/wye.log").into(),
            stop_secs: 35,
        }
    }

    /// One whose password has whatever a manager could read as its own.
    fn odd_proxy() -> Vec<(&'static str, String)> {
        vec![
            (
                "HTTPS_PROXY",
                "http://a%40b:<$x'\"\\>&@proxy.example".into(),
            ),
            ("NO_PROXY", "a.example,.b.example".into()),
        ]
    }

    #[test]
    fn launchd_gets_a_plist() {
        let plist = definition("/Users/a&b").text(Manager::Launchd).unwrap();
        for part in [
            "<!-- Written by wye start; wye stop removes it. -->\n",
            "  <array>\n    <string>/Users/a&amp;b/.local/bin/wye</string>\n    \
             <string>serve</string>\n  </array>\n",
            "  <key>EnvironmentVariables</key>\n  <dict>\n  </dict>\n",
            "<key>StandardOutPath</key><string>/Users/a&amp;b/.wye/wye.log</string>\n",
            "<key>StandardErrorPath</key><string>/Users/a&amp;b/.wye/wye.log</string>\n",
            "<key>ExitTimeOut</key><integer>35</integer>\n",
            // Room for a client and an upstream connection per open connection.
            "<key>SoftResourceLimits</key>\n  <dict>\n    \
             <key>NumberOfFiles</key><integer>65536</integer>\n  </dict>\n",
            "<key>HardResourceLimits</key>\n  <dict>\n    \
             <key>NumberOfFiles</key><integer>65536</integer>\n  </dict>\n",
        ] {
            assert!(plist.contains(part), "{part}---\n{plist}");
        }
        let moved = Definition {
            wye_home: Some("/srv/<wye>".into()),
            proxy: odd_proxy(),
            ..definition("/Users/a")
        };
        let plist = moved.text(Manager::Launchd).unwrap();
        let variables = "  <key>EnvironmentVariables</key>\n  <dict>\n    \
             <key>WYE_HOME</key><string>/srv/&lt;wye&gt;</string>\n    \
             <key>HTTPS_PROXY</key>\
             <string>http://a%40b:&lt;$x'\"\\&gt;&amp;@proxy.example</string>\n    \
             <key>NO_PROXY</key><string>a.example,.b.example</string>\n  </dict>\n";
        assert!(plist.contains(variables), "{plist}");
    }

    #[test]
    fn systemd_gets_a_unit() {
        let moved = Definition {
            wye_home: Some("/srv/wye".into()),
            proxy: odd_proxy(),
            ..definition("/home/a%b")
        };
        assert_eq!(
            moved.text(Manager::Systemd).unwrap(),
            "# Written by wye start; wye stop removes it.\n\
             [Unit]\nDescription=Wye gateway\n\n\
             [Service]\nExecStart=/home/a%%b/.local/bin/wye serve\n\
             Environment=\"WYE_HOME=/srv/wye\"\n\
             Environment=\"HTTPS_PROXY=http://a%%40b:<$x'\\\"\\\\>&@proxy.example\"\n\
             Environment=\"NO_PROXY=a.example,.b.example\"\n\
             Restart=on-failure\nRestartSec=5\n\
             StandardOutput=append:/home/a%%b/.wye/wye.log\n\
             StandardError=append:/home/a%%b/.wye/wye.log\n\
             TimeoutStopSec=35\nLimitNOFILE=65536\n\n\
             [Install]\nWantedBy=default.target\n"
        );
        for odd in [
            "/home/a b",
            "/home/o'brien",
            "/home/a$b",
            "/home/a\"b",
            "/home/a\\b",
        ] {
            let error = definition(odd).text(Manager::Systemd).unwrap_err();
            assert!(error.contains("spaces, quotes, or $"), "{error}");
        }
    }

    /// Only a definition that Wye wrote is replaced or removed.
    #[test]
    fn a_definition_of_wyes_is_known_by_its_mark() {
        for manager in [Manager::Launchd, Manager::Systemd] {
            let ours = definition("/home/a").text(manager).unwrap();
            assert_eq!(manager.stop_secs(&ours), Some(35), "{ours}");
            let of_0_2 = ours.replace("wye start; wye stop removes it", "wye service install");
            assert_eq!(manager.stop_secs(&of_0_2), Some(35), "{of_0_2}");
            let foreign = ours.replace(MARK, "Mine");
            assert_eq!(manager.stop_secs(&foreign), None, "{foreign}");
        }
    }
}
