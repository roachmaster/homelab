use super::*;

#[test]
fn sha1_vectors() {
    assert_eq!(sha1_hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
    assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
    assert_eq!(
        sha1_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
    );
}

#[test]
fn source_map_blob_identity() {
    let files = vec![
        SnapshotFileData {
            path: "empty.txt".to_string(),
            kind: "file".to_string(),
            data: Vec::new(),
            executable: false,
        },
        SnapshotFileData {
            path: "hello.txt".to_string(),
            kind: "file".to_string(),
            data: b"hello\n".to_vec(),
            executable: true,
        },
        SnapshotFileData {
            path: "link".to_string(),
            kind: "link".to_string(),
            data: b"hello.txt".to_vec(),
            executable: false,
        },
    ];
    let map = source_map(&files);
    assert_eq!(
        map["empty.txt"],
        (
            "100644".to_string(),
            "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391".to_string()
        )
    );
    assert_eq!(
        map["hello.txt"],
        (
            "100755".to_string(),
            "ce013625030ba8dba906f756967f9e9ca394464a".to_string()
        )
    );
    assert_eq!(map["link"].0, "120000");
}
