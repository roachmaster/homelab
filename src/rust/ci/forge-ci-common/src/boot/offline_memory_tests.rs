use super::{
    register as register_memory, MemoryJenkinsFs, MemorySeed, StubConnection, StubTransport,
};
use crate::boot::{DispatchIoRequest, JenkinsFsRequest};
use forge_core::io_client::IoClient;

#[test]
fn offline_jenkins_memory_doubles_work() {
    let stub_t = StubTransport::default();
    let _ = stub_t.request_count();
    let stub_c = StubConnection::default();
    let _ = IoClient::execute(
        &stub_c,
        DispatchIoRequest {
            path: "/v1/dispatch".into(),
            body: b"{}".to_vec(),
            headers: vec![],
        },
    )
    .unwrap();
    assert_eq!(stub_c.post_count(), 1);
    let mfs = MemoryJenkinsFs::new();
    mfs.seed("/x", b"data");
    assert!(mfs.execute(JenkinsFsRequest::ReadFile("/x".into())).is_ok());
    assert!(mfs
        .execute(JenkinsFsRequest::ReadFile("/y".into()))
        .is_err());
    let _ = register_memory(MemorySeed::default()).unwrap();
}
