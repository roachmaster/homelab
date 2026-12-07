use forge_playtest_web::{journal::Session, wire};
use serde_json::json;

#[test]
fn replay_runs_keep_a_second_titles_input_values() {
    let mut journal = Session::new(1);
    journal.record(1, "rotate");
    journal.record(2, "rotate");
    journal.record(3, "drop");
    let wire = serde_json::to_value(journal).unwrap();
    let segment = &wire["segments"][0];
    assert_eq!(
        segment["inputs"],
        json!([{"input":"rotate","ticks":2},{"input":"drop","ticks":1}])
    );
    assert_eq!(segment["final_tick"], 3);
    assert!(wire["complete"].as_bool().unwrap());
}

#[test]
fn archive_reads_keep_the_historical_layout_and_digest_byte_order() {
    let mut record = [0xff; wire::ARCHIVE_READ_SIZE];
    let words =
        std::array::from_fn(|i| u32::from_le_bytes(std::array::from_fn(|j| (i * 4 + j) as u8)));
    wire::archive_read(0x12345678, 513, words, &mut record);
    assert_eq!(&record[..12], b"FGR1\x78\x56\x34\x12\x01\x02\0\0");
    assert_eq!(record[12..], (0..32_u8).collect::<Vec<_>>());
}
