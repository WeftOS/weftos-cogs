//! Per-game profiles: schema, validation, and the on-disk store (ADR-191).
//!
//! A profile is TOML in `<config dir>/weftos/gamepad-profiles/<name>.toml`. The name comes
//! from the file name, never from the file's content, and is validated before it touches a
//! path. Unknown keys are refused. The launch command is only stored here; nothing in this
//! cog executes it.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;

/// Schema id carried by profile messages and, optionally, by profile files.
pub const SCHEMA: &str = "gamepad.profile.v1";
/// Largest profile file read; a profile is a few hundred bytes.
pub const MAX_PROFILE_BYTES: u64 = 64 * 1024;
const MAX_NAME_LEN: usize = 64;
/// Source indexes above this are certainly a mistake (no HID pad has 256 axes).
const MAX_SOURCE_INDEX: usize = 255;
const MAX_BUTTON_MAPS: usize = 128;
const MAX_ARGS: usize = 64;
const MAX_TEXT: usize = 4096;
const CURVE_RANGE: (f64, f64) = (0.1, 10.0);

/// Why a profile could not be named, read, validated or written.
#[derive(Debug)]
pub enum ProfileError {
    /// The name is not a safe file stem.
    BadName { name: String, reason: &'static str },
    /// No profile file with that name.
    NotFound { name: String },
    /// The file or directory could not be read or written.
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The text is not valid TOML or JSON for the schema (includes unknown keys).
    Parse(String),
    /// The profile parsed but breaks a rule.
    Invalid(String),
}

impl fmt::Display for ProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadName { name, reason } => write!(f, "profile name {name:?} refused: {reason}"),
            Self::NotFound { name } => write!(f, "no profile named {name:?}"),
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Self::Parse(m) => write!(f, "profile does not parse: {m}"),
            Self::Invalid(m) => write!(f, "profile is invalid: {m}"),
        }
    }
}

impl std::error::Error for ProfileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

fn invalid(msg: impl Into<String>) -> ProfileError {
    ProfileError::Invalid(msg.into())
}

/// A profile name that is safe to use as a file stem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileName(String);

impl ProfileName {
    /// Accepts ASCII letters, digits, `-`, `_`, space and an inner `.`.
    ///
    /// # Errors
    /// [`ProfileError::BadName`] for an empty or long name, a path separator, `..`, a
    /// leading dot, a trailing dot or space, any other character, or a Windows device name.
    pub fn new(name: &str) -> Result<Self, ProfileError> {
        let bad = |reason| {
            Err(ProfileError::BadName {
                name: name.chars().take(MAX_NAME_LEN).collect(),
                reason,
            })
        };
        if name.is_empty() {
            return bad("empty");
        }
        if name.len() > MAX_NAME_LEN {
            return bad("longer than 64 bytes");
        }
        if name.contains('/') || name.contains('\\') {
            return bad("contains a path separator");
        }
        if name.contains("..") {
            return bad("contains ..");
        }
        if name.starts_with('.') {
            return bad("starts with a dot");
        }
        if name.ends_with('.') || name.ends_with(' ') {
            return bad("ends with a dot or space");
        }
        if !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b' ' | b'.'))
        {
            return bad("only letters, digits, - _ space and . are allowed");
        }
        let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
        let reserved = ["CON", "PRN", "AUX", "NUL"];
        let numbered = ["COM", "LPT"];
        if reserved.contains(&stem.as_str())
            || numbered.iter().any(|p| {
                stem.strip_prefix(p).is_some_and(|d| {
                    d.len() == 1 && d != "0" && d.bytes().all(|b| b.is_ascii_digit())
                })
            })
        {
            return bad("a Windows device name");
        }
        Ok(Self(name.to_string()))
    }

    /// The validated name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// XInput button names; the discriminant is the `wButtons` bit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Button {
    DpadUp,
    DpadDown,
    DpadLeft,
    DpadRight,
    Start,
    Back,
    LeftThumb,
    RightThumb,
    LeftShoulder,
    RightShoulder,
    Guide,
    A,
    B,
    X,
    Y,
}

