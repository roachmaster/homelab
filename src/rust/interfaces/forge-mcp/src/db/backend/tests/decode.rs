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

#[test]
fn q17_slice4_decode_cell_covers_all_pg_types_arrays_domains_and_errors() {
    use tokio_postgres::types::{Kind, Type};

    // Scalar wire types: BOOL, INT2, INT4, INT8, OID, FLOAT4, FLOAT8
    assert_eq!(decode_cell(&Type::BOOL, &[1]).unwrap(), Cell::Bool(true));
    assert_eq!(decode_cell(&Type::INT2, &(-7i16).to_be_bytes()).unwrap(), Cell::Int(-7));
    assert_eq!(decode_cell(&Type::INT4, &42i32.to_be_bytes()).unwrap(), Cell::Int(42));
    assert_eq!(decode_cell(&Type::INT8, &999i64.to_be_bytes()).unwrap(), Cell::Int(999));
    assert_eq!(decode_cell(&Type::OID, &123u32.to_be_bytes()).unwrap(), Cell::Int(123));
    assert!(matches!(decode_cell(&Type::FLOAT4, &1.5f32.to_be_bytes()).unwrap(), Cell::Float(v) if (v - 1.5).abs() < 1e-6));
    assert!(matches!(decode_cell(&Type::FLOAT8, &2.25f64.to_be_bytes()).unwrap(), Cell::Float(v) if (v - 2.25).abs() < 1e-9));

    // UUID, DATE (days since 2000-01-01), TIME (us since midnight), TIMESTAMP, TIMESTAMPTZ
    let uuid_bytes = [0x12u8; 16];
    assert_eq!(
        decode_cell(&Type::UUID, &uuid_bytes).unwrap(),
        Cell::Text("12121212-1212-1212-1212-121212121212".into())
    );
    assert_eq!(
        decode_cell(&Type::DATE, &0i32.to_be_bytes()).unwrap(),
        Cell::Text("2000-01-01".into())
    );
    assert_eq!(
        decode_cell(&Type::TIME, &3_661_000_000i64.to_be_bytes()).unwrap(),
        Cell::Text("01:01:01".into())
    );
    assert_eq!(
        decode_cell(&Type::TIME, &3_661_000_123i64.to_be_bytes()).unwrap(),
        Cell::Text("01:01:01.000123".into())
    );
    assert_eq!(
        decode_cell(&Type::TIMESTAMP, &0i64.to_be_bytes()).unwrap(),
        Cell::Text("2000-01-01T00:00:00".into())
    );
    assert_eq!(
        decode_cell(&Type::TIMESTAMPTZ, &0i64.to_be_bytes()).unwrap(),
        Cell::Text("2000-01-01T00:00:00+00:00".into())
    );

    // TIMETZ with subsecond & negative zone offset (east of UTC -> "+")
    let mut timetz_sub = 3_600_000_500i64.to_be_bytes().to_vec();
    timetz_sub.extend((-3600i32).to_be_bytes());
    assert_eq!(
        decode_cell(&Type::TIMETZ, &timetz_sub).unwrap(),
        Cell::Text("01:00:00.000500+01:00".into())
    );

    // BYTEA, JSON, JSONB (version byte 1 prefix), TEXT / VARCHAR / invalid UTF-8
    assert_eq!(
        decode_cell(&Type::BYTEA, b"\xde\xad").unwrap(),
        Cell::Bytes(vec![0xde, 0xad])
    );
    assert_eq!(
        decode_cell(&Type::JSON, br#"{"k":1}"#).unwrap(),
        Cell::Json(serde_json::json!({"k": 1}))
    );
    assert_eq!(
        decode_cell(&Type::JSONB, b"\x01{\"k\":2}").unwrap(),
        Cell::Json(serde_json::json!({"k": 2}))
    );
    assert_eq!(
        decode_cell(&Type::TEXT, b"hello").unwrap(),
        Cell::Text("hello".into())
    );
    assert!(decode_cell(&Type::TEXT, &[0xff, 0xfe]).is_err());

    // Special numeric edge cases: truncated, Infinity, -Infinity
    assert_eq!(decode_numeric(&[0, 1]), "0");
    assert_eq!(decode_numeric(&numeric_bytes(&[], 0, 0xD000, 0)), "Infinity");
    assert_eq!(decode_numeric(&numeric_bytes(&[], 0, 0xF000, 0)), "-Infinity");

    // Enum and Domain custom Postgres Types
    let enum_ty = Type::new("status_enum".into(), 99001, Kind::Enum(vec!["open".into()]), "public".into());
    assert_eq!(decode_cell(&enum_ty, b"open").unwrap(), Cell::Text("open".into()));
    let dom_ty = Type::new("pos_int".into(), 99002, Kind::Domain(Type::INT4), "public".into());
    assert_eq!(decode_cell(&dom_ty, &77i32.to_be_bytes()).unwrap(), Cell::Int(77));

    // Arrays: empty array, 1D array with NULL and element, error cases (ndims > 6, wrong oid, dim=0, bad element)
    let mut empty_arr = Vec::new();
    empty_arr.extend(0i32.to_be_bytes()); // ndims = 0
    empty_arr.extend(0i32.to_be_bytes()); // flags
    empty_arr.extend((Type::INT4.oid() as i32).to_be_bytes());
    assert_eq!(
        decode_cell(&Type::INT4_ARRAY, &empty_arr).unwrap(),
        Cell::Array(Vec::new())
    );

    let mut arr_1d = Vec::new();
    arr_1d.extend(1i32.to_be_bytes()); // ndims = 1
    arr_1d.extend(1i32.to_be_bytes()); // has_null
    arr_1d.extend((Type::INT4.oid() as i32).to_be_bytes());
    arr_1d.extend(2i32.to_be_bytes()); // dim len = 2
    arr_1d.extend(1i32.to_be_bytes()); // lower bound
    arr_1d.extend((-1i32).to_be_bytes()); // NULL
    arr_1d.extend(4i32.to_be_bytes()); // len 4
    arr_1d.extend(1234i32.to_be_bytes());
    assert_eq!(
        decode_cell(&Type::INT4_ARRAY, &arr_1d).unwrap(),
        Cell::Array(vec![Cell::Null, Cell::Int(1234)])
    );

    // Invalid arrays rejected cleanly
    let mut too_many_dims = Vec::new();
    too_many_dims.extend(7i32.to_be_bytes());
    too_many_dims.extend(0i32.to_be_bytes());
    too_many_dims.extend((Type::INT4.oid() as i32).to_be_bytes());
    assert!(decode_cell(&Type::INT4_ARRAY, &too_many_dims).is_err());

    let mut wrong_oid = Vec::new();
    wrong_oid.extend(0i32.to_be_bytes());
    wrong_oid.extend(0i32.to_be_bytes());
    wrong_oid.extend((Type::TEXT.oid() as i32).to_be_bytes());
    assert!(decode_cell(&Type::INT4_ARRAY, &wrong_oid).is_err());

    let mut zero_dim = Vec::new();
    zero_dim.extend(1i32.to_be_bytes());
    zero_dim.extend(0i32.to_be_bytes());
    zero_dim.extend((Type::INT4.oid() as i32).to_be_bytes());
    zero_dim.extend(0i32.to_be_bytes());
    zero_dim.extend(1i32.to_be_bytes());
    assert!(decode_cell(&Type::INT4_ARRAY, &zero_dim).is_err());
}
