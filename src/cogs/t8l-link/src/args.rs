//! Command-line parsing and the checks that keep a device path or a baud rate from becoming
//! anything but a serial port at a known speed. The device is never passed to a shell.

/// The vendor page's rate. 420000 is tried first on Windows (spec "Serial settings").
pub const BAUD_DEFAULT: u32 = 460_800;
pub const BAUD_WINDOWS_FIRST: u32 = 420_000;
const BAUDS: [u32; 2] = [BAUD_WINDOWS_FIRST, BAUD_DEFAULT];
const DEFAULT_NAME: &str = "t8l0";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub once: bool,
    pub simulate: bool,
    pub device: Option<String>,
    pub baud: Option<u32>,
    /// Source id on the cogbus topics (`radio.t8l.state/<name>`).
    pub name: String,
    pub bus: Option<String>,
}

/// `windows` selects the device-path rule; the binary passes `cfg!(windows)`.
pub fn parse_args(
    args: &[String],
    windows: bool,
    env_bus: Option<String>,
) -> Result<Config, String> {
    let mut cfg = Config {
        once: false,
        simulate: false,
        device: None,
        baud: None,
        name: DEFAULT_NAME.into(),
        bus: None,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--once" => cfg.once = true,
            "--simulate" => cfg.simulate = true,
            "--device" => {
                let v = value()?;
                validate_device(&v, windows)?;
                cfg.device = Some(v);
            }
            "--baud" => {
                let v = value()?;
                cfg.baud = Some(
                    v.parse()
                        .ok()
                        .filter(|b| BAUDS.contains(b))
                        .ok_or(format!("--baud must be one of {BAUDS:?}, got {v:?}"))?,
                );
            }
            "--name" => {
                let v = value()?;
                validate_name(&v)?;
                cfg.name = v;
            }
            "--bus" => {
                let v = value()?;
                if v.is_empty() || v.len() > 4096 || v.contains('\0') {
                    return Err(format!("--bus must be a socket path, got {v:?}"));
                }
                cfg.bus = Some(v);
            }
            other => return Err(format!("unknown argument {other:?} (see --help)")),
        }
    }
    if cfg.bus.is_none() {
        cfg.bus = env_bus.filter(|b| !b.is_empty());
    }
    if cfg.bus.is_some() && windows {
        return Err(
            "the cogbus is a Unix socket and does not exist on Windows; use stdin and stdout"
                .into(),
        );
    }
    if cfg.simulate && (cfg.device.is_some() || cfg.baud.is_some()) {
        return Err("--simulate takes no --device or --baud".into());
    }
    if !cfg.simulate && cfg.device.is_none() {
        return Err("--device is required (for example /dev/ttyACM0, /dev/cu.usbmodemXXXX or COM3), or use --simulate".into());
    }
    Ok(cfg)
}

/// Windows: `COM1`..`COM999`, optionally with the `\\.\` prefix. Elsewhere: a path under
/// `/dev/` with no traversal and only printable ASCII.
pub fn validate_device(path: &str, windows: bool) -> Result<(), String> {
    let ok = if windows {
        let name = path.strip_prefix(r"\\.\").unwrap_or(path);
        let digits = name.get(3..).unwrap_or("");
        name.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("COM"))
            && (1..=3).contains(&digits.len())
            && digits.bytes().all(|b| b.is_ascii_digit())
            && !digits.starts_with('0')
    } else {
        path.starts_with("/dev/")
            && path.len() <= 128
            && !path.split('/').any(|c| c == "..")
            && path.bytes().all(|b| b.is_ascii_graphic())
    };
    if ok {
        Ok(())
    } else if windows {
        Err(format!("--device must be COM1..COM999, got {path:?}"))
    } else {
        Err(format!("--device must be a path under /dev/, got {path:?}"))
    }
}

