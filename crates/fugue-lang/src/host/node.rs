//! A deployment node: it stores bundles, runs one show and switches between
//! shows (`docs/DISTRIBUTED.md` §11.5, §12 and §14).
//!
//! `state/node.json` is the only durable record. It names a new show as
//! `current` only after that show has started and settled, so a crash at any
//! earlier point resumes the old one.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use fugue_lang_core::bundle::{
    Bundle, BundleError, BundleRef, Digest, HEADER_BYTES, MAX_ENTRIES, MAX_MANIFEST_BYTES,
    MAX_TOTAL_BYTES,
};
use fugue_lang_core::dist::delivery::{
    Announcement, Begun, Failure, Fingerprint, Identity, Outcome, Target, Upload,
};
use fugue_lang_core::sdk::Registry;
use fugue_lang_library::venue::ReleasePolicy;
use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue, json};

use crate::host::bundle::{PreparedShow, prepare};
use crate::host::show::{Outputs, ShowThread, release_policy};

const STATE_FORMAT: u32 = 1;
const SETTLE_POLL: Duration = Duration::from_millis(10);
const FAULT_POLL: Duration = Duration::from_millis(50);

pub struct NodeConfig {
    pub name: String,
    pub data_root: PathBuf,
    pub peers: BTreeMap<String, Identity>,
    pub outputs: Outputs,
    /// How long a new show must run before it replaces the previous one.
    pub settle: Duration,
}