impl Button {
    /// The XInput `wButtons` bit (`XINPUT_GAMEPAD_*`; `Guide` is the ViGEm value).
    #[must_use]
    pub fn bit(self) -> u16 {
        match self {
            Self::DpadUp => 0x0001,
            Self::DpadDown => 0x0002,
            Self::DpadLeft => 0x0004,
            Self::DpadRight => 0x0008,
            Self::Start => 0x0010,
            Self::Back => 0x0020,
            Self::LeftThumb => 0x0040,
            Self::RightThumb => 0x0080,
            Self::LeftShoulder => 0x0100,
            Self::RightShoulder => 0x0200,
            Self::Guide => 0x0400,
            Self::A => 0x1000,
            Self::B => 0x2000,
            Self::X => 0x4000,
            Self::Y => 0x8000,
        }
    }
}

/// Which side of a threshold presses the button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum When {
    Above,
    Below,
}

/// One direction of a hat switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HatDirection {
    Up,
    Down,
    Left,
    Right,
}

/// Raw-value calibration: the raw values that map to -1, 0 and +1.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Calibration {
    pub min: f64,
    pub center: f64,
    pub max: f64,
}

impl Default for Calibration {
    fn default() -> Self {
        Self {
            min: -1.0,
            center: 0.0,
            max: 1.0,
        }
    }
}

/// Which frame input an entry reads.
///
/// A device's axes and buttons are identified by the platform code `gamepad-in` reports in
/// the frame's `axis_codes` and `button_codes`. A code names the same control however many
/// other axes the device has reported so far, so it is how a profile should name an input.
/// An index is the position in the frame's `axes` or `buttons` array and is only a
/// fallback: it shifts if the sender lists a different set of elements, and it is the only
/// way to read a frame that carries no code lists (the built-in standard profile, the
/// simulator, hand-written frames).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    /// A platform code, looked up in the frame's `axis_codes` or `button_codes`.
    Code(u32),
    /// A position in the frame's `axes` or `buttons` array.
    Index(usize),
}

/// Resolve the two optional TOML/JSON keys of one input (`source` as an index, `code`).
fn pick(what: &str, index: Option<usize>, code: Option<u32>) -> Result<Option<Input>, String> {
    match (index, code) {
        (Some(_), Some(_)) => Err(format!(
            "{what}: give either the index or the code, not both"
        )),
        (Some(i), None) => Ok(Some(Input::Index(i))),
        (None, Some(c)) => Ok(Some(Input::Code(c))),
        (None, None) => Ok(None),
    }
}

/// How one output axis is derived from one source axis.
///
/// In TOML or JSON the source is `code = N` (preferred: the platform code from the frame's
/// `axis_codes`) or `source = N` (fallback: an index into the frame's `axes`); exactly one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "RawAxisMap", into = "RawAxisMap")]
pub struct AxisMap {
    /// What the axis is read from.
    pub input: Input,
    pub invert: bool,
    /// Fraction of the travel, 0 up to (not including) 1, treated as zero.
    pub deadzone: f64,
    /// Response exponent applied to the magnitude; 1 is linear.
    pub curve: f64,
    pub calibration: Calibration,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAxisMap {
    /// Index into the frame's `axes` (fallback).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<usize>,
    /// Platform code from the frame's `axis_codes`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    code: Option<u32>,
    #[serde(default)]
    invert: bool,
    #[serde(default)]
    deadzone: f64,
    #[serde(default = "one")]
    curve: f64,
    #[serde(default)]
    calibration: Calibration,
}

impl TryFrom<RawAxisMap> for AxisMap {
    type Error = String;

