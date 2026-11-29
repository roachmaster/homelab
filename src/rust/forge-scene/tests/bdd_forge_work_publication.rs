//! Step bindings for features/forge_work_publication.feature, driving the real
//! `forge_work_publication::boot` module, 2-stage recipes, `PublicationFsRequest`
//! `IoClient`, and `boot::memory` in-memory doubles.

use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton, Transient};
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work_publication::boot::memory::{
    register as register_memory, FakeStore, MemoryPublicationFs, MemorySeed, StubExec,
};
use forge_work_publication::boot::{
    register, register_with, BootError, Config, PublicationFsRequest, PublicationFsResponse,
};
use forge_work_publication::jenkins_observer::ObserverExecute;
use forge_work_publication::verifier_parity::VerifierAstPort;
use forge_work_worker::WorkerError;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Default)]
struct World {
    freeze_failed: bool,
    duplicate_refused: bool,
    factories_built: bool,
    register_succeeded: bool,
    construction_error: bool,
    observer_output: Option<Vec<u8>>,
    observer_error: Option<String>,
    executor_calls: usize,
    ast_value: Option<Value>,
    ast_error: Option<String>,
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the publication boot group needs its upstream bindings",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the publication boot group can register alongside upstream memory doubles",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the publication boot module can validate paths without touching disk",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the publication observer can run over an injected executor",
            |_, _| Ok(()),
        )
        .given(
            "the historical verifier factory can parse policy source",
            |_, _| Ok(()),
        )
        .when("publication is staged alone and frozen", |w, _| {
            let reg = Registry::new()
                .register(register(Config::default()).map_err(|e| e.to_string())?)
                .map_err(|e| format!("{:?}", e.reason()))?;
            w.freeze_failed = reg.freeze().is_err();
            Ok(())
        })
        .when(
            "both groups are staged and publication is submitted a second time",
            |w, _| {
                let reg = Registry::new()
                    .register(register_memory(MemorySeed::default()).map_err(|e| e.to_string())?)
                    .map_err(|e| format!("{:?}", e.reason()))?
                    .register(register(Config::default()).map_err(|e| e.to_string())?)
                    .map_err(|e| format!("{:?}", e.reason()))?;
                match reg.register(register(Config::default()).map_err(|e| e.to_string())?) {
                    Ok(_) => w.duplicate_refused = false,
                    Err(rejected) => {
                        w.duplicate_refused = true;
                        let frozen = rejected
                            .into_parts()
                            .0
                            .freeze()
                            .map_err(|e| format!("{e:?}"))?;
                        let (((), up), pub_factories) = frozen.into_factories();
                        let exec = up.process_exec.create().map_err(|e| e.to_string())?;
                        let store = up.store.create().map_err(|e| e.to_string())?;
                        let fs = up.fs.create().map_err(|e| e.to_string())?;
                        let _obs = Singleton::new(
                            pub_factories
                                .observer_exec
                                .bind(exec.clone())
                                .create()
                                .map_err(|e| e.to_string())?,
                        );
                        let _ast = Transient::new(pub_factories.ast_port)
                            .acquire()
                            .map_err(|e| e.to_string())?;
                        let delivery = pub_factories
                            .delivery
                            .bind(store.clone(), fs)
                            .create()
                            .map_err(|e| e.to_string())?;
                        let _ = delivery
                            .fs
                            .execute(PublicationFsRequest::WriteDurableJson {
                                path: PathBuf::from("/var/lib/forge/publication/bdd.json"),
                                value: json!({"ok": true}),
                                group: None,
                                mode: 0o600,
                            })
                            .map_err(|e| e.to_string())?;
                        let _merge = pub_factories
                            .merge
                            .bind(store, exec)
                            .create()
                            .map_err(|e| e.to_string())?;
                        w.factories_built = true;
                    }
                }
                Ok(())
            },
        )
        .when(
            "publication is staged with a nonexistent absolute state directory",
            |w, _| {
                let group = register(Config::new("/nonexistent/forge-bdd-publication-state"))
                    .map_err(|e| e.to_string())?;
                w.register_succeeded = true;
                let frozen = Registry::new()
                    .register(register_memory(MemorySeed::default()).map_err(|e| e.to_string())?)
                    .map_err(|e| format!("{:?}", e.reason()))?
                    .register(group)
                    .map_err(|e| format!("{:?}", e.reason()))?
                    .freeze()
                    .map_err(|e| format!("{e:?}"))?;
                let (((), _up), pub_factories) = frozen.into_factories();
                w.construction_error =
                    matches!(pub_factories.fs.create(), Err(BootError::Construction(_)));
                Ok(())
            },
        )
        .when(
            "the observer runs a command that exits with zero status",
            |w, _| {
                let stub = StubExec::ok(0, b"observer-ok", b"");
                let fs = MemoryPublicationFs::new();
                let store = Arc::new(FakeStore::new());
                let frozen = Registry::new()
                    .register(
                        register_with(Config::default(), stub.clone(), fs, store.clone(), store)
                            .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| format!("{:?}", e.reason()))?
                    .freeze()
                    .map_err(|e| format!("{e:?}"))?;
                let ((), factories) = frozen.into_factories();
                let provider = Singleton::new(
                    factories
                        .observer_exec
                        .create()
                        .map_err(|e| e.to_string())?,
                );
                let obs = provider.acquire().unwrap();
                match obs.execute(&["/usr/bin/jenkins-obs".into()], &[], 5.0) {
                    Ok(bytes) => w.observer_output = Some(bytes),
                    Err(err) => w.observer_error = Some(format!("{err:?}")),
                }
                let fs_client = factories.fs.create().map_err(|e| e.to_string())?;
                let _ = fs_client
                    .execute(PublicationFsRequest::WriteDurableJson {
                        path: PathBuf::from("/var/lib/forge/publication/ok.json"),
                        value: json!({"status": "ok"}),
                        group: None,
                        mode: 0o600,
                    })
                    .map_err(|e| e.to_string())?;
                let _ = matches!(
                    fs_client.execute(PublicationFsRequest::ReadPrivate {
                        path: PathBuf::from("/var/lib/forge/publication/ok.json"),
                        maximum: 1024,
                        owner: None,
                    }),
                    Ok(PublicationFsResponse::Bytes(_))
                );
                w.executor_calls = stub.call_count();
                Ok(())
            },
        )
        .when(
            "the executor reports a time-bound protocol error",
            |w, _| {
                let stub = StubExec::err(WorkerError::Protocol(
                    "command exceeded its time bound".into(),
                ));
                let store = Arc::new(FakeStore::new());
                let frozen = Registry::new()
                    .register(
                        register_with(
                            Config::default(),
                            stub.clone(),
                            MemoryPublicationFs::new(),
                            store.clone(),
                            store,
                        )
                        .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| format!("{:?}", e.reason()))?
                    .freeze()
                    .map_err(|e| format!("{e:?}"))?;
                let ((), factories) = frozen.into_factories();
                let obs = factories
                    .observer_exec
                    .create()
                    .map_err(|e| e.to_string())?;
                if let Err(err) = obs.execute(&["/usr/bin/jenkins-obs".into()], &[], 5.0) {
                    w.observer_error = Some(format!("{err:?}"));
                }
                w.executor_calls = stub.call_count();
                Ok(())
            },
        )
        .when("the observer is given an empty argument list", |w, _| {
            let stub = StubExec::ok(0, b"never-called", b"");
            let store = Arc::new(FakeStore::new());
            let frozen = Registry::new()
                .register(
                    register_with(
                        Config::default(),
                        stub.clone(),
                        MemoryPublicationFs::new(),
                        store.clone(),
                        store,
                    )
                    .map_err(|e| e.to_string())?,
                )
                .map_err(|e| format!("{:?}", e.reason()))?
                .freeze()
                .map_err(|e| format!("{e:?}"))?;
            let ((), factories) = frozen.into_factories();
            let obs = factories
                .observer_exec
                .create()
                .map_err(|e| e.to_string())?;
            if let Err(err) = obs.execute(&[], &[], 5.0) {
                w.observer_error = Some(format!("{err:?}"));
            }
            w.executor_calls = stub.call_count();
            Ok(())
        })
        .when(
            "the historical policy parser reads valid source and then encounters invalid syntax",
            |w, _| {
                let frozen = Registry::new()
                    .register(register_memory(MemorySeed::default()).unwrap())
                    .unwrap()
                    .register(register(Config::default()).unwrap())
                    .unwrap()
                    .freeze()
                    .unwrap();
                let (_, factories) = frozen.into_factories();
                let parser = factories.ast_port.create().unwrap();
                w.ast_value = Some(parser.parse(b"pass\n")?);
                w.ast_error = parser.parse(b"def (").err();
                Ok(())
            },
        )
        .then(
            "freeze fails because an upstream binding is missing",
            |w, _| {
                ensure(
                    w.freeze_failed,
                    "freeze succeeded without upstream bindings",
                )
            },
        )
        .then(
            "the duplicate is refused and the frozen factories construct cleanly",
            |w, _| {
                ensure(
                    w.duplicate_refused,
                    "duplicate publication group was not refused",
                )?;
                ensure(w.factories_built, "frozen factories failed to construct")
            },
        )
        .then(
            "staging succeeds while filesystem factory creation reports a construction error",
            |w, _| {
                ensure(w.register_succeeded, "register did not succeed")?;
                ensure(
                    w.construction_error,
                    "FsFactory::create did not fail with BootError::Construction",
                )
            },
        )
        .then(
            "the observer returns the captured stdout payload",
            |w, _| {
                let bytes = w
                    .observer_output
                    .as_ref()
                    .ok_or("missing observer output")?;
                ensure(
                    bytes == b"observer-ok",
                    format!("unexpected output: {:?}", String::from_utf8_lossy(bytes)),
                )?;
                ensure(
                    w.executor_calls == 1,
                    format!("calls was {}", w.executor_calls),
                )
            },
        )
        .then("the observer reports a timed-out command", |w, _| {
            let err = w.observer_error.as_ref().ok_or("missing observer error")?;
            ensure(
                err.contains("Observer command timed out"),
                format!("unexpected error: {err}"),
            )
        })
        .then(
            "the observer refuses the command with zero executor calls",
            |w, _| {
                let err = w.observer_error.as_ref().ok_or("missing observer error")?;
                ensure(
                    err.contains("Empty observer command"),
                    format!("unexpected error: {err}"),
                )?;
                ensure(
                    w.executor_calls == 0,
                    format!("calls was {}", w.executor_calls),
                )
            },
        )
        .then(
            "the first call yields the parsed module and the second returns the parser error",
            |w, _| {
                let ast = w.ast_value.as_ref().ok_or("missing parsed AST")?;
                ensure(ast["_type"] == "Module", format!("unexpected AST: {ast}"))?;
                let err = w.ast_error.as_ref().ok_or("missing AST syntax error")?;
                ensure(
                    err.contains("Invalid historical verifier syntax"),
                    format!("unexpected AST error: {err}"),
                )
            },
        )
}

#[test]
fn forge_work_publication_feature() {
    let report = verify(
        include_str!("../features/forge_work_publication.feature"),
        &steps(),
    )
    .unwrap_or_else(|errors| panic!("forge_work_publication.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 7);
}