/// The durable state.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Record {
    format: u32,
    current: Option<BundleRef>,
    previous: Option<BundleRef>,
    last_good: Option<BundleRef>,
    /// Whether `current` should be running. `stop` clears it.
    run: bool,
    /// The transaction in progress, written before each stage's side effects.
    transaction: Option<Transaction>,
    /// The last deployment that was committed, so a retry is recognised.
    committed: Option<(String, String)>,
    last_error: Option<LastError>,
    restart_count: u64,
    /// Set by an orderly shutdown and cleared while the node runs.
    clean: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Transaction {
    id: String,
    kind: Kind,
    stage: Stage,
    target: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Deploy,
    Stop,
    Rollback,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Stage {
    Receiving,
    Verifying,
    Preparing,
    Switching,
    Stopping,
    RollingBack,
}

impl Stage {
    fn name(self) -> &'static str {
        match self {
            Self::Receiving => "receiving",
            Self::Verifying => "verifying",
            Self::Preparing => "preparing",
            Self::Switching => "switching",
            Self::Stopping => "stopping",
            Self::RollingBack => "rolling_back",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct LastError {
    code: String,
    message: String,
    stage: String,
}

impl From<&Failure> for LastError {
    fn from(failure: &Failure) -> Self {
        Self {
            code: failure.code.clone(),
            message: failure.message.clone(),
            stage: failure.stage.clone(),
        }
    }
}

struct Active {
    show: Arc<PreparedShow>,
    thread: ShowThread,
}

struct Inner {
    record: Record,
    running: Option<Active>,
    /// Neither the current show nor a fallback could be started, or the stored
    /// state is unusable.
    faulted: bool,
    /// The stored state could not be read. Nothing may overwrite it.
    unreadable: Option<Failure>,
}

pub struct Node {
    config: NodeConfig,
    registry: Registry,
    inner: Mutex<Inner>,
    /// Held while the running show changes.
    switch: Mutex<()>,
    /// Whether a transaction is in progress.
    busy: AtomicBool,
    closing: AtomicBool,
    _lock: File,
}

fn storage(action: &str, path: &Path, error: impl std::fmt::Display) -> Failure {
    Failure::new(
        "E_DEPLOY_STORAGE",
        "storage",
        format!("cannot {action} `{}`: {error}", path.display()),
    )
}

fn refused(stage: Stage) -> impl Fn(BundleError) -> Failure {
    move |error| Failure::new(error.code, stage.name(), error.message)
}

/// Abort at a named point, so tests can crash a node there. Debug builds only.
fn crash_point(name: &str) {
    if cfg!(debug_assertions) && std::env::var("FUGUE_NODE_CRASH_AT").is_ok_and(|at| at == name) {
        std::process::abort();
    }
}

impl Node {
    /// Open the data root, recover from whatever the last process was doing
    /// and resume the current show.
    ///
    /// A show that cannot be resumed, or state that cannot be read, is
    /// reported by `status`. Only a data root that cannot be used at all is an
    /// error.
    pub fn open(mut config: NodeConfig, registry: Registry) -> Result<Arc<Self>, Failure> {
        let root = config.data_root.clone();
        for directory in ["bundles", "state"] {
            let path = root.join(directory);
            fs::create_dir_all(&path).map_err(|error| storage("create", &path, error))?;
        }
        let path = root.join("state/lock");
        let lock = File::create(&path).map_err(|error| storage("create", &path, error))?;
        lock.try_lock()
            .map_err(|_| storage("open", &root, "another node is using it"))?;
        for directory in ["staging", "prepared"] {
            let path = root.join(directory);
            if path.exists() {
                fs::remove_dir_all(&path).map_err(|error| storage("clear", &path, error))?;
            }
            fs::create_dir_all(&path).map_err(|error| storage("create", &path, error))?;
        }
        config.outputs.track(root.join("state/outputs.json"));

        let (record, unreadable) = match read_record(&root.join("state/node.json")) {
            Ok(record) => (record, None),
            Err(failure) => (Record::default(), Some(failure)),
        };
        let node = Arc::new(Self {
            config,
            registry,
            inner: Mutex::new(Inner {
                record,
                running: None,
                faulted: unreadable.is_some(),
                unreadable,
            }),
            switch: Mutex::new(()),
            busy: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            _lock: lock,
        });
        node.recover()?;
        let watched = Arc::downgrade(&node);
        std::thread::Builder::new()
            .name("fugue-watch".to_owned())
            .spawn(move || watch(&watched))
            .map_err(|error| storage("start a thread for", &root, error))?;
        Ok(node)
    }

    fn recover(&self) -> Result<(), Failure> {
        let released = self.config.outputs.recover();
        if self.inner().unreadable.is_some() {
            return Ok(());
        }
        let mut record = self.inner().record.clone();
        // A new data root has format 0 and nothing to recover.
        if record.format != 0 && !record.clean {
            let stage = record
                .transaction
                .as_ref()
                .map_or("running", |transaction| transaction.stage.name());
            record.last_error = Some(LastError {
                code: "E_NODE_CRASH".to_owned(),
                message: "the node process ended unexpectedly".to_owned(),
                stage: stage.to_owned(),
            });
        }
        if let Err(message) = released {
            // The crash is the cause, so it stays the reported error.
            eprintln!("fugue node: {message}");
            record.last_error.get_or_insert(LastError {
                code: "E_DEPLOY_RELEASE".to_owned(),
                message,
                stage: "recovering".to_owned(),
            });
        }
        record.transaction = None;
        record.clean = false;
        let current = record.current.clone().filter(|_| record.run);
        record.restart_count += u64::from(current.is_some());
        self.save(record)?;
        self.collect_garbage();
        let Some(current) = current else {
            return Ok(());
        };
        let _switch = self.lock_switch();
        match self.load(&current) {
            Ok(show) => {
                if let Err(error) = self.start(show) {
                    let failure = Failure::new("E_DEPLOY_START", "recovering", error);
                    self.fall_back(failure);
                }
            }
            // The stored bundle is damaged or no longer fits this host.
            // Choosing another show is the operator's decision.
            Err(failure) => self.fault(&failure),
        }
        Ok(())
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().expect("no code panics with this lock")
    }

    fn lock_switch(&self) -> MutexGuard<'_, ()> {
        self.switch.lock().expect("no code panics with this lock")
    }

    fn bundle_dir(&self, digest: &str) -> PathBuf {
        let name = digest.trim_start_matches("blake3:");
        self.config.data_root.join("bundles").join(name)
    }

    fn load(&self, bundle: &BundleRef) -> Result<Arc<PreparedShow>, Failure> {
        let directory = self.bundle_dir(&bundle.digest);
        let damaged = |message: String| storage("use the stored bundle", &directory, message);
        let stored = Bundle::open(&directory).map_err(|error| damaged(error.to_string()))?;
        if stored.manifest().reference().digest != bundle.digest {
            return Err(damaged("it holds a different bundle".to_owned()));
        }
        prepare(&stored, &self.registry)
            .map(Arc::new)
            .map_err(refused(Stage::Preparing))
    }

    /// Start a show and make it the running one. `switch` must be held.
    fn start(&self, show: Arc<PreparedShow>) -> Result<(), String> {
        let store = self
            .config
            .data_root
            .join("prepared")
            .join(show.bundle.digest.trim_start_matches("blake3:"));
        let thread = ShowThread::start(
            show.clone(),
            self.registry.clone(),
            self.config.outputs.clone(),
            store,
        )?;
        self.inner().running = Some(Active { show, thread });
        Ok(())
    }

    /// Stop the running show, if any, and release its devices.
    fn halt(&self) -> Result<(), Failure> {
        let running = self.inner().running.take();
        running
            .map_or(Ok(()), |active| active.thread.stop())
            .map_err(|error| Failure::new("E_DEPLOY_RELEASE", "stopping", error))
    }

    /// Persist a record, then make it current.
    fn save(&self, mut record: Record) -> Result<(), Failure> {
        if let Some(failure) = &self.inner().unreadable {
            return Err(failure.clone());
        }
        record.format = STATE_FORMAT;
        let path = self.config.data_root.join("state/node.json");
        let bytes = serde_json::to_vec_pretty(&record).expect("a record is serializable");
        write_atomic(&path, &bytes).map_err(|error| storage("write", &path, error))?;
        self.inner().record = record;
        Ok(())
    }

    /// Save a record that describes what has already happened. If the disk
    /// refuses it, the node still has to go on with the truth.
    fn note(&self, record: Record) {
        if let Err(failure) = self.save(record.clone()) {
            eprintln!("fugue node: {failure}");
            let mut inner = self.inner();
            inner.record = record;
            inner.record.last_error = Some(LastError::from(&failure));
        }
    }

    fn fault(&self, failure: &Failure) {
        self.inner().faulted = true;
        let mut record = self.inner().record.clone();
        record.transaction = None;
        record.last_error = Some(failure.into());
        self.note(record);
    }

    /// The current show failed outside a deployment. Run the previous one
    /// instead, if there is one. `switch` must be held.
    fn fall_back(&self, failure: Failure) {
        eprintln!("fugue node: {failure}");
        let mut record = self.inner().record.clone();
        let target = record
            .previous
            .clone()
            .filter(|previous| Some(previous) != record.current.as_ref());
        let Some(target) = target else {
            record.last_error = Some(LastError::from(&failure));
            self.note(record);
            return;
        };
        let restored = self
            .load(&target)
            .map_err(|failure| failure.message)
            .and_then(|show| self.start(show));
        match restored {
            Ok(()) => {
                // Forgetting the failed show stops two bad shows from
                // replacing each other for ever.
                record.current = Some(target.clone());
                record.last_good = Some(target);
                record.previous = None;
                record.last_error = Some(LastError::from(&failure));
                self.note(record);
            }
            Err(error) => self.fault(&Failure::new(
                "E_DEPLOY_ROLLBACK",
                &failure.stage,
                format!(
                    "{}; the previous show did not start either: {error}",
                    failure.message
                ),
            )),
        }
    }

    /// Delete bundles that nothing refers to. Failing to is harmless: the next
    /// deployment tries again.
    fn collect_garbage(&self) {
        let record = self.inner().record.clone();
        let mut keep = [&record.current, &record.previous, &record.last_good]
            .into_iter()
            .flatten()
            .map(|bundle| bundle.digest.clone())
            .collect::<Vec<_>>();
        keep.extend(
            record
                .transaction
                .and_then(|transaction| transaction.target),
        );
        for directory in ["bundles", "prepared"] {
            let entries = fs::read_dir(self.config.data_root.join(directory));
            for entry in entries.into_iter().flatten().flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !keep.contains(&format!("blake3:{name}")) {
                    let _ = fs::remove_dir_all(entry.path());
                }
            }
        }
    }

    /// End the running show in an orderly way. The next start resumes it.
    pub fn shut_down(&self) {
        self.closing.store(true, Ordering::Release);
        let _switch = self.lock_switch();
        if let Err(failure) = self.halt() {
            eprintln!("fugue node: {failure}");
        }
        if self.inner().unreadable.is_none() {
            let record = Record {
                clean: true,
                transaction: None,
                ..self.inner().record.clone()
            };
            self.note(record);
        }
    }

    pub fn status_json(&self) -> JsonValue {
        let inner = self.inner();
        let record = &inner.record;
        let running = inner
            .running
            .as_ref()
            .filter(|active| active.thread.fault().is_none());
        let runtime = if inner.faulted {
            "faulted"
        } else if running.is_some() {
            "running"
        } else if record.current.is_some() {
            "stopped"
        } else {
            "idle"
        };
        let last_error = inner
            .unreadable
            .as_ref()
            .map(LastError::from)
            .or_else(|| record.last_error.clone());
        let health = if inner.faulted {
            "faulted"
        } else if last_error.is_some() {
            "degraded"
        } else {
            "ok"
        };
        json!({
            "node": self.config.name,
            "runtime": runtime,
            "transaction": record.transaction,
            "current": record.current,
            "previous": record.previous,
            "last_good": record.last_good,
            "release": running.map(|active| match release_policy(&active.show) {
                ReleasePolicy::Stop => "stop",
                ReleasePolicy::Hold => "hold",
            }),
            "health": health,
            "restart_count": record.restart_count,
            "last_error": last_error,
        })
    }
}

/// Notice when the running show fails on its own.
fn watch(node: &Weak<Node>) {
    loop {
        std::thread::sleep(FAULT_POLL);
        let Some(node) = node.upgrade() else {
            return;
        };
        if node.closing.load(Ordering::Acquire) {
            return;
        }
        // While a switch holds this, it looks after the show itself.
        let Ok(_switch) = node.switch.try_lock() else {
            continue;
        };
        let fault = node
            .inner()
            .running
            .as_ref()
            .and_then(|active| active.thread.fault());
        if let Some(error) = fault {
            let failure = Failure::new("E_DEPLOY_RUNTIME", "running", error);
            if let Err(release) = node.halt() {
                eprintln!("fugue node: {release}");
            }
            node.fall_back(failure);
        }
    }
}

/// The right to change what the node runs. Only one exists at a time.
struct Change {
    node: Arc<Node>,
    id: String,
    kind: Kind,
    target: Option<String>,
}

impl Drop for Change {
    fn drop(&mut self) {
        // Every path that finishes clears the transaction already. This is for
        // a change that was dropped half way.
        let record = self.node.inner().record.clone();
        if record.transaction.is_some() {
            self.node.note(Record {
                transaction: None,
                ..record
            });
        }
        self.node.busy.store(false, Ordering::Release);
    }
}

impl Change {
    fn begin(
        node: &Arc<Node>,
        id: &str,
        kind: Kind,
        target: Option<String>,
    ) -> Result<Self, Failure> {
        if let Some(failure) = &node.inner().unreadable {
            return Err(failure.clone());
        }
        if node.busy.swap(true, Ordering::AcqRel) {
            return Err(Failure::new(
                "E_DEPLOY_BUSY",
                "session",
                "another deployment command is in progress",
            ));
        }
        Ok(Self {
            node: node.clone(),
            id: id.to_owned(),
            kind,
            target,
        })
    }

    /// Journal the stage that is about to begin.
    fn enter(&self, stage: Stage) -> Result<(), Failure> {
        let record = self.node.inner().record.clone();
        self.node.save(Record {
            transaction: Some(Transaction {
                id: self.id.clone(),
                kind: self.kind,
                stage,
                target: self.target.clone(),
            }),
            ..record
        })?;
        crash_point(stage.name());
        Ok(())
    }

    /// End the transaction with a failure that left the running show alone.
    fn fail(&self, failure: &Failure) {
        let record = self.node.inner().record.clone();
        self.node.note(Record {
            transaction: None,
            last_error: Some(failure.into()),
            ..record
        });
        self.node.collect_garbage();
    }

    /// Replace the running show, putting it back if the new one fails.
    fn switch(&self, show: Arc<PreparedShow>, stage: Stage) -> Outcome {
        let node = &self.node;
        let _switch = node.lock_switch();
        if let Err(failure) = self.enter(stage) {
            self.fail(&failure);
            return Err(failure);
        }
        let old = node
            .inner()
            .running
            .as_ref()
            .filter(|active| active.thread.fault().is_none())
            .map(|active| active.show.clone());
        let released = node.halt().err();
        crash_point("stopped");

        let bundle = show.bundle.clone();
        let started = node
            .start(show)
            .map_err(|error| Failure::new("E_DEPLOY_START", stage.name(), error))
            .and_then(|()| {
                crash_point("started");
                self.settle(stage)
            })
            .and_then(|()| self.commit(&bundle, released.as_ref()));
        let mut failure = match started {
            Ok(()) => {
                crash_point("committed");
                node.collect_garbage();
                return Ok(node.status_json());
            }
            Err(failure) => failure,
        };
        if let Err(release) = node.halt() {
            eprintln!("fugue node: {release}");
        }

        let restored = match old {
            None => None,
            // Told to exit: leave the devices released.
            Some(_) if node.closing.load(Ordering::Acquire) => Some(false),
            Some(old) => match node.start(old) {
                Ok(()) => Some(true),
                Err(error) => {
                    failure.code = "E_DEPLOY_ROLLBACK".to_owned();
                    failure.message.push_str(&format!(
                        "; the previous show did not restart either: {error}"
                    ));
                    node.inner().faulted = true;
                    Some(false)
                }
            },
        };
        self.fail(&failure);
        failure.details = Some(json!({
            "restored": restored,
            "runtime": node.status_json()["runtime"],
        }));
        Err(failure)
    }

    /// Wait until the new show has run for the settle time without failing.
    fn settle(&self, stage: Stage) -> Result<(), Failure> {
        let deadline = Instant::now() + self.node.config.settle;
        loop {
            let fault = if self.node.closing.load(Ordering::Acquire) {
                Some("the node is shutting down".to_owned())
            } else {
                let inner = self.node.inner();
                inner
                    .running
                    .as_ref()
                    .and_then(|active| active.thread.fault())
            };
            if let Some(error) = fault {
                return Err(Failure::new("E_DEPLOY_START", stage.name(), error));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            std::thread::sleep(left.min(SETTLE_POLL));
        }
    }

    fn commit(&self, bundle: &BundleRef, released: Option<&Failure>) -> Result<(), Failure> {
        let old = self.node.inner().record.clone();
        let replaced = old.current.clone().filter(|current| current != bundle);
        self.node.save(Record {
            current: Some(bundle.clone()),
            // Deploying the current show again must not forget the one before.
            previous: replaced.or(old.previous.clone()),
            last_good: Some(bundle.clone()),
            run: true,
            transaction: None,
            committed: (self.kind == Kind::Deploy)
                .then(|| (self.id.clone(), bundle.digest.clone())),
            last_error: released.map(LastError::from),
            ..old
        })?;
        self.node.inner().faulted = false;
        Ok(())
    }
}

struct Incoming {
    change: Option<Change>,
    announcement: Announcement,
    staging: PathBuf,
    file: File,
    expected: u64,
    received: u64,
    bundle: Option<Bundle>,
    show: Option<Arc<PreparedShow>>,
}

impl Drop for Incoming {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.staging);
    }
}