    fn try_from(r: RawAxisMap) -> Result<Self, String> {
        let input = pick("an axis map", r.source, r.code)?
            .ok_or("an axis map needs `code` (preferred) or `source` (an index)")?;
        Ok(Self {
            input,
            invert: r.invert,
            deadzone: r.deadzone,
            curve: r.curve,
            calibration: r.calibration,
        })
    }
}

impl From<AxisMap> for RawAxisMap {
    fn from(m: AxisMap) -> Self {
        let (source, code) = match m.input {
            Input::Index(i) => (Some(i), None),
            Input::Code(c) => (None, Some(c)),
        };
        Self {
            source,
            code,
            invert: m.invert,
            deadzone: m.deadzone,
            curve: m.curve,
            calibration: m.calibration,
        }
    }
}

fn one() -> f64 {
    1.0
}

impl AxisMap {
    /// A linear, uncalibrated map from the axis at index `source` (the fallback addressing).
    #[must_use]
    pub fn from_source(source: usize) -> Self {
        Self::from_input(Input::Index(source))
    }

    /// A linear, uncalibrated map from the axis with platform code `code`.
    #[must_use]
    pub fn from_code(code: u32) -> Self {
        Self::from_input(Input::Code(code))
    }

    fn from_input(input: Input) -> Self {
        Self {
            input,
            invert: false,
            deadzone: 0.0,
            curve: 1.0,
            calibration: Calibration::default(),
        }
    }
}

/// The six XInput axes a profile can map; an unmapped one outputs 0.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Axes {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lx: Option<AxisMap>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ly: Option<AxisMap>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rx: Option<AxisMap>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ry: Option<AxisMap>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lt: Option<AxisMap>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rt: Option<AxisMap>,
}

/// What presses a mapped button.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ButtonSource {
    /// A frame button, by platform code or index.
    Button(Input),
    /// A raw axis value above or below a threshold (switches on an RC radio).
    AxisThreshold {
        axis: Input,
        threshold: f64,
        when: When,
    },
    /// One direction of a hat.
    Hat { hat: usize, direction: HatDirection },
}

/// One entry of the button map. Several entries may share a target; any one presses it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "RawButtonMap", into = "RawButtonMap")]
pub struct ButtonMap {
    pub target: Button,
    pub source: ButtonSource,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawButtonMap {
    target: Button,
    /// Frame button index (fallback).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    button: Option<usize>,
    /// Frame button platform code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    button_code: Option<u32>,
    /// Frame axis index (fallback), for an axis-threshold button.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    axis: Option<usize>,
    /// Frame axis platform code, for an axis-threshold button.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    axis_code: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    threshold: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    when: Option<When>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hat: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    direction: Option<HatDirection>,
}

const BUTTON_SOURCE_RULE: &str = "a button map needs exactly one of: button or button_code; axis or axis_code with threshold and when; hat with direction";

impl TryFrom<RawButtonMap> for ButtonMap {
    type Error = String;

    fn try_from(r: RawButtonMap) -> Result<Self, String> {
        let button = pick("a button map", r.button, r.button_code)?;
        let axis = pick("a button map", r.axis, r.axis_code)?;
        let source = match (button, axis, r.threshold, r.when, r.hat, r.direction) {
            (Some(b), None, None, None, None, None) => ButtonSource::Button(b),
            (None, Some(axis), Some(threshold), Some(when), None, None) => {
                ButtonSource::AxisThreshold {
                    axis,
                    threshold,
                    when,
                }
            }
            (None, None, None, None, Some(hat), Some(direction)) => {
                ButtonSource::Hat { hat, direction }
            }
            _ => return Err(BUTTON_SOURCE_RULE.to_string()),
        };
        Ok(Self {
            target: r.target,
            source,
        })
    }
}

impl From<ButtonMap> for RawButtonMap {
    fn from(m: ButtonMap) -> Self {
        let mut r = Self {
            target: m.target,
            button: None,
            button_code: None,
            axis: None,
            axis_code: None,
            threshold: None,
            when: None,
            hat: None,
            direction: None,
        };
        match m.source {
            ButtonSource::Button(Input::Index(b)) => r.button = Some(b),
            ButtonSource::Button(Input::Code(c)) => r.button_code = Some(c),
            ButtonSource::AxisThreshold {
                axis,
                threshold,
                when,
            } => {
                match axis {
                    Input::Index(a) => r.axis = Some(a),
                    Input::Code(c) => r.axis_code = Some(c),
                }
                r.threshold = Some(threshold);
                r.when = Some(when);
            }
            ButtonSource::Hat { hat, direction } => {
                r.hat = Some(hat);
                r.direction = Some(direction);
            }
        }
        r
    }
}

/// A stored launch command: a program and its arguments. Never run by this cog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Launch {
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
}

