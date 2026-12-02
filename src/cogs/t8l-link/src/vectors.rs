//! The 14 test vectors of the protocol spec (`docs/hardware/t8l-protocol.md`, "Test vectors"),
//! computed there with the vendor page's own `crc8tab_js`. V3 is built by the tests rather than
//! written out. Inputs are synthetic, not captures.
//!
//! V14 in the spec's block was one `00` byte short of its own `LEN` (174 bytes against
//! `LEN + 2 = 175`, and its CRC `0F` only matches with the byte present). The byte is restored
//! in the ELRS-name padding, which is where the spec's field table puts the zeros, and the spec
//! block is corrected to match.
#![cfg_attr(
    not(test),
    allow(
        dead_code,
        reason = "vectors are used by the tests; the simulator uses three"
    )
)]

/// Parse a hex string of byte pairs separated by whitespace.
pub fn hex(s: &str) -> Vec<u8> {
    s.split_whitespace()
        .map(|p| u8::from_str_radix(p, 16).expect("hex byte"))
        .collect()
}

pub const V1: &str = "45 02 01 D5";
pub const V2: &str = "45 01 00";
pub const V4: &str = "\
44 35 01 02 03 04 05 06 07 08 09 0A 0B 0C 0D 0E 0F 10 00 00 00 00 00 00 00 00 00 00 00 00 00 00 \
00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 0A 02 47";
pub const V5: &str = "12 11 00 00 00 00 00 00 00 00 01 00 FF FF 00 00 00 00 5D";
pub const V6: &str = "\
A5 55 0C 34 01 02 03 04 05 06 07 08 09 0A 0B 0C 0D 0E 0F 10 00 00 00 00 00 00 00 00 00 00 00 00 \
00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 01 54 0D 0A";
pub const V7: &str = "\
A5 55 0C 34 01 02 03 04 09 05 06 07 08 0A 0F 10 00 00 00 00 00 04 00 00 00 00 00 00 00 00 00 00 \
00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 02 7C 0D 0A";
pub const V8: &str = "A5 55 1D 0D 0A";
pub const V9: &str = "A5 55 0D 00 00 0D 0A";
pub const V10: &str = "A5 55 0F 00 00 00 00 00 00 00 00 0D 0A";
pub const V11: &str = "A5 55 1A 33 00 CD FF 00 00 00 00 0D 0A";
pub const V12: &str = "\
A5 55 0A 10 0E 2C 01 00 08 10 0E 2C 01 00 08 10 0E 2C 01 00 08 10 0E 2C 01 00 08 00 10 00 08 0D \
0A";
pub const V13: &str = "A5 55 2C 01 00 02 32 32 EC EC 0D 0A";
pub const V14: &str = "\
FF AD 0A 53 45 52 49 41 4C 2D 30 30 30 31 00 00 00 00 00 00 00 00 00 45 4C 52 53 2D 33 2E 35 2E \
30 00 00 00 00 00 00 00 00 00 00 56 31 2E 39 00 00 00 00 00 00 54 38 4C 2D 45 4C 52 53 00 00 00 \
00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 \
00 00 00 00 00 00 00 52 61 64 69 6F 4D 61 73 74 65 72 00 00 00 00 00 00 00 00 00 52 61 64 69 6F \
4D 61 73 74 65 72 20 54 38 4C 00 00 00 00 00 01 02 01 03 0A 00 04 00 00 06 04 04 06 01 07 00 D0 \
07 00 00 00 00 01 2C 01 D0 07 14 05 00 00 0F";
