use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use portable_pty::CommandBuilder;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ShellChoice {
    #[default]
    System,
    Custom,
    Wsl,
    GitBash,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct ShellProfile {
    pub choice: ShellChoice,
    pub executable: PathBuf,
    pub args: Vec<String>,
    pub directory: PathBuf,
    pub environment: BTreeMap<String, String>,
}

impl ShellProfile {
    pub fn available() -> Vec<ShellChoice> {
        let mut choices = vec![ShellChoice::System, ShellChoice::Custom];
        choices.extend(
            [ShellChoice::Wsl, ShellChoice::GitBash]
                .into_iter()
                .filter(|choice| detected_shell(*choice).is_some()),
        );
        choices
    }

    pub fn validate(&self) -> Result<()> {
        self.command(PathBuf::new()).map(|_| ())
    }

    pub(crate) fn command(&self, system_shell: PathBuf) -> Result<(PathBuf, CommandBuilder)> {
        let executable = match self.choice {
            ShellChoice::System => system_shell,
            ShellChoice::Custom => {
                ensure!(
                    is_executable(&self.executable),
                    "The custom shell must be an absolute path to an executable file. Update the profile or open the system shell."
                );
                self.executable.clone()
            }
            choice => detected_shell(choice).context(
                "The selected shell is unavailable. Update the profile or open the system shell.",
            )?,
        };

        let mut command = CommandBuilder::new(&executable);
        // A desktop launcher leaves TERM unset and a terminal launch leaves its own,
        // so shells would think they run in a dumb terminal or in a different one.
        #[cfg(unix)]
        {
            command.env("TERM", "xterm-256color");
            command.env("COLORTERM", "truecolor");
        }
        if !self.directory.as_os_str().is_empty() {
            ensure!(
                self.directory.is_absolute() && self.directory.is_dir(),
                "The shell working directory must be an existing absolute directory."
            );
            command.cwd(&self.directory);
        }
        ensure!(
            self.args.iter().all(|arg| !arg.contains('\0')),
            "Shell arguments cannot contain NUL characters."
        );
        command.args(&self.args);
        for (name, value) in &self.environment {
            ensure!(
                !name.is_empty() && !name.contains(['=', '\0']) && !value.contains('\0'),
                "A shell environment entry has an invalid name or value."
            );
            command.env(name, value);
        }
        Ok((executable, command))
    }
}

fn is_executable(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    path.metadata().is_ok_and(|metadata| {
        if !metadata.is_file() {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            metadata.permissions().mode() & 0o111 != 0
        }
        #[cfg(windows)]
        {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        }
        #[cfg(not(any(windows, unix)))]
        false
    })
}

#[cfg(windows)]
fn detected_shell(choice: ShellChoice) -> Option<PathBuf> {
    use std::env;

    match choice {
        ShellChoice::Wsl => {
            use std::{
                os::windows::process::CommandExt,
                process::{Command, Stdio},
            };
            let system = PathBuf::from(env::var_os("SystemRoot")?).join("System32");
            let wsl = system.join("wsl.exe");
            if !is_executable(&wsl) {
                return None;
            }
            // Windows can ship the launcher even when no distribution is registered.
            let has_distribution = Command::new(system.join("reg.exe"))
                .args([
                    "query",
                    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss",
                    "/v",
                    "DefaultDistribution",
                ])
                .creation_flags(0x0800_0000)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success());
            has_distribution.then_some(wsl)
        }
        ShellChoice::GitBash => ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
            .into_iter()
            .filter_map(env::var_os)
            .map(PathBuf::from)
            .flat_map(|root| {
                [
                    root.join(r"Git\bin\bash.exe"),
                    root.join(r"Programs\Git\bin\bash.exe"),
                ]
            })
            .find(|path| is_executable(path)),
        _ => None,
    }
}

#[cfg(not(windows))]
fn detected_shell(_: ShellChoice) -> Option<PathBuf> {
    None
}

#[cfg(all(unix, test))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn shells_are_told_which_terminal_they_run_in() {
        let term = |profile: &ShellProfile| {
            let (_, command) = profile.command("/bin/sh".into()).unwrap();
            command.get_env("TERM").map(ToOwned::to_owned)
        };
        // Whatever this process inherited, including nothing.
        assert_eq!(
            term(&ShellProfile::default()),
            Some("xterm-256color".into())
        );

        let overridden = ShellProfile {
            environment: BTreeMap::from([("TERM".into(), "vt100".into())]),
            ..Default::default()
        };
        assert_eq!(term(&overridden), Some("vt100".into()));
    }

    #[test]
    fn custom_profile_preserves_paths_arguments_and_environment() {
        let directory =
            std::env::temp_dir().join(format!("SlopSSH Profile {}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&directory).unwrap();
        let executable = directory.join("custom shell");
        symlink("/bin/sh", &executable).unwrap();
        let profile = ShellProfile {
            choice: ShellChoice::Custom,
            executable: executable.clone(),
            directory: directory.clone(),
            args: vec![
                "-c".into(),
                "test \"$PWD\" = \"$EXPECTED\" && test \"$1\" = 'one argument'".into(),
                "fixture".into(),
                "one argument".into(),
            ],
            environment: BTreeMap::from([(
                "EXPECTED".into(),
                directory.to_string_lossy().into_owned(),
            )]),
        };
        let (exit, status) = std::sync::mpsc::channel();
        let terminal = crate::local_terminal::pty::LocalTerminalSession::new(
            &profile,
            80,
            24,
            std::sync::Arc::default(),
            |_| {},
            move |report| {
                let _ = exit.send(report);
            },
        )
        .unwrap();
        let report = status
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        assert_eq!(report.status, Some(0));
        drop(terminal);
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