/// A per-game profile.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// Optional; when present it must be [`SCHEMA`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<Launch>,
    #[serde(default)]
    pub axes: Axes,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub buttons: Vec<ButtonMap>,
}

fn check_index(what: &str, i: usize) -> Result<(), ProfileError> {
    if i > MAX_SOURCE_INDEX {
        return Err(invalid(format!(
            "{what} index {i} is above {MAX_SOURCE_INDEX}"
        )));
    }
    Ok(())
}

/// An index is range-checked; a code is any platform code and has no range to check.
fn check_input(what: &str, input: Input) -> Result<(), ProfileError> {
    match input {
        Input::Index(i) => check_index(what, i),
        Input::Code(_) => Ok(()),
    }
}

/// True for a path that names one place whatever the working directory: a Unix absolute
/// path (`/usr/bin/x`), a Windows drive path (`C:\x` or `C:/x`) or a UNC path (`\\host\x`).
/// Checked on the text, not with `Path::is_absolute`, so a profile means the same on every
/// host it is stored on.
fn is_absolute_program(p: &str) -> bool {
    let b = p.as_bytes();
    p.starts_with('/')
        || p.starts_with("\\\\")
        || (b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'/' | b'\\'))
}

fn check_text(what: &str, s: &str) -> Result<(), ProfileError> {
    if s.len() > MAX_TEXT {
        return Err(invalid(format!("{what} is longer than {MAX_TEXT} bytes")));
    }
    if s.contains('\0') {
        return Err(invalid(format!("{what} contains a NUL")));
    }
    Ok(())
}

impl AxisMap {
    fn validate(&self, name: &str) -> Result<(), ProfileError> {
        check_input(&format!("axes.{name}.source"), self.input)?;
        if !(self.deadzone.is_finite() && (0.0..1.0).contains(&self.deadzone)) {
            return Err(invalid(format!(
                "axes.{name}.deadzone must be in 0..1, got {}",
                self.deadzone
            )));
        }
        if !(self.curve.is_finite() && (CURVE_RANGE.0..=CURVE_RANGE.1).contains(&self.curve)) {
            return Err(invalid(format!(
                "axes.{name}.curve must be in {}..{}, got {}",
                CURVE_RANGE.0, CURVE_RANGE.1, self.curve
            )));
        }
        let c = self.calibration;
        if !(c.min.is_finite()
            && c.center.is_finite()
            && c.max.is_finite()
            && c.min < c.center
            && c.center < c.max)
        {
            return Err(invalid(format!(
                "axes.{name}.calibration needs finite min < center < max, got {} {} {}",
                c.min, c.center, c.max
            )));
        }
        Ok(())
    }
}