fn validate_name(name: &str) -> Result<(), String> {
    let ok = (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if ok {
        Ok(())
    } else {
        Err(format!(
            "--name must be 1..=32 letters, digits, '-' or '_', got {name:?}"
        ))
    }
}

/// The baud rates to try, in order. An explicit `--baud` is the only one tried. Otherwise
/// Windows tries 420000 and falls back to 460800 (the page's behaviour); elsewhere 460800.
pub fn baud_plan(explicit: Option<u32>, windows: bool) -> Vec<u32> {
    match (explicit, windows) {
        (Some(b), _) => vec![b],
        (None, true) => vec![BAUD_WINDOWS_FIRST, BAUD_DEFAULT],
        (None, false) => vec![BAUD_DEFAULT],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &[&str]) -> Vec<String> {
        s.iter().map(|s| s.to_string()).collect()
    }

    fn parse(s: &[&str]) -> Result<Config, String> {
        parse_args(&args(s), false, None)
    }

    #[test]
    fn device_rules_per_platform() {
        for ok in [
            "/dev/ttyACM0",
            "/dev/cu.usbmodem14101",
            "/dev/serial/by-id/usb-RadioMaster_T8L-if00",
        ] {
            assert!(validate_device(ok, false).is_ok(), "{ok}");
        }
        for bad in [
            "/etc/hosts",
            "/dev/../etc/passwd",
            "/dev/tty; rm -rf /",
            "ttyACM0",
            "",
            "/dev/tty ACM",
            "COM3",
        ] {
            assert!(validate_device(bad, false).is_err(), "{bad}");
        }
        for ok in ["COM3", "com12", "COM999", r"\\.\COM12"] {
            assert!(validate_device(ok, true).is_ok(), "{ok}");
        }
        for bad in [
            "COM",
            "COM0",
            "COM1000",
            "COMx",
            "/dev/ttyACM0",
            r"\\.\PIPE\x",
            "COM3 & calc",
            "COM3\0",
            "LPT1",
            "",
        ] {
            assert!(validate_device(bad, true).is_err(), "{bad}");
        }
    }

    #[test]
    fn baud_is_limited_to_the_two_rates_the_spec_names() {
        assert_eq!(
            parse(&["--device", "/dev/ttyACM0", "--baud", "420000"])
                .unwrap()
                .baud,
            Some(420_000)
        );
        for bad in ["9600", "115200", "abc", "-1", "460801"] {
            assert!(
                parse(&["--device", "/dev/ttyACM0", "--baud", bad]).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn baud_plan_follows_the_vendor_page() {
        assert_eq!(baud_plan(None, true), [420_000, 460_800]);
        assert_eq!(baud_plan(None, false), [460_800]);
        assert_eq!(baud_plan(Some(460_800), true), [460_800]);
    }

    #[test]
    fn a_device_or_simulate_is_required_and_they_are_exclusive() {
        assert!(parse(&["--once"]).is_err());
        assert!(parse(&["--simulate"]).is_ok());
        assert!(parse(&["--simulate", "--device", "/dev/ttyACM0"]).is_err());
        assert!(parse(&["--simulate", "--baud", "460800"]).is_err());
    }

    #[test]
    fn unknown_and_valueless_arguments_are_refused() {
        assert!(parse(&["--simulate", "--exec", "sh"]).is_err());
        assert!(parse(&["--device"]).is_err());
        assert!(parse(&["--simulate", "--name", "a b"]).is_err());
        assert!(parse(&["--simulate", "--name", ""]).is_err());
    }

    #[test]
    fn the_bus_comes_from_the_flag_or_the_environment_and_never_on_windows() {
        let a = args(&["--simulate"]);
        assert_eq!(
            parse_args(&a, false, Some("/run/cogbus.sock".into()))
                .unwrap()
                .bus
                .as_deref(),
            Some("/run/cogbus.sock")
        );
        assert_eq!(
            parse_args(&a, false, Some(String::new())).unwrap().bus,
            None
        );
        assert!(parse_args(&a, true, Some("/run/cogbus.sock".into())).is_err());
        assert!(parse_args(&args(&["--simulate", "--bus", "x"]), true, None).is_err());
        assert!(parse_args(&a, true, None).is_ok());
    }
}
