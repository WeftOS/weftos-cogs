//! Launching the program a profile names. The program is a fixed absolute path and the
//! arguments are separate strings handed to the operating system directly: nothing goes
//! through a shell. It runs only when the user presses Launch.

use std::fmt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use cog_gamepad_map::profile::Profile;

/// A launch that cannot or did not happen.
#[derive(Debug)]
pub enum LaunchError {
    /// The profile has no `[launch]` table.
    NoLaunch,
    /// The profile breaks a rule (for example a relative program path).
    Invalid(String),
    /// The operating system refused to start the program.
    Spawn {
        program: String,
        source: std::io::Error,
    },
}

impl fmt::Display for LaunchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoLaunch => f.write_str("this profile has no launch command"),
            Self::Invalid(m) => write!(f, "launch command refused: {m}"),
            Self::Spawn { program, source } => write!(f, "could not start {program}: {source}"),
        }
    }
}

impl std::error::Error for LaunchError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Spawn { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// What will be run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchPlan {
    pub program: PathBuf,
    pub args: Vec<String>,
}

impl LaunchPlan {
    /// The plan for a profile's launch command.
    ///
    /// # Errors
    /// [`LaunchError::NoLaunch`] without a launch table; [`LaunchError::Invalid`] when the
    /// profile fails the mapper's validation (an empty or relative program path, too many
    /// arguments).
    pub fn of(profile: &Profile) -> Result<Self, LaunchError> {
        profile
            .validate()
            .map_err(|e| LaunchError::Invalid(e.to_string()))?;
        let l = profile.launch.as_ref().ok_or(LaunchError::NoLaunch)?;
        Ok(Self {
            program: PathBuf::from(&l.program),
            args: l.args.clone(),
        })
    }

    /// The command, without starting it. The arguments are passed one by one.
    #[must_use]
    pub fn command(&self) -> Command {
        let mut c = Command::new(&self.program);
        c.args(&self.args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        c
    }

    /// Start the program and return its process id. The scope does not wait for it; a
    /// reaper thread collects the exit status.
    ///
    /// # Errors
    /// [`LaunchError::Spawn`] when the program cannot be started.
    pub fn run(&self) -> Result<u32, LaunchError> {
        let mut child = self
            .command()
            .spawn()
            .map_err(|source| LaunchError::Spawn {
                program: self.program.display().to_string(),
                source,
            })?;
        let pid = child.id();
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(pid)
    }

    /// The command as one line for display. Display only: it is never parsed or run.
    #[must_use]
    pub fn display(&self) -> String {
        std::iter::once(self.program.display().to_string())
            .chain(self.args.iter().map(|a| format!("{a:?}")))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cog_gamepad_map::profile::Launch;

    fn with_launch(program: &str, args: &[&str]) -> Profile {
        let mut p = Profile::standard();
        p.launch = Some(Launch {
            program: program.into(),
            args: args.iter().map(|s| (*s).to_string()).collect(),
        });
        p
    }

    #[test]
    fn a_profile_without_launch_refuses_with_a_reason() {
        assert!(matches!(
            LaunchPlan::of(&Profile::standard()),
            Err(LaunchError::NoLaunch)
        ));
    }

    #[test]
    fn a_relative_or_empty_program_is_refused() {
        for bad in ["sim.exe", "./sim", "", "  ", "bin/sim"] {
            assert!(
                matches!(
                    LaunchPlan::of(&with_launch(bad, &[])),
                    Err(LaunchError::Invalid(_))
                ),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn arguments_stay_separate_and_shell_text_is_not_interpreted() {
        let plan = LaunchPlan::of(&with_launch(
            "/usr/bin/sim",
            &["--x", "a b", "; rm -rf /", "$(id)"],
        ))
        .expect("valid");
        let cmd = plan.command();
        assert_eq!(cmd.get_program(), "/usr/bin/sim");
        let args: Vec<_> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, ["--x", "a b", "; rm -rf /", "$(id)"]);
    }

    #[test]
    fn a_windows_drive_path_is_accepted_as_absolute() {
        let plan =
            LaunchPlan::of(&with_launch("C:/Sims/sim.exe", &["--fullscreen"])).expect("valid");
        assert_eq!(plan.args, ["--fullscreen"]);
    }

    #[test]
    fn a_program_that_does_not_exist_is_a_spawn_error_not_a_panic() {
        let plan =
            LaunchPlan::of(&with_launch("/nonexistent/definitely-not-here", &[])).expect("valid");
        assert!(matches!(plan.run(), Err(LaunchError::Spawn { .. })));
    }

    #[cfg(unix)]
    #[test]
    fn run_starts_the_program_and_returns_its_pid() {
        let plan = LaunchPlan::of(&with_launch("/usr/bin/true", &[])).expect("valid");
        assert!(plan.run().expect("starts") > 0);
    }

    #[test]
    fn display_quotes_arguments() {
        let plan = LaunchPlan::of(&with_launch("/p", &["a b"])).expect("valid");
        assert_eq!(plan.display(), "/p \"a b\"");
    }
}