impl Incoming {
    fn change(&self) -> &Change {
        self.change.as_ref().expect("only `switch` takes it")
    }

    fn node(&self) -> &Arc<Node> {
        &self.change().node
    }

    fn packed(&self) -> PathBuf {
        self.staging.join("bundle.fgb")
    }
}

impl Upload for Incoming {
    fn write(&mut self, bytes: &[u8]) -> Result<(), Failure> {
        self.received += bytes.len() as u64;
        if self.received > self.expected {
            return Err(Failure::new(
                "E_BUNDLE_LIMIT",
                Stage::Receiving.name(),
                "the upload is larger than announced",
            ));
        }
        self.file
            .write_all(bytes)
            .map_err(|error| storage("write", &self.packed(), error))
    }

    fn verify(&mut self) -> Result<(), Failure> {
        const STAGE: Stage = Stage::Verifying;
        self.change().enter(STAGE)?;
        let tree = self.staging.join("tree");
        let bundle = Bundle::unpack(&self.packed(), &tree).map_err(refused(STAGE))?;
        let digest = bundle.manifest().reference().digest;
        if digest != self.announcement.digest {
            return Err(Failure::new(
                "E_BUNDLE_HASH",
                STAGE.name(),
                format!("expected {}, received {digest}", self.announcement.digest),
            ));
        }
        let target = &bundle.manifest().node().name;
        if *target != self.node().config.name {
            return Err(Failure::new(
                "E_DEPLOY_IDENTITY",
                STAGE.name(),
                format!(
                    "the bundle is for node `{target}`, this is `{}`",
                    self.node().config.name
                ),
            ));
        }
        let installed = self.node().bundle_dir(&digest);
        if installed.exists() {
            // Installed bundles never change, so a good copy is kept as it is.
            if let Ok(bundle) = Bundle::open(&installed) {
                self.bundle = Some(bundle);
                return Ok(());
            }
            fs::remove_dir_all(&installed)
                .map_err(|error| storage("replace", &installed, error))?;
        }
        sync_tree(&tree)
            .and_then(|()| fs::rename(&tree, &installed))
            .and_then(|()| sync_parent(&installed))
            .map_err(|error| storage("install", &installed, error))?;
        self.bundle = Some(Bundle::open(&installed).map_err(refused(STAGE))?);
        Ok(())
    }

