//! JSON-metadata client for dev.enzim.System1 reviewed jobs.
//! Recovery export owns a sealed descriptor; uncertain outcomes never trigger automatic retry.

use enzimos_shell::i18n::tr;
use serde_json::{Value, json};
use std::time::{Duration, Instant, SystemTime};

const NAME: &str = "dev.enzim.System1";
const PATH: &str = "/dev/enzim/System1";
const REFUSED: &str = "dev.enzim.System1.Refused";

/// Why a backend call did not give a result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The backend refused with one of its public codes.
    Code(String),
    /// The job ended without a known outcome: the system may have changed.
    Uncertain,
    /// An update lost its backend before its result was read. A later receipt
    /// can settle it only when it matches this request.
    UncertainUpdate(Box<PendingInstall>),
    /// The job was cancelled before it started.
    Cancelled,
    /// No backend on this system, or it could not be reached.
    Unavailable,
    /// The backend is there but did not answer a read in time.
    TimedOut,
    /// Observation timed out while the job remained running; its outcome is unknown.
    StillRunning,
    /// Planning failed before mutation; unlike an uncertain job, the system is known unchanged.
    NotPrepared,
    Invalid,
}
impl Refusal {
    pub fn is_uncertain(&self) -> bool {
        matches!(
            self,
            Self::Uncertain | Self::UncertainUpdate(_) | Self::StillRunning
        ) || matches!(self, Self::Code(c) if c == "backend-result-unknown-do-not-retry-automatically")
    }
    pub fn message(&self) -> String {
        match self {
            Self::Code(code) => super::backup_remote::error_message(code),
            Self::Uncertain | Self::UncertainUpdate(_) => tr("shell-enzimos-could-not-confirm-whether-the-change-was-made-check-the-current-stat").into(),
            Self::Cancelled => tr("shell-the-change-was-cancelled").into(),
            Self::Unavailable => tr("shell-the-enzimos-system-service-is-not-available").into(),
            Self::TimedOut => tr("shell-the-enzimos-system-service-took-too-long").into(),
            Self::StillRunning => tr("shell-the-change-is-still-running-check-again-in-a-while").into(),
            Self::NotPrepared => tr("shell-the-system-could-not-prepare-this-change-nothing-was-changed").into(),
            Self::Invalid => tr("shell-the-enzimos-system-service-sent-an-answer-settings-does-not-understand").into(),
        }
    }
}

/// An update request whose result is not known yet: its ID, the reviewed
/// package set and when it was submitted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingInstall {
    id: String,
    review: String,
    submitted_at: u64,
}

impl PendingInstall {
    pub fn new(id: &str, review: &str, submitted_at: u64) -> Self {
        Self {
            id: id.into(),
            review: review.into(),
            submitted_at,
        }
    }
    /// The result a worker receipt records for this request, when the receipt
    /// is this request's and the job has ended.
    pub fn result(&self, receipt: &Value) -> Option<Value> {
        live_update_result(receipt, &self.id, &self.review, self.submitted_at)
    }
}

/// A friendly sentence for each public refusal code.
pub fn code_message(code: &str) -> &'static str {
    match code {
        "not-authorized" => tr("shell-the-change-was-not-authorized-2"),
        "authorization-expired" => tr("shell-authorization-expired"),
        "disk-passphrase-refused" => tr("shell-disk-unlock-passphrase-refused"),
        "disk-secret-refused" => tr("shell-disk-unlock-secret-refused"),
        "disk-passphrase-incomplete" => tr("shell-disk-unlock-passphrase-incomplete"),
        "recovery-key-refused" => tr("shell-recovery-key-refused"),
        "recovery-key-incomplete" => tr("shell-recovery-key-incomplete"),
        "disk-unlock-unavailable" => tr("shell-disk-unlock-unavailable"),
        "disk-unlock-other-version" => tr("shell-disk-unlock-other-version"),
        "disk-tpm-key-unsupported" => tr("shell-disk-unlock-tpm-key-unsupported"),
        "disk-tpm-locked-out" => tr("shell-disk-unlock-tpm-locked-out"),
        "disk-tpm-restart-required" => tr("shell-disk-unlock-tpm-restart-required"),
        "disk-tpm-enrollment-incomplete" => tr("shell-disk-unlock-tpm-enrollment-incomplete"),
        "disk-tpm-removal-incomplete" => tr("shell-disk-unlock-tpm-removal-incomplete"),
        "backup-destination-busy" => tr("shell-the-backup-drive-is-busy-try-again-shortly"),
        "backup-destination-occupied" => tr("shell-backup-place-occupied"),
        "backup-protection-off" => tr("shell-backup-protection-off"),
        "backup-protection-next-update" => tr("shell-backup-protection-next-update"),
        "backup-destination-not-configured" => tr("shell-backups-need-a-drive"),
        "backup-attempt-needs-restart" => tr("shell-backup-needs-restart"),
        "backup-attempt-capacity" => tr("shell-backup-attempts-full"),
        "backup-destination-absent" => {
            tr("shell-the-backup-drive-is-not-connected-connect-it-and-try-again")
        }
        "restore-stopped" => tr("shell-restore-stopped"),
        "restore-not-in-backup" => tr("shell-restore-not-in-backup"),
        "restore-kind-unsupported" => tr("shell-restore-kind-unsupported"),
        "restore-home-unsupported" => {
            tr("shell-restoring-works-for-accounts-whose-home-folder-is-in-home")
        }
        "restore-disk-full" => tr("shell-restore-disk-full"),
        "restore-damaged" => tr("shell-restore-damaged"),
        "restore-write-failed" => tr("shell-restore-write-failed"),
        "restore-source-stopped" => tr("shell-restore-source-stopped"),
        "restore-source-unreadable" => tr("shell-restore-source-unreadable"),
        "restore-helper-lost" | "restore-failed" => tr("shell-restore-failed"),
        "service-busy" | "job-store-busy" => {
            tr("shell-enzimos-is-busy-with-another-change-try-again-in-a-moment")
        }
        "job-plan-changed" => {
            tr("shell-the-system-changed-while-this-was-being-prepared-check-the-current-state-and")
        }
        "job-plan-invalid" | "request-fields" | "request-version" => {
            tr("shell-settings-asked-for-something-the-system-service-does-not-accept")
        }
        "update-restart-required" => tr("shell-live-failed-restart-first"),
        "update-efi-space-insufficient" => tr("shell-update-refused-efi-space"),
        "operation-unavailable" => tr("shell-this-change-is-not-available-on-this-system"),
        "job-not-found" | "job-owner-mismatch" | "job-transition-refused" => {
            tr("shell-the-change-could-not-be-followed-check-the-current-state")
        }
        "backend-result-unknown-do-not-retry-automatically" => {
            tr("shell-enzimos-could-not-confirm-whether-the-change-was-made-check-the-current-stat")
        }
        _ => tr("shell-the-enzimos-system-service-refused-the-change"),
    }
}

