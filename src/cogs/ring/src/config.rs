//! Command line of the ring cog.
//!
//! One binary, three modes. Which topics it reads and writes are arguments, because the
//! cog sits in front of (or behind) another cog whose topics it does not know in advance.
//! The cog.toml packed for one placement must declare the same topics (see its header).

use std::time::Duration;

use cog_ring_core::WhenFull;

/// Where the ring takes its messages from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// Owns an external endpoint: newline-delimited JSON over TCP on `listen`, acked after
    /// the fsync.
    Intake {
        /// `HOST:PORT`.
        listen: String,
    },
    /// Subscribes to an upstream topic and holds what it reads for the protected cog.
    Relay {
        /// Topic read.
        input: Filter,
    },
    /// Subscribes to the protected cog's output and re-serves it downstream.
    Output {
        /// Topic read.
        input: Filter,
    },
}

impl Mode {
    /// The mode's name, as given on the command line.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Intake { .. } => "intake",
            Self::Relay { .. } => "relay",
            Self::Output { .. } => "output",
        }
    }
}

/// `<kind>/<source>` or `<kind>/*`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    /// Topic kind.
    pub kind: String,
    /// One source, or `None` for every source of the kind.
    pub source: Option<String>,
}

impl Filter {
    /// Parses `kind/source` or `kind/*`.
    ///
    /// # Errors
    /// When either part is not a valid name.
    pub fn parse(s: &str) -> Result<Self, String> {
        let (kind, source) = s
            .split_once('/')
            .ok_or_else(|| format!("{s:?} is not <kind>/<source> or <kind>/*"))?;
        check_kind(kind)?;
        let source = if source == "*" {
            None
        } else {
            check_source(source)?;
            Some(source.to_owned())
        };
        Ok(Self {
            kind: kind.to_owned(),
            source,
        })
    }

    /// The bus form, `kind/source` or `kind/*`.
    #[must_use]
    pub fn topic(&self) -> String {
        format!("{}/{}", self.kind, self.source.as_deref().unwrap_or("*"))
    }
}

/// A topic kind: 1 to 64 of lowercase ASCII letters, digits, `.`, `_` and `-`.
///
/// # Errors
/// When `s` is not one.
pub fn check_kind(s: &str) -> Result<(), String> {
    let ok = !s.is_empty()
        && s.len() <= 64
        && s.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        });
    if ok {
        Ok(())
    } else {
        Err(format!("topic kind {s:?}: use 1-64 of a-z 0-9 . _ -"))
    }
}

/// A source id: 1 to 64 of ASCII letters, digits, `.`, `_` and `-`.
///
/// # Errors
/// When `s` is not one.
pub fn check_source(s: &str) -> Result<(), String> {
    let ok = !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(format!("source id {s:?}: use 1-64 of A-Z a-z 0-9 . _ -"))
    }
}

/// A full run configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// Where messages come from.
    pub mode: Mode,
    /// Kind of the topic the ring publishes.
    pub out_kind: String,
    /// Source id it publishes under; `None` keeps each message's own source id.
    pub out_source: Option<String>,
    /// Schema of the messages, read and published unchanged.
    pub schema: String,
    /// Ring directory.
    pub dir: String,
    /// Slot files.
    pub slots: usize,
    /// KiB per slot file.
    pub slot_kib: u64,
    /// Policy when every slot holds undelivered messages.
    pub when_full: WhenFull,
    /// Readers the out topic needs before the ring publishes.
    pub min_readers: usize,
    /// Topics further down the chain that must also have a reader.
    pub require: Vec<Filter>,
    /// How long a published message stays replayable before the cursor passes it.
    pub hold: Duration,
    /// How often reader counts are read from the broker.
    pub poll: Duration,
    /// Most messages published per tick.
    pub batch: usize,
    /// Intake: JSON field whose string value becomes the source id.
    pub key_field: Option<String>,
    /// Cogbus socket.
    pub bus: Option<String>,
    /// Seconds between health lines (stdout and `telemetry/<name>`).
    pub interval: Duration,
    /// Source id of the ring's own `telemetry` readings.
    pub name: String,
}

/// What the command line asks for.
#[derive(Debug, PartialEq)]
pub enum Command {
    /// Print the usage.
    Help,
    /// Print the version.
    Version,
    /// Print the cog.toml this binary was built with.
    Manifest,
    /// Print one health line for the ring in `dir` and exit.
    Once {
        /// Ring directory; empty when none is configured.
        dir: String,
    },
    /// Run.
    Run(Box<Config>),
}

