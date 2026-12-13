//! Offline checks for admission, phase scheduling, workspace measurement, coverage inputs, and test-evidence parsing.

mod coverage;
mod offline;
mod phases;
mod receipt_roundtrip;
mod test_evidence;
mod workspace;

pub(crate) use offline::order2_fixture_receipt;
