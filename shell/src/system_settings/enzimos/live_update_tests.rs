use super::*;
use std::sync::Arc;
use tokio::sync::Notify;

struct Service {
    admitted: Option<Arc<Notify>>,
}

#[zbus::interface(name = "dev.enzim.System1")]
impl Service {
    fn get_capabilities(&self) -> String {
        "{}".into()
    }

    fn operation(&self, body: String) -> String {
        let request: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(request["request_id"], "reviewed");
        if let Some(admitted) = &self.admitted {
            assert_eq!(request["action"], "submit");
            admitted.notify_one();
            json!({"state":"queued"}).to_string()
        } else {
            assert_eq!(request["action"], "status");
            json!({"state":"uncertain"}).to_string()
        }
    }

    fn query(&self, body: String) -> String {
        assert!(self.admitted.is_none());
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["query"],
            "live-updates"
        );
        json!({"result":{"job":{"request_id":"reviewed","review_sha256":"a".repeat(64),
            "phase":"complete","result":"applied-restart"}}})
        .to_string()
    }
}

#[tokio::test]
async fn live_update_survives_backend_replacement() {
    // Confine the system bus override to the observer, even under parallel tests.
    const CHILD: &str = "ENZUI_TEST_LIVE_OBSERVER";
    if std::env::var_os(CHILD).is_some() {
        let backend = Backend::connect().await.unwrap();
        let planned = Planned {
            schema: 1,
            operation: "live-update-apply".into(),
            id: "reviewed".into(),
            digest: "b".repeat(64),
            selection: Some(json!({"review_sha256":"a".repeat(64)})),
            reply: Value::Null,
        };
        let result = backend
            .finish(&planned, Duration::from_secs(10))
            .await
            .unwrap();
        assert_eq!(result["status"], "applied-restart");
        return;
    }
    let bus = crate::test_bus::Bus::start();
    let admitted = Arc::new(Notify::new());
    let first = bus
        .serve(
            NAME,
            PATH,
            Service {
                admitted: Some(Arc::clone(&admitted)),
            },
        )
        .await;
    let mut observer = tokio::process::Command::new(std::env::current_exe().unwrap())
        .arg("live_update_survives_backend_replacement")
        .env(CHILD, "1")
        .env("DBUS_SYSTEM_BUS_ADDRESS", &bus.address)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), admitted.notified())
        .await
        .unwrap();
    first.release_name(NAME).await.unwrap();
    let _next = bus.serve(NAME, PATH, Service { admitted: None }).await;
    assert!(observer.wait().await.unwrap().success());
}

/// A backend whose submit reply can be lost after queueing, with a fixed job
/// state and a worker receipt for another request.
struct Scripted {
    lose_submit_reply: bool,
    state: &'static str,
}

#[zbus::interface(name = "dev.enzim.System1")]
impl Scripted {
    fn get_capabilities(&self) -> String {
        "{}".into()
    }

    fn operation(&self, body: String) -> zbus::fdo::Result<String> {
        let request: Value = serde_json::from_str(&body).unwrap();
        if request["action"] == "submit" && self.lose_submit_reply {
            return Err(zbus::fdo::Error::NoReply("reply lost".into()));
        }
        Ok(json!({"state":self.state}).to_string())
    }

    fn query(&self, _body: String) -> String {
        json!({"result":{"job":{"request_id":"earlier","review_sha256":"a".repeat(64),
            "phase":"complete","result":"applied","utc_seconds":u64::MAX}}})
        .to_string()
    }
}

/// Runs this test binary's `name` as a child observing `service` on a private
/// system bus; the child checks that the install stays pending.
async fn observe_in_child(name: &str, service: Scripted) {
    let bus = crate::test_bus::Bus::start();
    let _served = bus.serve(NAME, PATH, service).await;
    let mut observer = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args([name, "--exact"])
        .env("ENZUI_TEST_PENDING_OBSERVER", "1")
        .env("DBUS_SYSTEM_BUS_ADDRESS", &bus.address)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    assert!(observer.wait().await.unwrap().success());
}

/// In the child: an install whose result is unknown ends pending as itself,
/// never as another request's success.
async fn install_stays_pending() -> bool {
    if std::env::var_os("ENZUI_TEST_PENDING_OBSERVER").is_none() {
        return false;
    }
    let backend = Backend::connect().await.unwrap();
    let planned = Planned {
        schema: 1,
        operation: "live-update-apply".into(),
        id: "reviewed".into(),
        digest: "b".repeat(64),
        selection: Some(json!({"review_sha256":"a".repeat(64)})),
        reply: Value::Null,
    };
    let result = backend.finish(&planned, Duration::from_secs(3)).await;
    assert_eq!(
        result,
        Err(Refusal::UncertainUpdate(Box::new(PendingInstall::new(
            "reviewed",
            &"a".repeat(64),
            match &result {
                Err(Refusal::UncertainUpdate(pending)) => pending.submitted_at,
                _ => 0,
            },
        ))))
    );
    true
}

#[tokio::test]
async fn a_lost_submit_reply_leaves_the_install_pending() {
    if install_stays_pending().await {
        return;
    }
    observe_in_child(
        "system_settings::enzimos::live_update_tests::a_lost_submit_reply_leaves_the_install_pending",
        Scripted {
            lose_submit_reply: true,
            state: "uncertain",
        },
    )
    .await;
}

#[tokio::test]
async fn an_observation_timeout_leaves_the_install_pending() {
    if install_stays_pending().await {
        return;
    }
    observe_in_child(
        "system_settings::enzimos::live_update_tests::an_observation_timeout_leaves_the_install_pending",
        Scripted {
            lose_submit_reply: false,
            state: "running",
        },
    )
    .await;
}

#[tokio::test]
async fn a_reconnected_backend_with_another_receipt_leaves_the_install_pending() {
    if install_stays_pending().await {
        return;
    }
    observe_in_child(
        "system_settings::enzimos::live_update_tests::a_reconnected_backend_with_another_receipt_leaves_the_install_pending",
        Scripted {
            lose_submit_reply: false,
            state: "uncertain",
        },
    )
    .await;
}
