//! Command-line parsing. Anything unrecognised or malformed is refused with a message,
//! never defaulted.

pub const DEFAULT_RATE: u32 = 30;
pub const DEFAULT_SOURCE: &str = "default";

#[derive(Debug, PartialEq, Eq)]
pub struct Config {
    pub once: bool,
    pub list: bool,
    pub simulate: bool,
    pub device: Option<String>,
    pub rate: u32,
    pub source: String,
    pub bus: Option<String>,
    pub help: bool,
}

const HELP: &str =
    "cog-gamepad-in: read a HID joystick or gamepad (gilrs) and publish gamepad.frame.v1

usage: cog-gamepad-in [--once] [--list] [--device NAME_OR_UUID] [--rate HZ]
                      [--source ID] [--bus SOCKET] [--simulate]

  --once      print one frame and exit
  --list      print the connected devices and exit
  --device    only use a device whose name or uuid contains this text
  --rate      polls per second, 1..=250 (default 30)
  --source    source id on the bus: input.gamepad.frame/<source> (default \"default\")
  --bus       cogbus socket (Unix only; default $WEFTOS_COGBUS; none means stdout only)
  --simulate  synthetic sticks, marked simulated, no hardware needed

console examples: --help, --once --simulate, --list --simulate, --once, --list
";

/// The text printed for `--help`.
pub fn help_text() -> &'static str {
    HELP
}

fn valid_source(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

pub fn parse_args(args: &[String], env_bus: Option<String>) -> Result<Config, String> {
    let mut c = Config {
        once: false,
        list: false,
        simulate: false,
        device: None,
        rate: DEFAULT_RATE,
        source: DEFAULT_SOURCE.into(),
        bus: env_bus.filter(|s| !s.is_empty()),
        help: false,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--help" | "-h" => c.help = true,
            "--once" => c.once = true,
            "--list" => c.list = true,
            "--simulate" => c.simulate = true,
            "--device" => {
                let v = value()?;
                if v.trim().is_empty() {
                    return Err("--device must not be empty".into());
                }
                c.device = Some(v);
            }
            "--rate" => {
                let v = value()?;
                c.rate = v
                    .parse()
                    .ok()
                    .filter(|n| (1..=250).contains(n))
                    .ok_or(format!("--rate must be an integer 1..=250, got {v:?}"))?;
            }
            "--source" => {
                let v = value()?;
                if !valid_source(&v) {
                    return Err(format!(
                        "--source must be 1..=64 characters of letters, digits, '.', '_' or '-', got {v:?}"
                    ));
                }
                c.source = v;
            }
            "--bus" => {
                let v = value()?;
                if cfg!(not(all(unix, not(target_arch = "wasm32")))) {
                    return Err(
                        "--bus is not available on this platform; frames go to stdout".into(),
                    );
                }
                c.bus = Some(v).filter(|s| !s.is_empty());
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(a: &[&str]) -> Result<Config, String> {
        parse_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>(), None)
    }

    #[test]
    fn help_text_names_every_option() {
        for o in [
            "--once",
            "--list",
            "--device",
            "--rate",
            "--source",
            "--bus",
            "--simulate",
        ] {
            assert!(help_text().contains(o), "{o}");
        }
    }

    #[test]
    fn defaults() {
        let c = p(&[]).unwrap();
        assert_eq!(c.rate, 30);
        assert_eq!(c.source, "default");
        assert!(!c.once && !c.list && !c.simulate && c.device.is_none() && c.bus.is_none());
    }

    #[test]
    fn flags_parse() {
        let c = p(&[
            "--once",
            "--simulate",
            "--device",
            "t8l",
            "--rate",
            "100",
            "--source",
            "pad.1",
        ])
        .unwrap();
        assert!(c.once && c.simulate);
        assert_eq!(c.device.as_deref(), Some("t8l"));
        assert_eq!(c.rate, 100);
        assert_eq!(c.source, "pad.1");
    }

    #[test]
    fn unknown_and_malformed_are_refused() {
        assert!(p(&["--exec", "sh"])
            .unwrap_err()
            .contains("unknown argument"));
        assert!(p(&["--rate", "0"]).is_err());
        assert!(p(&["--rate", "251"]).is_err());
        assert!(p(&["--rate", "fast"]).is_err());
        assert!(p(&["--rate"]).unwrap_err().contains("needs a value"));
        assert!(p(&["--device", " "]).is_err());
        assert!(p(&["--source", "a/b"]).is_err());
        assert!(p(&["--source", ""]).is_err());
    }

    #[test]
    fn env_bus_is_used_and_empty_means_none() {
        let a: Vec<String> = vec![];
        assert_eq!(
            parse_args(&a, Some("/run/bus".into()))
                .unwrap()
                .bus
                .as_deref(),
            Some("/run/bus")
        );
        assert_eq!(parse_args(&a, Some(String::new())).unwrap().bus, None);
    }

    #[cfg(not(all(unix, not(target_arch = "wasm32"))))]
    #[test]
    fn bus_flag_is_refused_without_unix() {
        assert!(p(&["--bus", "/x"]).is_err());
    }
}