    fn prepare(&mut self) -> Result<(), Failure> {
        self.change().enter(Stage::Preparing)?;
        let bundle = self.bundle.as_ref().expect("verify runs before prepare");
        let show = prepare(bundle, &self.node().registry).map_err(refused(Stage::Preparing))?;
        self.show = Some(Arc::new(show));
        Ok(())
    }

    fn switch(mut self: Box<Self>) -> Outcome {
        let show = self.show.take().expect("prepare runs before switch");
        let change = self.change.take().expect("switch runs once");
        change.switch(show, Stage::Switching)
    }

    fn abandon(self: Box<Self>, reason: &Failure) {
        self.change().fail(reason);
    }
}

/// A node served over the deployment protocol.
pub struct NodeTarget(pub Arc<Node>);

impl Target for NodeTarget {
    fn node(&self) -> &str {
        &self.0.config.name
    }

    fn identity(&self, peer: &Fingerprint) -> Option<Identity> {
        self.0.config.peers.get(&peer.to_string()).cloned()
    }

    fn status(&self) -> JsonValue {
        self.0.status_json()
    }

    fn stop(&self, txn_id: &str) -> Outcome {
        let node = &self.0;
        let change = Change::begin(node, txn_id, Kind::Stop, None)?;
        let _switch = node.lock_switch();
        // A full disk must not keep the show running, so go on without a
        // journal. A crash would then resume the show, which `stop` can end.
        if let Err(failure) = change.enter(Stage::Stopping) {
            eprintln!("fugue node: {failure}");
        }
        let released = node.halt();
        node.inner().faulted = false;
        let record = node.inner().record.clone();
        node.save(Record {
            run: false,
            transaction: None,
            last_error: released.as_ref().err().map(LastError::from),
            ..record
        })?;
        released.map_err(|mut failure| {
            failure.details = Some(json!({ "runtime": node.status_json()["runtime"] }));
            failure
        })?;
        Ok(node.status_json())
    }

