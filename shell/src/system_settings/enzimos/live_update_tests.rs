use super::*;
use std::sync::Arc;
use tokio::sync::Notify;

struct Service {
    admitted: Option<Arc<Notify>>,
}

#[zbus::interface(name = "org.enzimos.System1")]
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
