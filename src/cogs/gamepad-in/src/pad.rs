//! The seam between the cog and the input layer. `PadSource` is what gilrs (or the
//! simulator, or a test fake) provides; device selection and frame polling are pure over it.

use std::collections::BTreeSet;

use crate::frame::{build_frame, null_frame, Device, Frame, Health, Provenance, RawState};

pub trait PadSource {
    /// Take in whatever the input layer has queued (connects, disconnects, state changes).
    fn pump(&mut self);
    /// The devices connected now, in a stable order.
    fn devices(&self) -> Vec<Device>;
    /// The current state of device `id`; `None` when it is not connected.
    fn read(&self, id: u64) -> Option<RawState>;
    fn provenance(&self) -> Provenance;
    /// Why the input layer could not be opened, when it could not. Such a source reports
    /// no devices.
    fn unavailable(&self) -> Option<&str> {
        None
    }
}

/// The axis and button codes one device is known to carry. A backend that cannot list a
/// device's elements up front (gilrs fills its state only as events arrive) learns them
/// here, so the frame keeps one length and one order from then on. The set only grows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layout {
    axes: BTreeSet<u32>,
    buttons: BTreeSet<u32>,
}

impl Layout {
    /// Start from codes the backend knows the device has.
    pub fn seeded(
        axes: impl IntoIterator<Item = u32>,
        buttons: impl IntoIterator<Item = u32>,
    ) -> Self {
        Self {
            axes: axes.into_iter().collect(),
            buttons: buttons.into_iter().collect(),
        }
    }

    /// Add every element `raw` carries.
    pub fn learn(&mut self, raw: &RawState) {
        self.axes.extend(raw.axes.iter().map(|(c, _)| *c));
        self.buttons.extend(raw.buttons.iter().map(|(c, _)| *c));
    }

