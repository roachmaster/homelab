use tokio_postgres::types::Type;

use crate::db::backend::decode::{decode_cell, decode_numeric, format_interval};
use crate::db::backend::Cell;

fn numeric_bytes(groups: &[u16], weight: i16, sign: u16, dscale: i16) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&(groups.len() as u16).to_be_bytes());
    bytes.extend_from_slice(&weight.to_be_bytes());
    bytes.extend_from_slice(&sign.to_be_bytes());
    bytes.extend_from_slice(&dscale.to_be_bytes());
    for group in groups {
        bytes.extend_from_slice(&group.to_be_bytes());
    }
    bytes
}

#[test]
fn numeric_rendering() {
    // 1.50: groups [1, 5000], weight 0, dscale 2.
    assert_eq!(decode_numeric(&numeric_bytes(&[1, 5000], 0, 0, 2)), "1.50");
    // 0.001: groups [10], weight -1, dscale 3.
    assert_eq!(decode_numeric(&numeric_bytes(&[10], -1, 0, 3)), "0.001");
    // 123456789: groups [1, 2345, 6789], weight 2, dscale 0.
    assert_eq!(
        decode_numeric(&numeric_bytes(&[1, 2345, 6789], 2, 0, 0)),
        "123456789"
    );
    // 10000: groups [1], weight 1.
    assert_eq!(decode_numeric(&numeric_bytes(&[1], 1, 0, 0)), "10000");
    // -0.5: groups [5000], weight -1, dscale 1, negative.
    assert_eq!(
        decode_numeric(&numeric_bytes(&[5000], -1, 0x4000, 1)),
        "-0.5"
    );
    // 0.00: no digits, dscale 2.
    assert_eq!(decode_numeric(&numeric_bytes(&[], 0, 0, 2)), "0.00");
    assert_eq!(decode_numeric(&numeric_bytes(&[], 0, 0xC000, 0)), "NaN");
}

#[test]
fn native_field_decoding_preserves_typed_values() {
    let numeric = numeric_bytes(&[61, 7000], 0, 0, 2);
    assert!(matches!(decode_cell(&Type::NUMERIC,&numeric),Ok(Cell::Text(value)) if value=="61.70"));
    assert_eq!(
        decode_numeric(&numeric_bytes(&[123], -2, 0, 8)),
        "0.00000123"
    );
    let mut timetz = 3_600_000_000i64.to_be_bytes().to_vec();
    timetz.extend(7200i32.to_be_bytes());
    assert!(
        matches!(decode_cell(&Type::TIMETZ,&timetz),Ok(Cell::Text(value)) if value=="01:00:00-02:00")
    );
    let mut interval = 0i64.to_be_bytes().to_vec();
    interval.extend(3i32.to_be_bytes());
    interval.extend(0i32.to_be_bytes());
    assert!(
        matches!(decode_cell(&Type::INTERVAL,&interval),Ok(Cell::Text(value)) if value=="3 days, 0:00:00")
    );
    assert!(decode_cell(&Type::POINT, &[0; 16]).is_err());
}

#[test]
fn interval_rendering() {
    assert_eq!(format_interval(0, 1, 3_661_000_000), "1 day, 1:01:01");
    assert_eq!(format_interval(0, 0, 3_661_000_000), "1:01:01");
    assert_eq!(format_interval(1, 0, 0), "30 days, 0:00:00");
    assert_eq!(format_interval(0, 0, -3_600_000_000), "-1 day, 23:00:00");
    assert_eq!(format_interval(0, 0, 1), "0:00:00.000001");
}