/// A next step for a recognized rolling update refusal.
pub fn update_refusal_message(reason: &str) -> Option<&'static str> {
    Some(match reason {
        "boot-generations-full" => tr("shell-update-refused-boot-generations-full"),
        "interrupted-change-needs-review" => tr("shell-update-interrupted-review"),
        "boot-default-mismatch"
        | "the boot default must name the running system before staging a rolling trial" => {
            tr("shell-update-refused-boot-default")
        }
        "unfinished or foreign root retirement requires review"
        | "unfinished or foreign boot retirement requires review" => {
            tr("shell-update-refused-retirement-review")
        }
        _ => return None,
    })
}

pub fn update_failure_message(message: &str) -> String {
    eprintln!("Rolling update installation refused: {message:?}");
    update_refusal_message(message)
        .unwrap_or_else(|| tr("shell-rolling-update-apply-failed"))
        .into()
}

/// A fresh job identifier: 32 lowercase hex digits.
pub fn request_id() -> String {
    use std::io::Read;
    let mut bytes = [0u8; 16];
    let filled = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .is_ok();
    if !filled {
        // The backend also binds each job ID to its caller.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        bytes = (now ^ (u128::from(std::process::id()) << 64)).to_le_bytes();
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// Selection-based operations carry their selection on every step; unselected operations omit
// it.
fn operation_body(
    schema: u32,
    operation: &str,
    action: &str,
    request_id: &str,
    plan: Option<&str>,
    selection: Option<&Value>,
) -> String {
    let mut body = json!({
        "schema": schema,
        "operation": operation,
        "action": action,
        "request_id": request_id,
        "plan_sha256": plan,
        "allow_interaction": true,
    });
    if let Some(selection) = selection {
        body["selection"] = if action == "plan" {
            selection.clone()
        } else {
            Value::Null
        };
    }
    body.to_string()
}

/// The names a backend release lists under `key` in its capabilities.
pub(super) fn names(capabilities: &Value, key: &str) -> Vec<String> {
    capabilities[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

#[derive(Clone, Debug)]
pub struct Backend {
    connection: zbus::Connection,
}

impl Backend {
    /// Connects if this system has the backend; activation starts it.
    pub async fn connect() -> Option<Self> {
        let connection = crate::bus::bounded(zbus::Connection::system())
            .await?
            .ok()?;
        let backend = Self { connection };
        backend.capabilities().await.ok()?;
        Some(backend)
    }
    async fn call(&self, member: &str, body: Option<String>) -> Result<Value, Refusal> {
        let reply = match body {
            Some(body) => {
                self.connection
                    .call_method(Some(NAME), PATH, Some(NAME), member, &(body,))
                    .await
            }
            None => {
                self.connection
                    .call_method(Some(NAME), PATH, Some(NAME), member, &())
                    .await
            }
        };
        let reply = reply.map_err(|error| match error {
            zbus::Error::MethodError(name, message, _) if name.as_str() == REFUSED => {
                Refusal::Code(message.unwrap_or_default())
            }
            _ => Refusal::Unavailable,
        })?;
        let text: String = reply.body().deserialize().map_err(|_| Refusal::Invalid)?;
        serde_json::from_str(&text).map_err(|_| Refusal::Invalid)
    }
    pub async fn backup_setup_client(&self) -> Result<super::backup_setup::Client, String> {
        super::backup_setup::Client::connect(self.connection.clone()).await
    }
    pub async fn recovery_export(&self) -> Result<(Value, std::os::fd::OwnedFd), Refusal> {
        let body = json!({"schema":1,"allow_interaction":true}).to_string();
        let reply = self
            .connection
            .call_method(
                Some(NAME),
                PATH,
                Some(NAME),
                "BackupRecoveryExport",
                &(body,),
            )
            .await
            .map_err(|error| match error {
                zbus::Error::MethodError(name, message, _) if name.as_str() == REFUSED => {
                    Refusal::Code(message.unwrap_or_default())
                }
                _ => Refusal::Unavailable,
            })?;
        let (text, fd): (String, zbus::zvariant::OwnedFd) =
            reply.body().deserialize().map_err(|_| Refusal::Invalid)?;
        let metadata: Value = serde_json::from_str(&text).map_err(|_| Refusal::Invalid)?;
        if metadata["status"] != "backup-recovery-exported" || metadata["sealed_descriptor"] != true
        {
            return Err(Refusal::Invalid);
        }
        Ok((metadata, fd.into()))
    }
    pub async fn recovery_confirm(&self, ticket: String) -> Result<(), Refusal> {
        let result = self.call("BackupRecoveryConfirm", Some(json!({"schema":1,"ticket":ticket,"assertion":"saved-outside-this-computer","allow_interaction":true}).to_string())).await?;
        if result["status"] != "backup-recovery-copy-attested"
            || result["automatic_backup_enabled"] != false
        {
            return Err(Refusal::Invalid);
        }
        Ok(())
    }
    pub async fn capabilities(&self) -> Result<Value, Refusal> {
        crate::bus::bounded(self.call("GetCapabilities", None))
            .await
            .ok_or(Refusal::TimedOut)?
    }
    /// The capabilities, with time for a backend that is still starting.
    pub async fn slow_capabilities(&self) -> Result<Value, Refusal> {
        tokio::time::timeout(crate::bus::SLOW_READ, self.call("GetCapabilities", None))
            .await
            .map_err(|_| Refusal::TimedOut)?
    }
    /// A read-only status query; returns its `result`.
    pub async fn query(&self, name: &str) -> Result<Value, Refusal> {
        self.query_within(name, crate::bus::READ).await
    }
    /// A query that opens a drive or the package databases.
    pub async fn slow_query(&self, name: &str) -> Result<Value, Refusal> {
        self.query_within(name, crate::bus::SLOW_READ).await
    }
    async fn query_within(&self, name: &str, limit: Duration) -> Result<Value, Refusal> {
        let body = json!({"schema": 1, "query": name}).to_string();
        let reply = tokio::time::timeout(limit, self.call("Query", Some(body)))
            .await
            .map_err(|_| Refusal::TimedOut)??;
        reply.get("result").cloned().ok_or(Refusal::Invalid)
    }
    /// Change disk unlock after administrator authentication.
    pub async fn set_disk_unlock(
        &self,
        mode: &str,
        password: &enzui_core::form::SecretText,
        pin: Option<&enzui_core::form::SecretText>,
    ) -> Result<Value, Refusal> {
        use rustix::fs::{MemfdFlags, Mode, SealFlags, fchmod, fcntl_add_seals, memfd_create};
        use std::{
            io::Write,
            os::fd::{AsFd, AsRawFd},
        };

        let fd = memfd_create(
            "enzimos-disk-unlock",
            MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
        )
        .map_err(|_| Refusal::Unavailable)?;
        fchmod(&fd, Mode::RUSR | Mode::WUSR).map_err(|_| Refusal::Unavailable)?;
        let mut file = std::fs::File::from(fd);
        file.write_all(password.expose_secret().as_bytes())
            .map_err(|_| Refusal::Unavailable)?;
        if let Some(pin) = pin {
            file.write_all(b"\0")
                .and_then(|()| file.write_all(pin.expose_secret().as_bytes()))
                .map_err(|_| Refusal::Unavailable)?;
        }
        fcntl_add_seals(
            &file,
            SealFlags::SEAL | SealFlags::GROW | SealFlags::SHRINK | SealFlags::WRITE,
        )
        .map_err(|_| Refusal::Unavailable)?;
        let readonly = std::fs::File::open(format!("/proc/self/fd/{}", file.as_raw_fd()))
            .map_err(|_| Refusal::Unavailable)?;
        drop(file);
        let body = json!({"schema":1,"mode":mode,"allow_interaction":true}).to_string();
        let reply = self
            .connection
            .call_method(
                Some(NAME),
                PATH,
                Some(NAME),
                "DiskUnlock",
                &(body, zbus::zvariant::Fd::from(readonly.as_fd())),
            )
            .await
            .map_err(|error| match error {
                zbus::Error::MethodError(name, message, _) if name.as_str() == REFUSED => {
                    Refusal::Code(message.unwrap_or_default())
                }
                _ => Refusal::Uncertain,
            })?;
        let text: String = reply.body().deserialize().map_err(|_| Refusal::Invalid)?;
        serde_json::from_str(&text).map_err(|_| Refusal::Invalid)
    }
    /// The operations this backend release runs.
    pub async fn operations(&self) -> Vec<String> {
        self.capabilities()
            .await
            .map(|caps| names(&caps, "operations"))
            .unwrap_or_default()
    }
    /// Runs one change to its end and returns the job's `result`.
    pub async fn run(
        &self,
        schema: u32,
        operation: &str,
        selection: Option<Value>,
        patience: Duration,
    ) -> Result<Value, Refusal> {
        let planned = self.plan(schema, operation, selection).await?;
        self.finish(&planned, patience).await
    }
    /// Plans one change without asking for approval; the reply carries any
    /// review the backend offers.
    pub async fn plan(
        &self,
        schema: u32,
        operation: &str,
        selection: Option<Value>,
    ) -> Result<Planned, Refusal> {
        let id = request_id();
        let reply = match self
            .call(
                "Operation",
                Some(operation_body(
                    schema,
                    operation,
                    "plan",
                    &id,
                    None,
                    selection.as_ref(),
                )),
            )
            .await
        {
            Err(Refusal::Code(code))
                if code == "backend-result-unknown-do-not-retry-automatically" =>
            {
                return Err(Refusal::NotPrepared);
            }
            other => other?,
        };
        let digest = reply
            .get("plan_sha256")
            .and_then(Value::as_str)
            .filter(|d| d.len() == 64)
            .ok_or(Refusal::Invalid)?
            .to_owned();
        Ok(Planned {
            schema,
            operation: operation.to_owned(),
            id,
            digest,
            selection,
            reply,
        })
    }
    /// Submits a plan (the one step that asks an administrator) and follows
    /// it to its end.
    pub async fn finish(&self, planned: &Planned, patience: Duration) -> Result<Value, Refusal> {
        self.finish_observed(planned, patience, |_| {}, |_| {})
            .await
    }
    /// Asks a running job to stop; `finish` then returns how it ended.
    pub async fn stop(&self, planned: &Planned) -> Result<(), Refusal> {
        let body = operation_body(
            planned.schema,
            &planned.operation,
            "cancel",
            &planned.id,
            Some(&planned.digest),
            planned.selection.as_ref(),
        );
        self.call("Operation", Some(body)).await.map(drop)
    }

    pub(super) async fn finish_observed(
        &self,
        planned: &Planned,
        patience: Duration,
        mut on_phase: impl FnMut(super::UpdateJobPhase),
        mut on_state: impl FnMut(&Value),
    ) -> Result<Value, Refusal> {
        let step = |action: &str, plan: Option<&str>| {
            operation_body(
                planned.schema,
                &planned.operation,
                action,
                &planned.id,
                plan,
                planned.selection.as_ref(),
            )
        };
        on_phase(super::UpdateJobPhase::AwaitingApproval);
        let submitted_at = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs())
            .ok();
        let deadline = Instant::now() + patience;
        let live_review = planned
            .selection
            .as_ref()
            .and_then(|selection| selection["review_sha256"].as_str())
            .filter(|_| planned.operation == "live-update-apply")
            .zip(submitted_at);
        let mut state = match self
            .call("Operation", Some(step("submit", Some(&planned.digest))))
            .await
        {
            Ok(state) => state,
            // A refusal means nothing was queued. Any other failure can follow a
            // queued update whose reply was lost: observe it, never resubmit.
            Err(Refusal::Code(code)) => return Err(Refusal::Code(code)),
            Err(other) => match live_review {
                Some((review, submitted_at)) => {
                    return self
                        .follow_live_update(planned, review, submitted_at, deadline)
                        .await;
                }
                None => return Err(other),
            },
        };
        let mut wait = Duration::from_secs(1);
        let mut admitted = false;
        loop {
            on_state(&state);
            match state.get("state").and_then(Value::as_str) {
                Some("completed") => {
                    return Ok(state.get("result").cloned().unwrap_or(Value::Null));
                }
                Some("refused" | "failed") if live_review.is_some() => {
                    return Ok(terminal_failure(&state));
                }
                Some("cancelled") => return Err(Refusal::Cancelled),
                Some("uncertain") => {
                    if let Some((review, submitted_at)) = live_review {
                        return self
                            .follow_live_update(planned, review, submitted_at, deadline)
                            .await;
                    }
                    return Err(Refusal::Uncertain);
                }
                Some(
                    "queued" | "running" | "capturing" | "transferring" | "finishing"
                    | "validating",
                ) => {
                    if !admitted {
                        admitted = true;
                        on_phase(super::UpdateJobPhase::Installing);
                    }
                }
                Some("planned") => {}
                _ => return Err(Refusal::Invalid),
            }
            if Instant::now() >= deadline {
                return Err(match live_review {
                    Some((review, submitted_at)) => {
                        Refusal::UncertainUpdate(Box::new(PendingInstall {
                            id: planned.id.clone(),
                            review: review.to_owned(),
                            submitted_at,
                        }))
                    }
                    None => Refusal::StillRunning,
                });
            }
            tokio::time::sleep(wait).await;
            // Treat a timed-out status as unknown.
            let status = tokio::time::timeout(
                Duration::from_secs(60),
                self.call("Operation", Some(step("status", None))),
            )
            .await
            .unwrap_or_else(|_| Err(Refusal::Code("service-busy".into())));
            state = match status {
                Ok(state) => {
                    wait = Duration::from_secs(1);
                    state
                }
                // A busy or locked backend may withhold status while the job continues; keep
                // observing.
                Err(Refusal::Code(code)) if status_withheld(&code) => {
                    if admitted && let Some((review, submitted_at)) = live_review {
                        return self
                            .follow_live_update(planned, review, submitted_at, deadline)
                            .await;
                    }
                    wait = Duration::from_secs(10);
                    continue;
                }
                Err(refusal) => {
                    if admitted && let Some((review, submitted_at)) = live_review {
                        return self
                            .follow_live_update(planned, review, submitted_at, deadline)
                            .await;
                    }
                    return Err(match refusal {
                        Refusal::Code(code) if code != "job-not-found" => Refusal::Code(code),
                        _ => Refusal::Uncertain,
                    });
                }
            };
        }
    }

    async fn follow_live_update(
        &self,
        planned: &Planned,
        review: &str,
        submitted_at: u64,
        deadline: Instant,
    ) -> Result<Value, Refusal> {
        // The worker outlives the backend when an update replaces it. Use the
        // worker's durable receipt to finish observing the same reviewed job.
        // A reachable backend that shows no progress ends the wait sooner than
        // one that is still restarting.
        let reconnect = Duration::from_secs(120);
        let restarting = Duration::from_secs(600);
        let mut progressed = Instant::now();
        let mut reachable = true;
        loop {
            let now = Instant::now();
            let patience = if reachable { reconnect } else { restarting };
            if now >= deadline || now.duration_since(progressed) >= patience {
                return Err(Refusal::UncertainUpdate(Box::new(PendingInstall {
                    id: planned.id.clone(),
                    review: review.to_owned(),
                    submitted_at,
                })));
            }
            // Observe the original request on the new service. Never resubmit it.
            let reconcile = async {
                let Some(backend) = Backend::connect().await else {
                    return Followed::Unreachable;
                };
                let body = operation_body(
                    planned.schema,
                    &planned.operation,
                    "status",
                    &planned.id,
                    None,
                    planned.selection.as_ref(),
                );
                if let Ok(state) = backend.call("Operation", Some(body)).await {
                    match state["state"].as_str() {
                        Some("completed") => return Followed::Done(Ok(state["result"].clone())),
                        Some("cancelled") => return Followed::Done(Err(Refusal::Cancelled)),
                        Some("refused" | "failed") => {
                            return Followed::Done(Ok(terminal_failure(&state)));
                        }
                        _ => {}
                    }
                }
                let Ok(view) = backend.query("live-updates").await else {
                    return Followed::Reachable;
                };
                let job = &view["job"];
                if let Some(result) = live_update_result(job, &planned.id, review, submitted_at) {
                    return Followed::Done(Ok(result));
                }
                if matches_live_update(job, &planned.id, review, submitted_at)
                    && matches!(job["phase"].as_str(), Some("queued" | "running"))
                {
                    return Followed::Progress;
                }
                Followed::Reachable
            };
            let remaining = deadline.saturating_duration_since(now);
            let followed = tokio::time::timeout(remaining.min(Duration::from_secs(30)), reconcile)
                .await
                .unwrap_or(Followed::Unreachable);
            match followed {
                Followed::Done(result) => return result,
                Followed::Progress => {
                    progressed = Instant::now();
                    reachable = true;
                }
                Followed::Reachable => reachable = true,
                Followed::Unreachable => reachable = false,
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    /// Takes a home snapshot now (`Job` schema 2, one administrator
    /// approval) and returns its number.
    pub async fn snapshot_home(&self) -> Result<u64, Refusal> {
        let body = json!({"schema": 2, "operation": "home-history-create", "action": "submit", "request_id": request_id(), "allow_interaction": true});
        let reply = match self.call("Job", Some(body.to_string())).await {
            Err(Refusal::Unavailable) => return Err(Refusal::Uncertain),
            other => other?,
        };
        match reply.get("state").and_then(Value::as_str) {
            Some("completed") => reply
                .get("snapshot")
                .and_then(Value::as_u64)
                .ok_or(Refusal::Invalid),
            Some("cancelled") => Err(Refusal::Cancelled),
            _ => Err(Refusal::Uncertain),
        }
    }
}

/// What one look at a restarted backend showed about a followed update.
enum Followed {
    Done(Result<Value, Refusal>),
    Progress,
    Reachable,
    Unreachable,
}

fn terminal_failure(state: &Value) -> Value {
    let message = state["result"]["message"]
        .as_str()
        .or_else(|| state["message"].as_str())
        .or_else(|| state["result"].as_str())
        .unwrap_or("live update failed");
    json!({"status":"failed","message":message})
}

fn matches_live_update(job: &Value, id: &str, review: &str, submitted_at: u64) -> bool {
    // Only a receipt that names this request is its result. One without an
    // ID, from older workers, could belong to another attempt and stays unknown.
    job["review_sha256"].as_str() == Some(review)
        && job["request_id"].as_str() == Some(id)
        && job["utc_seconds"]
            .as_u64()
            .is_none_or(|updated| updated >= submitted_at)
}

fn live_update_result(job: &Value, id: &str, review: &str, submitted_at: u64) -> Option<Value> {
    if !matches_live_update(job, id, review, submitted_at) {
        return None;
    }
    match job["phase"].as_str()? {
        "complete" => Some(json!({"status":job["result"].as_str()?})),
        "failed" | "refused" => Some(terminal_failure(job)),
        "interrupted" => Some(json!({"status":"interrupted"})),
        _ => None,
    }
}

#[cfg(test)]
#[test]
fn live_update_receipt_must_match_the_review_and_be_terminal() {
    let review = "a".repeat(64);
    let mut job =
        json!({"review_sha256":review,"phase":"complete","result":"applied","utc_seconds":51});
    assert_eq!(live_update_result(&job, "current", &review, 50), None);
    job["request_id"] = json!("current");
    assert_eq!(
        live_update_result(&job, "current", &"b".repeat(64), 50),
        None
    );
    assert_eq!(live_update_result(&job, "current", &review, 52), None);
    job["result"] = json!("applied-restart");
    assert_eq!(live_update_result(&job, "other", &review, 50), None);
    assert_eq!(
        live_update_result(&job, "current", &review, 50),
        Some(json!({"status":"applied-restart"}))
    );
    job["phase"] = json!("refused");
    job["result"] = json!("Restart to finish the previous update first");
    assert_eq!(
        live_update_result(&job, "current", &review, 50),
        Some(json!({"status":"failed","message":job["result"]}))
    );
    job["phase"] = json!("running");
    assert_eq!(live_update_result(&job, "current", &review, 50), None);
}

fn status_withheld(code: &str) -> bool {
    matches!(code, "not-authorized" | "service-busy" | "job-store-busy")
}

/// A planned change awaiting its submit.
#[derive(Clone, Debug)]
pub struct Planned {
    schema: u32,
    operation: String,
    id: String,
    digest: String,
    selection: Option<Value>,
    /// The backend's whole plan reply.
    pub reply: Value,
}

impl Planned {
    /// A plan that only the demo backend shows; it cannot be submitted.
    pub fn demo(reply: Value) -> Self {
        Self {
            schema: 0,
            operation: String::new(),
            id: String::new(),
            digest: String::new(),
            selection: None,
            reply,
        }
    }
}

/// `Query power-policy`: only the fixed action names are kept.
pub fn critical_battery(value: &Value) -> Option<super::CriticalBattery> {
    let known = |action: &str| super::CRITICAL_ACTIONS.contains(&action);
    let list = |key: &str| -> Vec<String> {
        value
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|a| known(a))
            .map(str::to_owned)
            .collect()
    };
    let configured = value
        .get("configured_action")
        .and_then(Value::as_str)
        .filter(|a| known(a))?
        .to_owned();
    Some(super::CriticalBattery {
        configured,
        supported: list("supported_actions"),
        risky: list("risk_acknowledgement_required"),
    })
}

pub(super) fn tmp_storage(value: &Value) -> Option<super::TemporaryStorage> {
    let mode = |value: &Value| {
        value
            .as_str()
            .filter(|mode| matches!(*mode, "ram" | "disk"))
            .map(str::to_owned)
    };
    let configured = match value.get("configured")? {
        Value::Null => None,
        value => Some(mode(value)?),
    };
    Some(super::TemporaryStorage {
        active: mode(&value["active"])?,
        configured,
    })
}

/// `Query memory-policy`: only the fixed preset names are kept.
pub fn memory_policy(value: &Value) -> Option<super::MemoryPolicy> {
    let known = |mode: &str| super::MEMORY_MODES.contains(&mode);
    let mode = value
        .get("mode")
        .and_then(Value::as_str)
        .filter(|m| known(m))?
        .to_owned();
    let mut available: Vec<String> = value
        .get("available_modes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|m| known(m))
        .map(str::to_owned)
        .collect();
    if available.is_empty() {
        available = super::MEMORY_MODES
            .iter()
            .map(|m| (*m).to_owned())
            .collect();
    }
    if !available.contains(&mode) {
        available.insert(0, mode.clone());
    }
    let service = value.get("service");
    let field = |key: &str| service.and_then(|s| s.get(key));
    Some(super::MemoryPolicy {
        mode,
        available,
        active_state: field("ActiveState")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned(),
        running_mode: field("EffectiveMode")
            .and_then(Value::as_str)
            .filter(|m| known(m))
            .map(str::to_owned),
        memory_bytes: field("MemoryCurrent")
            .and_then(Value::as_u64)
            .filter(|b| *b < u64::MAX / 2),
        protected_names: value["protected_process_names"]
            .as_array()
            .filter(|names| names.len() <= 64)
            .and_then(|names| {
                let parsed: Option<Vec<String>> = names
                    .iter()
                    .map(|name| {
                        name.as_str()
                            .filter(|name| {
                                !name.is_empty()
                                    && name.len() <= 15
                                    && name
                                        .bytes()
                                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
                            })
                            .map(str::to_owned)
                    })
                    .collect();
                parsed.map(|mut names| {
                    names.sort();
                    names.dedup();
                    names
                })
            }),
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RecoveryPreparation {
    #[default]
    Preparing,
    Interrupted,
    Retryable,
}

/// State of first-boot recovery preparation reported by systemd.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryJob {
    BuildImage,
    PublishEnvironment,
    PublicationFailed,
    /// The last publication was skipped: the startup partition has no room for it.
    NoSpace,
}

impl RecoveryJob {
    pub fn is_active(self) -> bool {
        matches!(self, Self::BuildImage | Self::PublishEnvironment)
    }
}

/// What an interrupted system update left behind, as `Query system` reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UpdateRecovery {
    #[default]
    None,
    /// An administrator can discard the unfinished version from Settings.
    Recoverable,
    /// Only temporary boot files are left to clean up.
    BootFiles,
    /// Something other than an update is unfinished; it needs review.
    ReviewRequired,
}

/// `Query system`, as the About and Updates pages use it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SystemState {
    pub os: String,
    pub release: Option<String>,
    pub kernel: String,
    pub firmware: String,
    /// Package name and version, in the backend's order.
    pub packages: Vec<(String, String)>,
    pub generations: Vec<Generation>,
    /// `None`: still running the initial installation.
    pub current_generation: Option<String>,
    pub recovery_images_ready: bool,
    pub recovery_job: Option<RecoveryJob>,
    pub recovery_preparation: RecoveryPreparation,
    pub update_recovery: UpdateRecovery,
    pub rolling_update: Option<RollingUpdate>,
    pub last_update_check: Option<chrono::DateTime<chrono::Utc>>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MigrationReview {
    pub iso: String,
    pub overwrites: u64,
    pub retired: u64,
    pub preserved: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdatePackage {
    pub name: String,
    pub version: String,
}

impl UpdatePackage {
    fn from_list(value: &Value) -> Vec<Self> {
        fn field(value: &Value) -> Option<String> {
            value
                .as_str()
                .filter(|text| {
                    !text.is_empty() && text.len() <= 160 && !text.chars().any(char::is_control)
                })
                .map(str::to_owned)
        }

        value
            .as_array()
            .into_iter()
            .flatten()
            .take(64)
            .filter_map(|row| {
                Some(Self {
                    name: field(&row["name"])?,
                    version: field(&row["version"])?,
                })
            })
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RollingUpdate {
    InProgress,
    Waiting,
    Current,
    Available {
        count: u64,
        removals: u64,
        review_sha256: String,
        migration: Option<MigrationReview>,
        packages: Vec<UpdatePackage>,
        removed_packages: Vec<UpdatePackage>,
    },
    Postponed,
    Restart,
    ManualTrial,
    Failed(String),
}
impl RollingUpdate {
    fn from_json(value: &Value) -> Option<Self> {
        let migration = match value["source"].as_str() {
            Some("rolling") => None,
            Some("migration") if value["status"] == "available" => Some(MigrationReview {
                iso: text(&value["iso"]),
                overwrites: value["overwrite_count"].as_u64()?,
                retired: value["retire_count"].as_u64()?,
                preserved: value["preserve_count"].as_u64()?,
            }),
            Some("migration") => None,
            _ => return None,
        };
        Some(match value["status"].as_str() {
            Some("up-to-date") => Self::Current,
            Some("available") => match (
                value["count"].as_u64(),
                value["removal_count"].as_u64(),
                value["rolling_review_sha256"].as_str(),
            ) {
                (Some(count), Some(removals), Some(review_sha256)) => Self::Available {
                    count,
                    removals,
                    review_sha256: review_sha256.to_owned(),
                    migration,
                    packages: UpdatePackage::from_list(&value["packages"]),
                    removed_packages: UpdatePackage::from_list(&value["removals"]),
                },
                _ => Self::Waiting,
            },
            Some("postponed") => Self::Postponed,
            Some("prepared-not-rebooted") => Self::Restart,
            Some("prepared-manual-boot") => Self::ManualTrial,
            Some("failed") => Self::Failed(text(&value["message"])),
            _ => Self::Waiting,
        })
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Generation {
    pub name: String,
    pub state: String,
    pub ordinal: i64,
    pub kernels: Vec<String>,
    pub confirmed: bool,
}

fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.chars().take(160).collect(),
        Value::Null => String::new(),
        other => other.to_string().chars().take(160).collect(),
    }
}

impl SystemState {
    pub fn from_json(value: &Value) -> Self {
        let os = match value.get("os") {
            Some(Value::Object(os)) => os
                .get("PRETTY_NAME")
                .or_else(|| os.get("pretty_name"))
                .or_else(|| os.get("NAME"))
                .or_else(|| os.get("name"))
                .map(text)
                .unwrap_or_default(),
            Some(other) => text(other),
            None => String::new(),
        };
        let packages = match value.get("packages") {
            Some(Value::Object(map)) => map
                .iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| (text(&Value::String(k.clone())), text(v)))
                .take(16)
                .collect(),
            _ => Vec::new(),
        };
        let generations = value
            .get("generations")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .take(32)
                    .map(|g| Generation {
                        name: g.get("name").map(text).unwrap_or_default(),
                        state: g.get("state").map(text).unwrap_or_default(),
                        ordinal: g.get("ordinal").and_then(Value::as_i64).unwrap_or(0),
                        kernels: match g.get("kernels") {
                            Some(Value::Array(k)) => k.iter().map(text).take(4).collect(),
                            Some(Value::Object(k)) => k.keys().take(4).cloned().collect(),
                            Some(other) if !other.is_null() => vec![text(other)],
                            _ => Vec::new(),
                        },
                        confirmed: g.get("confirmed").and_then(Value::as_bool).unwrap_or(false),
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self {
            os,
            release: ["VERSION_ID", "BUILD_ID"].into_iter().find_map(|key| {
                let release = value["os"][key].as_str()?.trim();
                (!release.is_empty() && !release.chars().any(char::is_control))
                    .then(|| release.chars().take(64).collect())
            }),
            kernel: value.get("kernel").map(text).unwrap_or_default(),
            firmware: value.get("firmware").map(text).unwrap_or_default(),
            packages,
            generations,
            current_generation: value
                .get("current_generation")
                .filter(|v| !v.is_null())
                .map(text),
            rolling_update: if value["update_in_progress"].as_bool() == Some(true) {
                Some(RollingUpdate::InProgress)
            } else {
                RollingUpdate::from_json(&value["updates"])
            },
            last_update_check: None,
            recovery_preparation: match value["recovery_preparation"].as_str() {
                Some("interrupted") => RecoveryPreparation::Interrupted,
                Some("retryable") => RecoveryPreparation::Retryable,
                _ => RecoveryPreparation::Preparing,
            },
            update_recovery: match value["update_recovery"].as_str() {
                Some("recoverable") if value["update_recovery_detail"] == "boot-files" => {
                    UpdateRecovery::BootFiles
                }
                Some("recoverable") => UpdateRecovery::Recoverable,
                Some("review-required") => UpdateRecovery::ReviewRequired,
                _ => UpdateRecovery::None,
            },
            recovery_job: None,
            // A flag or a count of ready images, depending on the backend release.
            recovery_images_ready: match value.get("recovery_images_ready") {
                Some(Value::Bool(ready)) => *ready,
                Some(Value::Number(count)) => count.as_u64().is_some_and(|n| n > 0),
                _ => false,
            },
        }
    }
}

/// `Query history` and `Query backups`, for the History & Backups page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Safety {
    pub home_history: bool,
    pub home_history_state: String,
    pub root_snapshots: Option<u64>,
    pub home_snapshots: Option<u64>,
    pub latest_home: Option<String>,
    /// Why the fields above are unknown, when `history` could not be read.
    pub history_error: Option<String>,
    pub local_configured: bool,
    pub remote_configured: bool,
    /// The network share copy (`remote`), set up or not.
    pub remote: super::backup_remote::RemoteShare,
    pub schedule_enabled: bool,
    pub recovery_copy_state: String,
    pub recovery_available: bool,
    pub setup_available: bool,
    /// A backup can replace this whole system. Not on a computer that starts
    /// from its own signed partitions.
    pub whole_system_restore: bool,
    pub candidates: Option<Vec<super::backup_setup::Candidate>>,
    pub keep_last: Option<u64>,
    pub backup_retention: Option<super::backups::BackupRetention>,
    pub local_cleanup: Option<super::backups::Cleanup>,
    pub remote_cleanup: Option<super::backups::Cleanup>,
    pub last_backup: Option<super::backups::LastBackup>,
    pub next_run: Option<String>,
    pub destination_label: Option<String>,
    pub destination_free: Option<u64>,
    pub repository_bytes: Option<u64>,
    /// Snapshot lists (system, home), when the backend offers `snapshots`.
    pub lists: Option<(Vec<super::backups::Snapshot>, Vec<super::backups::Snapshot>)>,
    /// Recovery points, when the backend offers `backup-points`.
    pub points: Option<Vec<super::backups::Point>>,
    pub points_error: Option<String>,
    /// The list could not be read only because another system job is running.
    pub points_busy: bool,
    /// Lists this system offers that [`Lists`] brings after the page.
    pub lists_points: bool,
    pub lists_candidates: bool,
    /// How many home snapshots future cleanup keeps, when reported.
    pub home_retention: Option<super::backups::Retention>,
    /// The operations this backend runs (`GetCapabilities`).
    pub operations: Vec<String>,
    /// How the last backup run ended: `ok`, `waiting-for-drive`, `failed`.
    pub run_state: String,
    /// When that state began, the last success, and the failure text.
    pub run_since: Option<i64>,
    pub last_success: Option<i64>,
    pub run_code: Option<String>,
    /// Separate volumes skipped by the last completed backup.
    pub folders_left_out: Vec<String>,
    pub more_left_out: bool,
    /// The last copy to the share or server failed.
    pub copy_failed: bool,
    /// A backup running now, whoever started it.
    pub running: Option<crate::backup_activity::Running>,
    /// Where backups are written: `drive`, `share`, or `None` when neither is
    /// ready. `primary_reported` is false for backends without the field.
    pub primary: Option<String>,
    pub primary_reported: bool,
    pub recovery_exclude_uuid: Option<String>,
    /// Space the backups used on the drive at the last cleanup.
    pub repository_measured: Option<u64>,
    /// The limit is smaller than one backup.
    pub budget_over: bool,
    /// Files waiting to be removed from the backup drive.
    pub pending_removals: u64,
    /// The drive is connected and verified now.
    pub destination_available: bool,
}
/// The parts of [`Safety`] that open drives, read after the page.
#[derive(Clone, Debug)]
pub struct Lists {
    pub points: Option<Result<Vec<super::backups::Point>, String>>,
    /// Another system job kept the points from being read this time.
    pub points_busy: bool,
    pub candidates: Option<Vec<super::backup_setup::Candidate>>,
}

impl Safety {
    /// Shows what the reading before had until new lists arrive, and its
    /// history if that could not be read now.
    pub fn keep_from(&mut self, previous: &Self) {
        if self.history_error.is_some() && previous.history_error.is_none() {
            self.history_error = None;
            self.home_history = previous.home_history;
            self.home_history_state.clone_from(&previous.home_history_state);
            self.root_snapshots = previous.root_snapshots;
            self.home_snapshots = previous.home_snapshots;
            self.latest_home.clone_from(&previous.latest_home);
            self.home_retention = previous.home_retention;
        }
        if self.lists_points {
            self.points.clone_from(&previous.points);
            self.points_error.clone_from(&previous.points_error);
            self.points_busy = previous.points_busy;
        }
        if self.lists_candidates {
            self.candidates.clone_from(&previous.candidates);
        }
    }
    pub fn set_lists(&mut self, lists: Lists) {
        // A list already on screen stays while another job holds the drive.
        let keep = lists.points_busy && self.points.is_some();
        if let Some(points) = lists.points.filter(|_| !keep) {
            self.points_busy = lists.points_busy;
            (self.points, self.points_error) = match points {
                Ok(points) => (Some(points), None),
                Err(error) => (None, Some(error)),
            };
        }
        if self.lists_candidates {
            self.candidates = lists.candidates;
        }
    }
    pub fn from_json(history: &Value, backups: &Value) -> Self {
        let count = |key: &str| {
            history
                .get(key)
                .and_then(|v| v.get("snapshots"))
                .and_then(Value::as_u64)
        };
        Self {
            home_history: history
                .pointer("/home_history/enabled")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            home_history_state: history
                .pointer("/home_history/state")
                .map(text)
                .unwrap_or_default(),
            root_snapshots: count("root"),
            home_snapshots: count("home"),
            latest_home: history
                .pointer("/home/latest")
                .filter(|v| !v.is_null())
                .map(text),
            history_error: None,
            local_configured: backups
                .get("local_configured")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            remote_configured: backups
                .get("remote_configured")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            remote: super::backup_remote::RemoteShare::from_json(&backups["remote"]),
            schedule_enabled: backups
                .get("schedule_enabled")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            recovery_copy_state: backups
                .pointer("/recovery_copy/state")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned(),
            recovery_available: false,
            setup_available: false,
            whole_system_restore: backups["whole_system_restore"] != false,
            candidates: None,
            keep_last: backups.get("keep_last").and_then(Value::as_u64),
            backup_retention: backups
                .pointer("/retention/policy")
                .and_then(super::backups::BackupRetention::from_json),
            local_cleanup: backups
                .pointer("/retention/last_cleanup/local")
                .and_then(super::backups::Cleanup::from_json),
            remote_cleanup: backups
                .pointer("/retention/last_cleanup/remote")
                .and_then(super::backups::Cleanup::from_json),
            last_backup: super::backups::last_backup(backups),
            next_run: backups.get("next_run").filter(|v| !v.is_null()).map(text),
            destination_label: backups
                .get("destination_label")
                .and_then(Value::as_str)
                .filter(|label| !label.trim().is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    super::backup_drives::destination_name(
                        backups.get("destination_uuid")?.as_str()?,
                    )
                }),
            destination_free: backups
                .get("destination_free_bytes")
                .and_then(Value::as_u64),
            repository_bytes: backups.get("repository_bytes").and_then(Value::as_u64),
            lists: None,
            points: None,
            points_error: None,
            points_busy: false,
            lists_points: false,
            lists_candidates: false,
            home_retention: history
                .get("home_retention")
                .and_then(super::backups::Retention::from_json),
            operations: Vec::new(),
            run_state: backups
                .pointer("/run/state")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            run_since: backups.pointer("/run/since").and_then(Value::as_i64),
            folders_left_out: backups
                .pointer("/run/folders_left_out")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            more_left_out: backups.pointer("/run/more_left_out") == Some(&Value::Bool(true)),
            last_success: backups.pointer("/run/last_success").and_then(Value::as_i64),
            running: crate::backup_activity::Running::from_status(backups),
            primary: backups
                .get("primary")
                .and_then(Value::as_str)
                .filter(|primary| matches!(*primary, "drive" | "share"))
                .map(str::to_owned),
            primary_reported: backups.get("primary").is_some(),
            recovery_exclude_uuid: backups
                .get("recovery_save_exclude_uuid")
                .and_then(Value::as_str)
                .map(str::to_owned),
            copy_failed: backups
                .pointer("/remote_copy/state")
                .and_then(Value::as_str)
                == Some("failed"),
            run_code: backups
                .pointer("/run/code")
                .and_then(Value::as_str)
                .map(|s| s.chars().filter(|c| !c.is_control()).take(160).collect()),
            repository_measured: backups
                .get("repository_bytes_measured")
                .and_then(Value::as_u64),
            budget_over: backups
                .pointer("/budget/over")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            pending_removals: backups
                .get("pending_removals")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            destination_available: backups
                .get("destination_available")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }
    }
    /// Waiting for the backup drive to be connected.
    /// The newest run failed: no backup succeeded since that failure began.
    pub fn failed_since_success(&self) -> bool {
        self.run_state == "failed"
            && match (self.run_since, self.last_success) {
                (Some(failed), Some(succeeded)) => failed > succeeded,
                _ => true,
            }
    }
    /// The last backup is complete, but a program still holds its drive.
    pub fn drive_still_in_use(&self) -> bool {
        self.run_state == "ok" && self.run_code.as_deref() == Some("backup-destination-busy")
    }
    /// Backups go only to the network share.
    pub fn share_only(&self) -> bool {
        !self.local_configured && self.remote_configured
    }
    /// The network share receives the backups themselves.
    pub fn share_primary(&self) -> bool {
        self.primary.as_deref() == Some("share")
    }
    /// "Back up now" and the schedule have somewhere to write.
    pub fn can_back_up(&self) -> bool {
        if self.primary_reported {
            self.primary.is_some()
        } else {
            self.local_configured
        }
    }
    pub fn waiting_for_drive(&self) -> bool {
        self.run_state == "waiting-for-drive" && !self.destination_available
    }
    pub fn destination(&self) -> bool {
        self.local_configured || self.remote_configured
    }
    pub fn offers(&self, operation: &str) -> bool {
        self.operations.iter().any(|known| known == operation)
    }
}

/// One NetworkManager connection as the backend sees its trust.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrustRow {
    pub connection: String,
    pub name: String,
    pub active: bool,
    pub trusted: bool,
}
pub fn trust_rows(value: &Value) -> Vec<TrustRow> {
    value
        .get("connections")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .take(256)
                .filter_map(|row| {
                    Some(TrustRow {
                        connection: row.get("connection")?.as_str()?.to_owned(),
                        name: row.get("name").map(text).unwrap_or_default(),
                        active: row.get("active").and_then(Value::as_bool).unwrap_or(false),
                        trusted: row.get("trusted").and_then(Value::as_bool).unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod update_failure_tests {}

#[cfg(test)]
mod backup_scope_tests {
    use super::*;

    #[test]
    fn folders_left_out_of_the_last_backup_are_listed() {
        let run = |run: Value| {
            let safety = Safety::from_json(&Value::Null, &serde_json::json!({ "run": run }));
            (safety.folders_left_out, safety.more_left_out)
        };
        assert_eq!(
            run(serde_json::json!({"folders_left_out": ["/home/user/Videos"], "more_left_out": true})),
            (vec!["/home/user/Videos".to_owned()], true)
        );
        assert_eq!(
            run(serde_json::json!({"folders_left_out": null, "more_left_out": null})),
            (Vec::new(), false)
        );
    }
}

#[cfg(test)]
mod live_update_tests;
