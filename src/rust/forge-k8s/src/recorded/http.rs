//! Recorded in-memory `HttpProbeRequest` client backed by the shared cluster state.

use super::fixtures::{RECORDED_HEALTHZ_BODY, RECORDED_HELLO_BODY, RECORDED_READYZ_BODY};
use super::state::ClusterState;
use crate::error::K8sError;
use crate::port::{HttpProbeRequest, HttpProbeResponse};
use forge_core::io_client::IoClient;
use std::sync::{Arc, Mutex};

/// Recorded in-memory `HttpProbeRequest` `IoClient` backed by `RecordedLiveSmokeCluster`.
#[derive(Clone, Debug)]
pub struct RecordedHttpProbeClient {
    pub(super) state: Arc<Mutex<ClusterState>>,
}

impl IoClient for RecordedHttpProbeClient {
    type Request = HttpProbeRequest;
    type Response = HttpProbeResponse;
    type Error = K8sError;

    fn execute(&self, req: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut st = self.state.lock().expect("cluster lock");
        st.events.push(format!("http:get:{}", req.path));
        let has_ready_release = st.releases.values().any(|r| r.ready);
        if !has_ready_release {
            return Ok(HttpProbeResponse {
                status_code: 503,
                body: r#"{"status":"unavailable","reason":"no ready release"}"#.into(),
            });
        }
        match req.path.as_str() {
            "/healthz" => {
                if st.fail_healthz {
                    Ok(HttpProbeResponse {
                        status_code: 503,
                        body: r#"{"status":"unhealthy","service":"forge-hello-service"}"#.into(),
                    })
                } else {
                    Ok(HttpProbeResponse {
                        status_code: 200,
                        body: RECORDED_HEALTHZ_BODY.into(),
                    })
                }
            }
            "/readyz" => {
                if st.fail_readyz {
                    Ok(HttpProbeResponse {
                        status_code: 503,
                        body: r#"{"status":"not_ready","service":"forge-hello-service"}"#.into(),
                    })
                } else {
                    Ok(HttpProbeResponse {
                        status_code: 200,
                        body: RECORDED_READYZ_BODY.into(),
                    })
                }
            }
            "/hello" => {
                if st.fail_hello {
                    Ok(HttpProbeResponse {
                        status_code: 200,
                        body: r#"{"service":"forge-hello-service","version":"0.1.0","status":"error"}"#.into(),
                    })
                } else {
                    Ok(HttpProbeResponse {
                        status_code: 200,
                        body: RECORDED_HELLO_BODY.into(),
                    })
                }
            }
            _ => Ok(HttpProbeResponse {
                status_code: 404,
                body: r#"{"status":"not_found"}"#.into(),
            }),
        }
    }
}
