//! Command-line options of `weft-t8l-scope`. Anything unrecognised is refused.

use std::path::PathBuf;

/// What the scope was asked to do at start.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Args {
    /// Start the whole chain on the simulated radio at once.
    pub simulate: bool,
    /// Where the cog binaries are; default: next to this executable.
    pub cogs_dir: Option<PathBuf>,
    /// Where profiles are stored; default: `<config dir>/weftos/gamepad-profiles`.
    pub profiles_dir: Option<PathBuf>,
    /// Start the chain on this serial port at once.
    pub device: Option<String>,
}

/// The result of reading the command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parsed {
    Run(Args),
    Help,
}

/// The `--help` text.
pub const HELP: &str = "weft-t8l-scope: egui scope for the T8L radio cogs

usage: weft-t8l-scope [--simulate | --device PORT] [--cogs-dir DIR] [--profiles-dir DIR]

  --simulate          start the chain on the simulated radio (no hardware)
  --device PORT       start the chain on this serial port (/dev/cu.usbmodem..., COM3)
  --cogs-dir DIR      where cog-t8l-link, cog-gamepad-in, cog-gamepad-map and
                      cog-virtual-pad-out are (default: next to this program)
  --profiles-dir DIR  profile directory (default: <config dir>/weftos/gamepad-profiles)
  --help              this text

Nothing is written to the radio unless you confirm it in the Device tab.";

fn dir_value(flag: &str, v: Option<&String>) -> Result<PathBuf, String> {
    match v {
        Some(s) if !s.is_empty() && !s.contains('\0') => Ok(PathBuf::from(s)),
        Some(_) => Err(format!("{flag} needs a directory path")),
        None => Err(format!("{flag} needs a value")),
    }
}

/// Parse the arguments after the program name.
///
/// # Errors
/// A sentence naming the unknown option, the missing value, or the conflict.
pub fn parse(args: &[String]) -> Result<Parsed, String> {
    let mut out = Args::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--help" | "-h" => return Ok(Parsed::Help),
            "--simulate" => out.simulate = true,
            "--device" => {
                let v = it.next().ok_or("--device needs a value")?;
                if v.is_empty() || v.starts_with('-') || v.contains('\0') {
                    return Err(format!("--device needs a serial port, got {v:?}"));
                }
                out.device = Some(v.clone());
            }
            "--cogs-dir" => out.cogs_dir = Some(dir_value("--cogs-dir", it.next())?),
            "--profiles-dir" => out.profiles_dir = Some(dir_value("--profiles-dir", it.next())?),
            other => return Err(format!("unknown argument {other:?} (see --help)")),
        }
    }
    if out.simulate && out.device.is_some() {
        return Err("--simulate and --device are exclusive".into());
    }
    Ok(Parsed::Run(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(a: &[&str]) -> Result<Parsed, String> {
        parse(&a.iter().map(|s| (*s).to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn no_arguments_is_the_default_run() {
        assert_eq!(p(&[]), Ok(Parsed::Run(Args::default())));
    }

    #[test]
    fn options_are_read() {
        let Ok(Parsed::Run(a)) = p(&["--simulate", "--cogs-dir", "/c", "--profiles-dir", "/p"])
        else {
            panic!("should parse");
        };
        assert!(a.simulate);
        assert_eq!(a.cogs_dir, Some(PathBuf::from("/c")));
        assert_eq!(a.profiles_dir, Some(PathBuf::from("/p")));
        assert_eq!(p(&["--help"]), Ok(Parsed::Help));
    }

    #[test]
    fn unknown_missing_and_conflicting_options_are_refused() {
        assert!(
            p(&["--exec", "sh"])
                .unwrap_err()
                .contains("unknown argument")
        );
        assert!(p(&["--cogs-dir"]).unwrap_err().contains("needs a value"));
        assert!(p(&["--cogs-dir", ""]).is_err());
        assert!(p(&["--device"]).is_err());
        assert!(p(&["--device", "--simulate"]).is_err());
        assert!(
            p(&["--simulate", "--device", "COM3"])
                .unwrap_err()
                .contains("exclusive")
        );
        assert!(p(&["stray"]).is_err());
    }
}