    fn rollback(&self, txn_id: &str) -> Outcome {
        let node = &self.0;
        let record = node.inner().record.clone();
        let target = record
            .previous
            .filter(|previous| Some(previous) != record.current.as_ref());
        let change = Change::begin(
            node,
            txn_id,
            Kind::Rollback,
            target.as_ref().map(|bundle| bundle.digest.clone()),
        )?;
        let Some(target) = target else {
            return Err(Failure::new(
                "E_DEPLOY_NO_ROLLBACK",
                Stage::RollingBack.name(),
                "there is no previous show to go back to",
            ));
        };
        // Checked while the current show is still running.
        let show = node.load(&target).inspect_err(|error| change.fail(error))?;
        change.switch(show, Stage::RollingBack)
    }

    fn begin(&self, announcement: Announcement) -> Result<Begun, Failure> {
        const STAGE: Stage = Stage::Receiving;
        let node = &self.0;
        let digest = Digest::parse_id(&announcement.digest).map_err(refused(STAGE))?;
        let retried = (announcement.txn_id.clone(), announcement.digest.clone());
        if node.inner().record.committed.as_ref() == Some(&retried) {
            return Ok(Begun::Committed(node.status_json()));
        }
        if announcement.manifest_bytes > MAX_MANIFEST_BYTES
            || announcement.entry_count > MAX_ENTRIES as u64
            || announcement.total_bytes > MAX_TOTAL_BYTES
        {
            return Err(Failure::new(
                "E_BUNDLE_LIMIT",
                STAGE.name(),
                "the announced bundle is too large",
            ));
        }
        let change = Change::begin(node, &announcement.txn_id, Kind::Deploy, Some(digest.id()))?;
        change.enter(STAGE)?;
        // Named after the digest, which is safe in a path. The transaction id
        // is whatever the controller sent.
        let staging = node
            .config
            .data_root
            .join("staging")
            .join(digest.to_string());
        let packed = staging.join("bundle.fgb");
        let file = fs::create_dir_all(&staging)
            .and_then(|()| File::create(&packed))
            .map_err(|error| storage("create", &packed, error))
            .inspect_err(|failure| change.fail(failure))?;
        Ok(Begun::Upload(Box::new(Incoming {
            change: Some(change),
            expected: HEADER_BYTES + announcement.manifest_bytes + announcement.total_bytes,
            announcement,
            staging,
            file,
            received: 0,
            bundle: None,
            show: None,
        })))
    }
}

fn read_record(path: &Path) -> Result<Record, Failure> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Record::default()),
        Err(error) => return Err(storage("read", path, error)),
    };
    let record: Record =
        serde_json::from_slice(&bytes).map_err(|error| storage("read", path, error))?;
    if record.format != STATE_FORMAT {
        let error = format!("state format {} is not supported", record.format);
        return Err(storage("read", path, error));
    }
    Ok(record)
}

/// Replace a file so that a crash leaves either the old or the new content.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let temporary = path.with_extension("tmp");
    let mut file = File::create(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&temporary, path)?;
    sync_parent(path)
}

/// Make a new or renamed entry durable. Windows cannot sync directories.
fn sync_parent(path: &Path) -> std::io::Result<()> {
    match path.parent() {
        Some(parent) if cfg!(unix) => File::open(parent)?.sync_all(),
        _ => Ok(()),
    }
}

fn sync_tree(directory: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            sync_tree(&entry.path())?;
        } else {
            File::options().write(true).open(entry.path())?.sync_all()?;
        }
    }
    if cfg!(unix) {
        File::open(directory)?.sync_all()?;
    }
    Ok(())
}
