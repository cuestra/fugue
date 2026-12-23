//! Running a prepared show against real devices.
//!
//! [`Show`] is the show itself, driven by whatever clock the caller has.
//! [`ShowThread`] drives one in real time on its own thread, so nothing that
//! happens to a network connection can delay or stop it.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use fugue_lang_core::io::SacnSender;
use fugue_lang_core::sdk::Registry;
use fugue_lang_library::venue::ReleasePolicy;

use crate::host::bundle::PreparedShow;
use crate::host::session::SimulationSession;
use crate::host::sinks::{EffectSinks, Universes, blackout_after_crash, open_audio, open_sacn};

/// Longest span advanced in one step, so catching up after a stall does not
/// build an unbounded batch of effects.
const MAX_STEP_NS: i64 = 1_000_000_000;

/// Where a node sends its shows' output.
#[derive(Clone, Default)]
pub struct Outputs {
    // Shared between shows: receivers drop packets whose sequence number goes
    // back, which a new sender for each show would do.
    sacn: Option<Arc<SacnSender>>,
    osc: Option<String>,
    /// Lists the universes to black out if this process dies. Absent while no
    /// show with the `stop` policy is driving any.
    driven: Option<PathBuf>,
}

impl Outputs {
    pub fn open(sacn: Option<&str>, osc: Option<&str>) -> Result<Self, String> {
        Ok(Self {
            sacn: sacn.map(open_sacn).transpose()?,
            osc: osc.map(str::to_owned),
            driven: None,
        })
    }

    pub(crate) fn track(&mut self, path: PathBuf) {
        self.driven = Some(path);
    }

    /// Finish the release of a show whose process died while running it.
    pub(crate) fn recover(&self) -> Result<(), String> {
        let Some(path) = &self.driven else {
            return Ok(());
        };
        let Ok(bytes) = std::fs::read(path) else {
            return Ok(());
        };
        let released = match (serde_json::from_slice::<Universes>(&bytes), &self.sacn) {
            (Ok(universes), Some(sacn)) => blackout_after_crash(sacn, &universes),
            _ => Ok(()),
        };
        let _ = std::fs::remove_file(path);
        released
    }
}

pub struct Show {
    session: SimulationSession,
    sinks: EffectSinks,
    policy: ReleasePolicy,
    driven: Option<PathBuf>,
}

impl Show {
    /// Take the devices, commit the initial state and deliver its effects. If
    /// any of that fails the devices are released again.
    ///
    /// `audio_store` is a directory for decoded audio.
    pub fn start(
        prepared: &PreparedShow,
        registry: &Registry,
        outputs: &Outputs,
        audio_store: &Path,
    ) -> Result<Self, String> {
        let session = SimulationSession::unrecorded(
            prepared.graph.clone(),
            registry,
            prepared.schedules.clone(),
            &[],
        )
        .map_err(|error| error.to_string())?;
        let audio = open_audio(
            &prepared.graph,
            &prepared.assets,
            &prepared.asset_root,
            audio_store,
        )?;
        let mut sinks = EffectSinks::new(
            outputs.sacn.clone(),
            outputs.osc.as_deref(),
            audio,
            prepared.asset_root.clone(),
            prepared.deployment.clone(),
        )?;
        sinks.keep_going();
        let policy = release_policy(prepared);
        let driven = outputs
            .driven
            .clone()
            .filter(|_| policy == ReleasePolicy::Stop);
        if let Some(path) = driven.clone() {
            sinks.on_universe(Box::new(move |universes| {
                // Not synced: this runs on the show thread, and a power cut
                // that loses the file has reset the network too.
                let temporary = path.with_extension("tmp");
                let bytes = serde_json::to_vec(universes).expect("universes are serializable");
                if let Err(error) = std::fs::write(&temporary, bytes)
                    .and_then(|()| std::fs::rename(&temporary, &path))
                {
                    eprintln!("fugue node: cannot write `{}`: {error}", path.display());
                }
            }));
        }
        let mut show = Self {
            session,
            sinks,
            policy,
            driven,
        };
        let started = show
            .session
            .start()
            .map_err(|error| error.to_string())
            .and_then(|()| show.deliver());
        match started {
            Ok(()) => Ok(show),
            Err(error) => {
                let _ = show.release();
                Err(error)
            }
        }
    }

