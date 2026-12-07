use super::super::io::{read_bounded, SourceError};
use std::io::{self, Read};

#[test]
fn bounded_reads_reject_before_storing_extra_bytes_and_preserve_utf8() {
    assert_eq!(read_bounded(&mut "é".as_bytes(), 2).unwrap(), "é");
    assert!(matches!(
        read_bounded(&mut "é".as_bytes(), 1),
        Err(SourceError::TooLarge)
    ));
    assert!(matches!(
        read_bounded(&mut &[0xff][..], 10),
        Err(SourceError::InvalidUtf8)
    ));
    assert_eq!(read_bounded(&mut &b""[..], 0).unwrap(), "");
    assert!(matches!(
        read_bounded(&mut &b"x"[..], 0),
        Err(SourceError::TooLarge)
    ));
    struct Infinite {
        bytes: usize,
    }
    impl Read for Infinite {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            out.fill(b'x');
            self.bytes += out.len();
            Ok(out.len())
        }
    }
    let mut stream = Infinite { bytes: 0 };
    assert!(matches!(
        read_bounded(&mut stream, 10000),
        Err(SourceError::TooLarge)
    ));
    assert_eq!(stream.bytes, 10001);
}