    /// `raw` with every known element present. An axis that has not reported is NaN, which
    /// the frame builder turns into `null` (unknown, never a made-up zero); a button that
    /// has not reported reads released.
    #[must_use]
    pub fn fill(&self, mut raw: RawState) -> RawState {
        let have_axes: BTreeSet<u32> = raw.axes.iter().map(|(c, _)| *c).collect();
        let have_buttons: BTreeSet<u32> = raw.buttons.iter().map(|(c, _)| *c).collect();
        raw.axes.extend(
            self.axes
                .iter()
                .filter(|c| !have_axes.contains(c))
                .map(|c| (*c, f32::NAN)),
        );
        raw.buttons.extend(
            self.buttons
                .iter()
                .filter(|c| !have_buttons.contains(c))
                .map(|c| (*c, false)),
        );
        raw
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Selection {
    Chosen(Device),
    /// Nothing connected, or nothing matches the filter.
    NoMatch,
    /// More than one device matches an explicit filter.
    Ambiguous(Vec<Device>),
}

/// Choose a device. With no filter the lowest id wins; with a filter (a case-insensitive
/// substring of the name or the UUID) it must match exactly one device, otherwise the
/// choice is refused rather than guessed.
pub fn select(mut devices: Vec<Device>, filter: Option<&str>) -> Selection {
    devices.sort_by_key(|d| d.id);
    let Some(f) = filter else {
        return devices
            .into_iter()
            .next()
            .map_or(Selection::NoMatch, Selection::Chosen);
    };
    let f = f.to_lowercase();
    let mut hits: Vec<Device> = devices
        .into_iter()
        .filter(|d| d.name.to_lowercase().contains(&f) || d.uuid.contains(&f))
        .collect();
    match hits.len() {
        0 => Selection::NoMatch,
        1 => Selection::Chosen(hits.remove(0)),
        _ => Selection::Ambiguous(hits),
    }
}

fn names(devices: &[Device]) -> String {
    devices
        .iter()
        .map(|d| format!("{} ({})", d.name, d.uuid))
        .collect::<Vec<_>>()
        .join(", ")
}

/// One poll: pump the source, pick the device and report it, or report honestly why there
/// is no reading.
pub fn poll_frame(src: &mut dyn PadSource, filter: Option<&str>, seq: u64, t_ns: u64) -> Frame {
    let prov = src.provenance();
    if let Some(why) = src.unavailable() {
        return null_frame(
            Health::NoSource,
            format!("the input layer could not be opened: {why}"),
            seq,
            t_ns,
            prov,
        );
    }
    src.pump();
    let all = src.devices();
    match select(all.clone(), filter) {
        Selection::Chosen(d) => match src.read(d.id) {
            Some(raw) => build_frame(&d, &raw, seq, t_ns, prov),
            None => null_frame(
                Health::NoDevice,
                format!("{} disconnected before it could be read", d.name),
                seq,
                t_ns,
                prov,
            ),
        },
        Selection::NoMatch => {
            let hint = match filter {
                Some(f) if !all.is_empty() => format!(
                    "no connected device matches --device {f:?}; connected: {}",
                    names(&all)
                ),
                Some(f) => format!(
                    "no device connected (--device {f:?}); plug a controller in and check --list"
                ),
                None => "no joystick or gamepad connected; plug one in and check --list".into(),
            };
            null_frame(Health::NoDevice, hint, seq, t_ns, prov)
        }
        Selection::Ambiguous(hits) => null_frame(
            Health::Ambiguous,
            format!(
                "--device matches {} devices ({}); use a longer name or the uuid",
                hits.len(),
                names(&hits)
            ),
            seq,
            t_ns,
            prov,
        ),
    }
}

/// Stands in when the input layer cannot be opened, so the cog still reports `no_source`.
pub struct Unavailable(pub String);

impl PadSource for Unavailable {
    fn pump(&mut self) {}
    fn devices(&self) -> Vec<Device> {
        Vec::new()
    }
    fn read(&self, _id: u64) -> Option<RawState> {
        None
    }
    fn provenance(&self) -> Provenance {
        Provenance::Live
    }
    fn unavailable(&self) -> Option<&str> {
        Some(&self.0)
    }
}

#[cfg(test)]
pub mod fake {
    use super::*;

    /// A scripted source: no hardware.
    pub struct Fake {
        pub devices: Vec<(Device, RawState)>,
        pub unavailable: Option<String>,
        pub pumps: u32,
        pub prov: Provenance,
    }

    impl Fake {
        pub fn new(devices: Vec<(Device, RawState)>) -> Self {
            Self {
                devices,
                unavailable: None,
                pumps: 0,
                prov: Provenance::Live,
            }
        }
    }

    impl PadSource for Fake {
        fn pump(&mut self) {
            self.pumps += 1;
        }
        fn devices(&self) -> Vec<Device> {
            self.devices.iter().map(|(d, _)| d.clone()).collect()
        }
        fn read(&self, id: u64) -> Option<RawState> {
            self.devices
                .iter()
                .find(|(d, _)| d.id == id)
                .map(|(_, s)| s.clone())
        }
        fn provenance(&self) -> Provenance {
            self.prov
        }
        fn unavailable(&self) -> Option<&str> {
            self.unavailable.as_deref()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::Fake;
    use super::*;

    fn d(id: u64, name: &str, uuid: &str) -> Device {
        Device {
            id,
            name: name.into(),
            uuid: uuid.into(),
        }
    }

    fn two() -> Vec<(Device, RawState)> {
        vec![
            (
                d(2, "RadioMaster T8L", "03000000aabbccdd0000000000000000"),
                RawState {
                    axes: vec![(0, 0.5)],
                    ..RawState::default()
                },
            ),
            (
                d(1, "Xbox Controller", "030000001111222200000000000000ff"),
                RawState::default(),
            ),
        ]
    }

    #[test]
    fn no_filter_takes_the_lowest_id() {
        let devs: Vec<Device> = two().into_iter().map(|(d, _)| d).collect();
        assert_eq!(
            select(devs, None),
            Selection::Chosen(d(1, "Xbox Controller", "030000001111222200000000000000ff"))
        );
    }

    #[test]
    fn filter_matches_name_or_uuid_case_insensitively() {
        let devs: Vec<Device> = two().into_iter().map(|(d, _)| d).collect();
        match select(devs.clone(), Some("t8l")) {
            Selection::Chosen(x) => assert_eq!(x.id, 2),
            other => panic!("{other:?}"),
        }
        match select(devs, Some("1111222")) {
            Selection::Chosen(x) => assert_eq!(x.id, 1),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn filter_with_no_hit_is_no_match_and_with_two_hits_is_ambiguous() {
        let devs: Vec<Device> = two().into_iter().map(|(d, _)| d).collect();
        assert_eq!(select(devs.clone(), Some("nothing")), Selection::NoMatch);
        match select(devs, Some("0300")) {
            Selection::Ambiguous(h) => assert_eq!(h.len(), 2),
            other => panic!("{other:?}"),
        }
        assert_eq!(select(vec![], None), Selection::NoMatch);
    }

    #[test]
    fn poll_reads_the_chosen_device_and_pumps_first() {
        let mut f = Fake::new(two());
        let fr = poll_frame(&mut f, Some("t8l"), 1, 10);
        assert_eq!(f.pumps, 1);
        assert_eq!(fr.health, Health::Ok);
        assert_eq!(fr.device.unwrap().id, 2);
        assert_eq!(fr.axes, Some(vec![Some(0.5)]));
        assert_eq!(fr.provenance, Provenance::Live);
    }

    #[test]
    fn poll_with_no_device_is_a_null_report_not_a_zero_frame() {
        let mut f = Fake::new(vec![]);
        let fr = poll_frame(&mut f, None, 1, 10);
        assert_eq!(fr.health, Health::NoDevice);
        assert!(
            fr.device.is_none() && fr.axes.is_none() && fr.buttons.is_none() && fr.hats.is_none()
        );
        assert!(fr.hint.unwrap().contains("--list"));
    }

    #[test]
    fn poll_names_the_connected_devices_when_the_filter_misses() {
        let mut f = Fake::new(two());
        let fr = poll_frame(&mut f, Some("flight stick"), 1, 10);
        assert_eq!(fr.health, Health::NoDevice);
        let hint = fr.hint.unwrap();
        assert!(
            hint.contains("RadioMaster T8L") && hint.contains("Xbox Controller"),
            "{hint}"
        );
    }

    #[test]
    fn poll_refuses_an_ambiguous_filter() {
        let mut f = Fake::new(two());
        let fr = poll_frame(&mut f, Some("0300"), 1, 10);
        assert_eq!(fr.health, Health::Ambiguous);
        assert!(fr.axes.is_none());
        assert!(fr.hint.unwrap().contains("2 devices"));
    }

    #[test]
    fn unavailable_source_reports_no_source_without_pumping() {
        let mut f = Fake::new(two());
        f.unavailable = Some("udev missing".into());
        let fr = poll_frame(&mut f, None, 1, 10);
        assert_eq!(fr.health, Health::NoSource);
        assert_eq!(f.pumps, 0);
        assert!(fr.hint.unwrap().contains("udev missing"));
        assert!(fr.axes.is_none());
    }

    #[test]
    fn the_unavailable_stand_in_is_a_no_source_report() {
        let mut u = Unavailable("no udev".into());
        let f = poll_frame(&mut u, None, 1, 1);
        assert_eq!(f.health, Health::NoSource);
        assert!(f.axes.is_none());
        assert!(f.hint.unwrap().contains("no udev"));
    }

    #[test]
    fn simulated_provenance_is_carried_into_every_report() {
        let mut f = Fake::new(two());
        f.prov = Provenance::Simulated;
        assert_eq!(
            poll_frame(&mut f, None, 1, 1).provenance,
            Provenance::Simulated
        );
        let mut empty = Fake::new(vec![]);
        empty.prov = Provenance::Simulated;
        assert_eq!(
            poll_frame(&mut empty, None, 1, 1).provenance,
            Provenance::Simulated
        );
    }

    #[test]
    fn a_learned_layout_keeps_frame_length_and_order_when_an_axis_reports_late() {
        let dev = d(1, "Pad", "ab");
        let early = RawState {
            axes: vec![(3, 0.5), (0, -0.5)],
            buttons: vec![(10, true)],
            hats: vec![],
        };
        let late = RawState {
            axes: vec![(3, 0.5), (0, -0.5), (1, 0.25)],
            buttons: vec![(10, true), (11, false)],
            hats: vec![],
        };
        // Without a layout, the late axis shifts every later position.
        let a = build_frame(&dev, &early, 1, 1, Provenance::Live);
        let b = build_frame(&dev, &late, 2, 2, Provenance::Live);
        assert_ne!(a.axis_codes, b.axis_codes);

        // With a layout seeded from what the backend knows, the shape never changes.
        let mut layout = Layout::seeded([0, 1, 3], [10, 11]);
        layout.learn(&early);
        let a = build_frame(&dev, &layout.fill(early), 1, 1, Provenance::Live);
        layout.learn(&late);
        let b = build_frame(&dev, &layout.fill(late), 2, 2, Provenance::Live);
        assert_eq!(a.axis_codes, Some(vec![0, 1, 3]));
        assert_eq!(a.axis_codes, b.axis_codes);
        assert_eq!(a.button_codes, b.button_codes);
        assert_eq!(
            a.axes,
            Some(vec![Some(-0.5), None, Some(0.5)]),
            "unreported is null"
        );
        assert_eq!(a.buttons, Some(vec![true, false]));
        assert_eq!(b.axes, Some(vec![Some(-0.5), Some(0.25), Some(0.5)]));
    }

    #[test]
    fn a_layout_never_shrinks_and_never_overwrites_a_reported_value() {
        let mut layout = Layout::default();
        layout.learn(&RawState {
            axes: vec![(0, 1.0), (1, 1.0)],
            ..RawState::default()
        });
        let out = layout.fill(RawState {
            axes: vec![(1, -1.0)],
            ..RawState::default()
        });
        let mut axes = out.axes.clone();
        axes.sort_by_key(|(c, _)| *c);
        assert_eq!(axes.len(), 2);
        assert!(axes[0].1.is_nan());
        assert_eq!(axes[1], (1, -1.0));
    }
}