    /// Run everything due up to `now_ns` since the show started.
    pub fn advance_to(&mut self, now_ns: i64) -> Result<(), String> {
        while self.session.current_instant() < now_ns {
            let next = self.session.current_instant().saturating_add(MAX_STEP_NS);
            self.session
                .advance_to(fugue_lang_core::ir::Duration::from_nanos(next.min(now_ns)))
                .map_err(|error| error.to_string())?;
            self.deliver()?;
        }
        Ok(())
    }

    pub fn session(&self) -> &SimulationSession {
        &self.session
    }

    fn deliver(&mut self) -> Result<(), String> {
        for effect in &self.session.drain_effects() {
            self.sinks.send(effect)?;
        }
        self.session.discard_records();
        Ok(())
    }

    /// Apply the venue's release setting and give up the devices.
    pub fn release(mut self) -> Result<(), String> {
        let released = self.sinks.release(self.policy);
        if released.is_ok()
            && let Some(path) = &self.driven
        {
            let _ = std::fs::remove_file(path);
        }
        released
    }
}

pub(crate) fn release_policy(prepared: &PreparedShow) -> ReleasePolicy {
    prepared
        .deployment
        .as_ref()
        .map(|deployment| deployment.release)
        .unwrap_or_default()
}

/// A show running in real time.
pub struct ShowThread {
    stop: Sender<()>,
    fault: Arc<Mutex<Option<String>>>,
    thread: Option<JoinHandle<Result<(), String>>>,
}

impl ShowThread {
    /// Start a show and return once its initial state is on the devices.
    pub fn start(
        prepared: Arc<PreparedShow>,
        registry: Registry,
        outputs: Outputs,
        audio_store: PathBuf,
    ) -> Result<Self, String> {
        let (stop, stopped) = channel();
        let (started, start_result) = channel();
        let fault = Arc::new(Mutex::new(None));
        let thread_fault = fault.clone();
        let thread = std::thread::Builder::new()
            .name("fugue-show".to_owned())
            .spawn(move || {
                let show = catch_unwind(AssertUnwindSafe(|| {
                    Show::start(&prepared, &registry, &outputs, &audio_store)
                }))
                .unwrap_or_else(|_| Err("the show panicked while starting".to_owned()));
                let mut show = match show {
                    Ok(show) => show,
                    Err(error) => {
                        let _ = started.send(Err(error));
                        return Ok(());
                    }
                };
                let _ = started.send(Ok(()));
                let outcome = catch_unwind(AssertUnwindSafe(|| run(&mut show, &stopped)))
                    .unwrap_or_else(|_| Err("the show panicked".to_owned()));
                let released = show.release();
                // Set after the release, so whoever sees the fault can start
                // another show on the same devices.
                if let Err(error) = outcome {
                    *thread_fault.lock().expect("no code panics with this lock") = Some(error);
                }
                released
            })
            .map_err(|error| format!("cannot start the show thread: {error}"))?;
        start_result
            .recv()
            .unwrap_or_else(|_| Err("the show thread ended while starting".to_owned()))?;
        Ok(Self {
            stop,
            fault,
            thread: Some(thread),
        })
    }

    /// Why the show stopped on its own, if it did.
    pub fn fault(&self) -> Option<String> {
        self.fault
            .lock()
            .expect("no code panics with this lock")
            .clone()
    }

    /// Stop the show and wait until its devices are released.
    pub fn stop(mut self) -> Result<(), String> {
        self.join()
    }

    fn join(&mut self) -> Result<(), String> {
        let _ = self.stop.send(());
        match self.thread.take().map(JoinHandle::join) {
            Some(Ok(result)) => result,
            Some(Err(_)) => Err("the show thread panicked while releasing devices".to_owned()),
            None => Ok(()),
        }
    }
}

impl Drop for ShowThread {
    fn drop(&mut self) {
        let _ = self.join();
    }
}

fn run(show: &mut Show, stop: &Receiver<()>) -> Result<(), String> {
    let started = Instant::now();
    loop {
        let elapsed = started.elapsed().as_nanos().min(i64::MAX as u128) as i64;
        show.advance_to(elapsed)?;
        let signal = match show.session.next_deadline_ns() {
            Some(deadline) => {
                let due = Duration::from_nanos(deadline.max(0) as u64);
                stop.recv_timeout(due.saturating_sub(started.elapsed()))
            }
            None => stop.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match signal {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(()) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}
