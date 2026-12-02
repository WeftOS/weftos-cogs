//! CRC-8/DVB-S2 (polynomial 0xD5, init 0, no reflection, no final xor), the page's
//! `crc8tab_js`. The same checksum CRSF uses.

const POLY: u8 = 0xD5;

const TABLE: [u8; 256] = build_table();

const fn build_table() -> [u8; 256] {
    let mut table = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u8;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 0x80 != 0 {
                (crc << 1) ^ POLY
            } else {
                crc << 1
            };
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

/// CRC-8/DVB-S2 of `data`. The empty slice gives `0x00`.
pub fn crc8(data: &[u8]) -> u8 {
    data.iter().fold(0u8, |crc, &b| TABLE[usize::from(crc ^ b)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_published_check_value() {
        assert_eq!(crc8(b"123456789"), 0xBC);
    }

    #[test]
    fn table_second_entry_is_the_polynomial() {
        assert_eq!(TABLE[1], 0xD5);
    }

    #[test]
    fn empty_input_is_zero() {
        assert_eq!(crc8(&[]), 0x00);
    }
}
