//! Records exact prepared requests and scripts responses for branch tests.

use crate::io_client::CrudQuery;
use crate::task::{CrudError, CrudRow};
use forge_core::io_client::IoClient;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

type Response = Result<Vec<CrudRow>, CrudError>;

#[derive(Clone, Default)]
pub(crate) struct ScriptedCrudClient {
    pub(crate) requests: Arc<Mutex<Vec<CrudQuery>>>,
    replies: Arc<Mutex<VecDeque<Response>>>,
}

impl ScriptedCrudClient {
    pub(crate) fn reply(&self, result: Response) {
        self.replies.lock().unwrap().push_back(result);
    }
}

impl IoClient for ScriptedCrudClient {
    type Request = CrudQuery;
    type Response = Vec<CrudRow>;
    type Error = CrudError;

    fn execute(&self, query: CrudQuery) -> Response {
        self.requests.lock().unwrap().push(query);
        self.replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected CRUD request")
    }
}