impl Profile {
    /// Check every rule that deserialising cannot.
    ///
    /// # Errors
    /// [`ProfileError::Invalid`] naming the first rule broken.
    pub fn validate(&self) -> Result<(), ProfileError> {
        if let Some(s) = &self.schema {
            if s != SCHEMA {
                return Err(invalid(format!("schema must be {SCHEMA}, got {s:?}")));
            }
        }
        if let Some(d) = &self.description {
            check_text("description", d)?;
        }
        if let Some(l) = &self.launch {
            if l.program.trim().is_empty() {
                return Err(invalid("launch.program is empty"));
            }
            check_text("launch.program", &l.program)?;
            if !is_absolute_program(&l.program) {
                return Err(invalid(format!(
                    "launch.program must be an absolute path, got {:?}",
                    l.program
                )));
            }
            if l.args.len() > MAX_ARGS {
                return Err(invalid(format!(
                    "launch.args has more than {MAX_ARGS} entries"
                )));
            }
            for a in &l.args {
                check_text("launch.args entry", a)?;
            }
        }
        let a = &self.axes;
        for (n, m) in [
            ("lx", &a.lx),
            ("ly", &a.ly),
            ("rx", &a.rx),
            ("ry", &a.ry),
            ("lt", &a.lt),
            ("rt", &a.rt),
        ] {
            if let Some(m) = m {
                m.validate(n)?;
            }
        }
        if self.buttons.len() > MAX_BUTTON_MAPS {
            return Err(invalid(format!("more than {MAX_BUTTON_MAPS} button maps")));
        }
        for b in &self.buttons {
            match b.source {
                ButtonSource::Button(i) => check_input("buttons.button", i)?,
                ButtonSource::AxisThreshold {
                    axis, threshold, ..
                } => {
                    check_input("buttons.axis", axis)?;
                    if !(threshold.is_finite() && (-1.0..=1.0).contains(&threshold)) {
                        return Err(invalid(format!(
                            "buttons.threshold must be in -1..1, got {threshold}"
                        )));
                    }
                }
                ButtonSource::Hat { hat, .. } => check_index("buttons.hat", hat)?,
            }
        }
        Ok(())
    }

    /// Parse and validate a profile from TOML.
    ///
    /// # Errors
    /// [`ProfileError::Parse`] for bad TOML, a wrong type or an unknown key;
    /// [`ProfileError::Invalid`] from [`Profile::validate`].
    pub fn from_toml(text: &str) -> Result<Self, ProfileError> {
        let p: Self = toml::from_str(text).map_err(|e| ProfileError::Parse(e.to_string()))?;
        p.validate()?;
        Ok(p)
    }

    /// Parse and validate a profile from a JSON value (the `replace` message).
    ///
    /// # Errors
    /// As [`Profile::from_toml`].
    pub fn from_json(v: serde_json::Value) -> Result<Self, ProfileError> {
        let p: Self = serde_json::from_value(v).map_err(|e| ProfileError::Parse(e.to_string()))?;
        p.validate()?;
        Ok(p)
    }

    /// Serialise to TOML after validating.
    ///
    /// # Errors
    /// [`ProfileError::Invalid`] if the profile breaks a rule or cannot be written as TOML.
    pub fn to_toml(&self) -> Result<String, ProfileError> {
        self.validate()?;
        toml::to_string_pretty(self).map_err(|e| invalid(e.to_string()))
    }