/// The usage text.
pub const HELP: &str = "cog-ring: durable buffer in front of or behind another cog\n\
\n\
usage: cog-ring --mode intake|relay|output --out KIND[/SOURCE] --schema SCHEMA [--dir DIR]\n\
                [--listen HOST:PORT] [--in KIND/SOURCE|KIND/*] [--key-field FIELD]\n\
                [--slots N] [--slot-kib N] [--when-full backpressure|drop-oldest]\n\
                [--min-readers N] [--require KIND/SOURCE ...] [--hold-ms MS] [--poll-ms MS]\n\
                [--batch N] [--interval S] [--name ID] [--bus SOCKET]\n\
       cog-ring --once [--dir DIR] | --version | --manifest\n\
\n\
  intake   own the TCP endpoint: one JSON object per line, answered 'ok <seq>' once on disk,\n\
           'busy' when full, 'bad' when not JSON. --listen is required and has no default:\n\
           the endpoint and its authentication come from the placement\n\
  relay    read --in from the bus and hold it for the cog that reads --out\n\
  output   read the protected cog's output (--in) and re-serve it on --out\n\
\n\
--dir defaults to $COGNITUM_COG_DATA_DIR/ring. --once prints one health line and exits 0\n\
when a running ring holds the directory, 1 otherwise.\n\
\n\
The ring publishes only while --out (and every --require topic) has --min-readers readers,\n\
and replays from its durable cursor when a reader drops or the ring restarts.\n";

/// The usage text, for `--help`.
#[must_use]
pub fn help_text() -> &'static str {
    HELP
}

fn num<T>(flag: &str, v: &str, min: T, max: T) -> Result<T, String>
where
    T: std::str::FromStr + PartialOrd + std::fmt::Display + Copy,
{
    let n: T = v
        .parse()
        .map_err(|_| format!("{flag} needs a whole number, got {v:?}"))?;
    if n < min || n > max {
        return Err(format!("{flag} must be {min} to {max}, got {n}"));
    }
    Ok(n)
}

/// The environment the command line falls back on.
#[derive(Debug, Clone, Default)]
pub struct Env {
    /// `WEFTOS_COGBUS`: the bus socket.
    pub bus: Option<String>,
    /// `COGNITUM_COG_DATA_DIR`: the cog's data directory; the ring lives in `ring/` under it.
    pub data_dir: Option<String>,
}