    /// The built-in profile used until one is selected: sticks on axes 0 to 3, triggers on
    /// axes 4 and 5 (raw -1..1, as SDL reports them), the face buttons on buttons 0 to 9
    /// and hat 0 as the d-pad. It reads by index, the fallback addressing, because it
    /// cannot know the codes of the device it will meet.
    #[must_use]
    pub fn standard() -> Self {
        let mut buttons: Vec<ButtonMap> = [
            Button::A,
            Button::B,
            Button::X,
            Button::Y,
            Button::LeftShoulder,
            Button::RightShoulder,
            Button::Back,
            Button::Start,
            Button::LeftThumb,
            Button::RightThumb,
        ]
        .into_iter()
        .enumerate()
        .map(|(i, target)| ButtonMap {
            target,
            source: ButtonSource::Button(Input::Index(i)),
        })
        .collect();
        for (target, direction) in [
            (Button::DpadUp, HatDirection::Up),
            (Button::DpadDown, HatDirection::Down),
            (Button::DpadLeft, HatDirection::Left),
            (Button::DpadRight, HatDirection::Right),
        ] {
            buttons.push(ButtonMap {
                target,
                source: ButtonSource::Hat { hat: 0, direction },
            });
        }
        Self {
            axes: Axes {
                lx: Some(AxisMap::from_source(0)),
                ly: Some(AxisMap::from_source(1)),
                rx: Some(AxisMap::from_source(2)),
                ry: Some(AxisMap::from_source(3)),
                lt: Some(AxisMap::from_source(4)),
                rt: Some(AxisMap::from_source(5)),
            },
            buttons,
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsafe_names_are_refused() {
        for bad in [
            "",
            "..",
            "../x",
            "a/b",
            "a\\b",
            ".hidden",
            "a..b",
            "trailing.",
            "trailing ",
            "c:x",
            "x\0y",
            "CON",
            "nul.txt",
            "com1",
            "LPT9",
            "é",
            &"a".repeat(65),
        ] {
            let err = ProfileName::new(bad).unwrap_err();
            assert!(
                matches!(err, ProfileError::BadName { .. }),
                "{bad:?}: {err}"
            );
        }
        for good in [
            "flight-sim",
            "DCS World",
            "game_1",
            "v1.2",
            "com0",
            "console",
        ] {
            assert!(ProfileName::new(good).is_ok(), "{good}");
        }
    }

    #[test]
    fn unknown_keys_are_refused_at_every_level() {
        for text in [
            "bogus = 1",
            "[axes.lx]\nsource = 0\nbogus = 1",
            "[axes.lx]\nsource = 0\n[axes.lx.calibration]\nmin=-1.0\ncenter=0.0\nmax=1.0\nbogus=1",
            "[axes.zz]\nsource = 0",
            "[launch]\nprogram = \"x\"\nshell = true",
            "[[buttons]]\ntarget = \"A\"\nbutton = 0\nbogus = 1",
        ] {
            let err = Profile::from_toml(text).unwrap_err();
            assert!(matches!(err, ProfileError::Parse(_)), "{text}: {err}");
        }
    }

    #[test]
    fn rule_violations_are_refused() {
        for text in [
            "[axes.lx]\nsource = 0\ndeadzone = 1.0",
            "[axes.lx]\nsource = 0\ndeadzone = -0.1",
            "[axes.lx]\nsource = 0\ncurve = 0.0",
            "[axes.lx]\nsource = 0\ncurve = 11.0",
            "[axes.lx]\nsource = 300",
            "[axes.lx]\nsource = 0\n[axes.lx.calibration]\nmin = 0.0\ncenter = 0.0\nmax = 1.0",
            "[launch]\nprogram = \"  \"",
            "[launch]\nprogram = \"sim.exe\"",
            "[launch]\nprogram = \"./sim\"",
            "[launch]\nprogram = \"..\\\\sim.exe\"",
            "[launch]\nprogram = \"C:sim.exe\"",
            "[launch]\nprogram = \"~/sim\"",
            "schema = \"other.v1\"",
            "[[buttons]]\ntarget = \"A\"\naxis = 0\nthreshold = 2.0\nwhen = \"above\"",
        ] {
            let err = Profile::from_toml(text).unwrap_err();
            assert!(matches!(err, ProfileError::Invalid(_)), "{text}: {err}");
        }
    }

    #[test]
    fn an_absolute_launch_program_is_accepted_on_any_host() {
        for program in [
            "/usr/bin/sim",
            "C:/Sims/sim.exe",
            "C:\\Sims\\sim.exe",
            "d:/x",
            "\\\\server\\share\\sim.exe",
        ] {
            let text = format!("[launch]\nprogram = '{program}'");
            assert!(Profile::from_toml(&text).is_ok(), "{program}");
        }
    }

    #[test]
    fn an_axis_source_is_a_code_or_an_index_and_exactly_one() {
        let by_code = Profile::from_toml("[axes.lx]\ncode = 304").unwrap();
        assert_eq!(by_code.axes.lx.unwrap().input, Input::Code(304));
        let by_index = Profile::from_toml("[axes.lx]\nsource = 2").unwrap();
        assert_eq!(by_index.axes.lx.unwrap().input, Input::Index(2));
        for text in [
            "[axes.lx]\nsource = 2\ncode = 304",
            "[axes.lx]\ninvert = true",
            "[axes.lx]\ncode = -1",
        ] {
            assert!(
                matches!(Profile::from_toml(text), Err(ProfileError::Parse(_))),
                "{text}"
            );
        }
    }

    #[test]
    fn code_sources_survive_a_toml_round_trip() {
        let text = "[axes.rx]\ncode = 3\n[[buttons]]\ntarget = \"A\"\nbutton_code = 288\n[[buttons]]\ntarget = \"B\"\naxis_code = 5\nthreshold = 0.5\nwhen = \"above\"\n[[buttons]]\ntarget = \"X\"\nbutton = 4\n";
        let p = Profile::from_toml(text).unwrap();
        assert_eq!(p.buttons[0].source, ButtonSource::Button(Input::Code(288)));
        assert!(matches!(
            p.buttons[1].source,
            ButtonSource::AxisThreshold {
                axis: Input::Code(5),
                ..
            }
        ));
        assert_eq!(p.buttons[2].source, ButtonSource::Button(Input::Index(4)));
        let again = Profile::from_toml(&p.to_toml().unwrap()).unwrap();
        assert_eq!(again, p);
    }

    #[test]
    fn ambiguous_button_sources_are_refused() {
        for text in [
            "[[buttons]]\ntarget = \"A\"\nbutton = 0\nbutton_code = 288",
            "[[buttons]]\ntarget = \"A\"\naxis = 0\naxis_code = 1\nthreshold = 0.5\nwhen = \"above\"",
            "[[buttons]]\ntarget = \"A\"\nbutton_code = 288\nhat = 0\ndirection = \"up\"",
            "[[buttons]]\ntarget = \"A\"",
            "[[buttons]]\ntarget = \"A\"\nbutton = 0\nhat = 0\ndirection = \"up\"",
            "[[buttons]]\ntarget = \"A\"\naxis = 0\nthreshold = 0.5",
            "[[buttons]]\ntarget = \"A\"\nbutton = 0\nwhen = \"above\"",
            "[[buttons]]\ntarget = \"NOPE\"\nbutton = 0",
        ] {
            assert!(
                matches!(Profile::from_toml(text), Err(ProfileError::Parse(_))),
                "{text}"
            );
        }
    }

    #[test]
    fn json_replace_body_uses_the_same_rules() {
        let ok = serde_json::json!({"axes": {"lx": {"source": 1}}, "buttons": [{"target": "B", "button": 2}]});
        assert!(Profile::from_json(ok).is_ok());
        let bad = serde_json::json!({"axes": {"lx": {"source": 1, "extra": 1}}});
        assert!(matches!(
            Profile::from_json(bad),
            Err(ProfileError::Parse(_))
        ));
        let range = serde_json::json!({"axes": {"lx": {"source": 1, "deadzone": 2.0}}});
        assert!(matches!(
            Profile::from_json(range),
            Err(ProfileError::Invalid(_))
        ));
    }

    #[test]
    fn xinput_bits_match_the_documented_values() {
        assert_eq!(Button::A.bit(), 0x1000);
        assert_eq!(Button::B.bit(), 0x2000);
        assert_eq!(Button::X.bit(), 0x4000);
        assert_eq!(Button::Y.bit(), 0x8000);
        assert_eq!(Button::DpadUp.bit(), 0x0001);
        assert_eq!(Button::Start.bit(), 0x0010);
        assert_eq!(Button::LeftShoulder.bit(), 0x0100);
    }

    #[test]
    fn the_guide_examples_are_valid_profiles() {
        for (n, text) in [
            ("4ch", include_str!("../guide/example-flight-sim-4ch.toml")),
            (
                "6ch",
                include_str!("../guide/example-flight-sim-6ch-switches.toml"),
            ),
        ] {
            let p = Profile::from_toml(text).unwrap_or_else(|e| panic!("{n}: {e}"));
            assert!(!p.buttons.is_empty(), "{n}");
        }
        let p = Profile::from_toml(include_str!("../guide/example-flight-sim-4ch.toml")).unwrap();
        assert_eq!(p.launch.as_ref().map(|l| l.args.len()), Some(1));
    }
}