/// Parses the arguments (without the program name).
///
/// # Errors
/// A message naming the bad flag or combination.
pub fn parse_args(args: &[String], env: Env) -> Result<Command, String> {
    let mut mode = None::<String>;
    let (mut out, mut input, mut listen) = (None::<String>, None::<String>, None::<String>);
    let (mut schema, mut dir, mut key_field) = (None::<String>, None::<String>, None::<String>);
    let mut c = Config {
        mode: Mode::Intake {
            listen: String::new(),
        },
        out_kind: String::new(),
        out_source: None,
        schema: String::new(),
        dir: String::new(),
        slots: 8,
        slot_kib: 1024,
        when_full: WhenFull::Backpressure,
        min_readers: 1,
        require: Vec::new(),
        hold: Duration::from_millis(2000),
        poll: Duration::from_millis(100),
        batch: 64,
        key_field: None,
        bus: env.bus.filter(|s| !s.is_empty()),
        interval: Duration::from_secs(5),
        name: "ring0".to_owned(),
    };
    let mut when_full_set = false;
    let mut once = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = |flag: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match a.as_str() {
            "--help" | "-h" => return Ok(Command::Help),
            "--version" => return Ok(Command::Version),
            "--manifest" => return Ok(Command::Manifest),
            "--once" => once = true,
            "--interval" => {
                c.interval =
                    Duration::from_secs(num("--interval", &value("--interval")?, 1, 3600)?);
            }
            "--name" => {
                let n = value("--name")?;
                check_source(&n)?;
                c.name = n;
            }
            "--mode" => mode = Some(value("--mode")?),
            "--out" => out = Some(value("--out")?),
            "--in" => input = Some(value("--in")?).filter(|v| !v.is_empty()),
            "--listen" => listen = Some(value("--listen")?).filter(|v| !v.is_empty()),
            "--schema" => schema = Some(value("--schema")?),
            "--dir" => dir = Some(value("--dir")?),
            "--key-field" => key_field = Some(value("--key-field")?).filter(|v| !v.is_empty()),
            "--bus" => c.bus = Some(value("--bus")?).filter(|s| !s.is_empty()),
            "--slots" => c.slots = num("--slots", &value("--slots")?, 2, 4096)?,
            "--slot-kib" => c.slot_kib = num("--slot-kib", &value("--slot-kib")?, 4, 1 << 20)?,
            "--min-readers" => {
                c.min_readers = num("--min-readers", &value("--min-readers")?, 1, 1024)?;
            }
            "--hold-ms" => {
                c.hold =
                    Duration::from_millis(num("--hold-ms", &value("--hold-ms")?, 0, 3_600_000)?);
            }
            "--poll-ms" => {
                c.poll = Duration::from_millis(num("--poll-ms", &value("--poll-ms")?, 10, 60_000)?);
            }
            "--batch" => c.batch = num("--batch", &value("--batch")?, 1, 4096)?,
            "--require" => {
                let v = value("--require")?;
                if !v.is_empty() {
                    c.require.push(Filter::parse(&v)?);
                }
            }
            "--when-full" => {
                when_full_set = true;
                c.when_full = match value("--when-full")?.as_str() {
                    "backpressure" => WhenFull::Backpressure,
                    "drop-oldest" => WhenFull::DropOldest,
                    other => return Err(format!("--when-full: unknown policy {other:?}")),
                };
            }
            other => return Err(format!("unknown argument {other:?} (try --help)")),
        }
    }
    let dir = match dir {
        Some(d) => d,
        None => match env.data_dir.filter(|d| !d.is_empty()) {
            Some(d) => format!("{}/ring", d.trim_end_matches('/')),
            // A health check with no ring configured has nothing to look at: it reports
            // `no_source` (an empty directory), as the other cogs do.
            None if once => return Ok(Command::Once { dir: String::new() }),
            None => return Err("--dir is required (or COGNITUM_COG_DATA_DIR)".into()),
        },
    };
    if dir.is_empty() {
        return Err("--dir must not be empty".into());
    }
    if once {
        return Ok(Command::Once { dir });
    }
    c.dir = dir;
    let schema = schema.ok_or("--schema is required")?;
    check_kind(&schema).map_err(|_| format!("--schema {schema:?} is not a schema id"))?;
    c.schema = schema;
    let out = out.ok_or("--out is required")?;
    match out.split_once('/') {
        Some((k, s)) => {
            check_kind(k)?;
            check_source(s)?;
            c.out_kind = k.to_owned();
            c.out_source = Some(s.to_owned());
        }
        None => {
            check_kind(&out)?;
            c.out_kind = out;
        }
    }
    c.mode = match mode.as_deref().ok_or("--mode is required")? {
        "intake" => {
            if input.is_some() {
                return Err("--in is for relay and output; intake uses --listen".into());
            }
            Mode::Intake {
                listen: listen.ok_or(
                    "intake has no endpoint: --listen HOST:PORT must be supplied by the placement \
                     config (this cog binds no default address)",
                )?,
            }
        }
        m @ ("relay" | "output") => {
            if key_field.is_some() {
                return Err(format!("{m} reads the bus; --key-field is for intake"));
            }
            let input = Filter::parse(&input.ok_or_else(|| format!("{m} needs --in"))?)?;
            if input.kind == c.out_kind {
                return Err(format!(
                    "--in and --out share the kind {:?}: a reader of {}/* would get both",
                    input.kind, input.kind
                ));
            }
            if m == "relay" {
                Mode::Relay { input }
            } else {
                Mode::Output { input }
            }
        }
        other => return Err(format!("--mode: unknown mode {other:?}")),
    };
    if let Some(f) = &key_field
        && (f.is_empty() || f.len() > 64)
    {
        return Err("--key-field must be 1-64 bytes".into());
    }
    c.key_field = key_field;
    if matches!(c.mode, Mode::Intake { .. }) && c.out_source.is_none() && c.key_field.is_none() {
        return Err("intake needs --out KIND/SOURCE or --key-field to name the source".into());
    }
    if !when_full_set && matches!(c.mode, Mode::Output { .. }) {
        // The protected cog publishes whether or not the ring has room; refusing new
        // messages would lose the newest, so an output ring drops its oldest (counted).
        c.when_full = WhenFull::DropOldest;
    }
    if !c.hold.is_zero() && c.hold < c.poll * 4 {
        return Err(format!(
            "--hold-ms ({}) must be at least 4 x --poll-ms ({}): a reader that drops must be \
             seen before the cursor passes what it was sent",
            c.hold.as_millis(),
            c.poll.as_millis()
        ));
    }
    Ok(Command::Run(Box::new(c)))
}
