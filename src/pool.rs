use crate::artifact::{model_footprint, verify_bundle, verify_model};
use crate::config::{BACKEND_NAME, Config, Device, MIB, Model, Template, invalid};
use crate::http::upstream;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io;
use std::net::{Ipv4Addr, TcpListener};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

const HEALTH_TIMEOUT: Duration = Duration::from_millis(350);
const STARTUP_TIMEOUT: Duration = Duration::from_secs(90);
const QUEUE_TIMEOUT: Duration = Duration::from_secs(45);
const MAX_WAITERS: usize = 4;

pub struct Pool {
    pub config: Config,
    model_sizes: Vec<u64>,
    slots: Mutex<Vec<Slot>>,
    available: Condvar,
    waiters: AtomicUsize,
    sequence: AtomicU64,
    stopping: AtomicBool,
    secret: [u8; 32],
    _bundle: Vec<File>,
}

enum Slot {
    Empty,
    Starting,
    Idle(Worker, Instant),
    Busy(Worker),
    Broken(Worker),
}

struct Worker {
    port: u16,
    token: String,
    child: Child,
    _files: Vec<File>,
}

impl Worker {
    fn stop(&mut self) -> io::Result<()> {
        if self.child.try_wait()?.is_none() {
            if let Err(error) = self.child.kill() {
                if self.child.try_wait()?.is_none() {
                    return Err(error);
                }
            }
            self.child.wait()?;
        }
        Ok(())
    }

    fn ready(&mut self, pool: &Pool) -> io::Result<()> {
        let deadline = Instant::now() + STARTUP_TIMEOUT;
        while Instant::now() < deadline {
            pool.check_running()?;
            if self.child.try_wait()?.is_some() {
                return Err(invalid("native worker exited during startup"));
            }
            if let Ok((_, health)) = upstream(self.port, "", "/health", None, HEALTH_TIMEOUT) {
                if health.status()? == 200 && self.child.try_wait()?.is_none() {
                    return Ok(());
                }
            }
            thread::sleep(Duration::from_millis(100));
        }
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "native worker did not become ready",
        ))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

pub struct Lease<'a> {
    pool: &'a Pool,
    index: usize,
    pub port: u16,
    pub token: String,
    complete: bool,
}

impl Lease<'_> {
    pub fn finish(&mut self) {
        self.complete = true;
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let Ok(mut slots) = self.pool.slots.lock() else {
            return;
        };
        if let Slot::Busy(mut worker) = std::mem::replace(&mut slots[self.index], Slot::Empty) {
            if self.complete {
                slots[self.index] = Slot::Idle(worker, Instant::now());
            } else if worker.stop().is_err() {
                slots[self.index] = Slot::Broken(worker);
            }
            self.pool.available.notify_all();
        }
    }
}

#[derive(Debug)]
pub enum AcquireError {
    Busy,
    Start,
}

struct Waiting<'a>(&'a AtomicUsize);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Pool {
    pub fn new(config: Config, secret: [u8; 32]) -> io::Result<Self> {
        let bundle = verify_bundle(&config)?;
        let model_sizes = config
            .models
            .iter()
            .map(|model| model_footprint(&config, model))
            .collect::<io::Result<Vec<_>>>()?;
        let slots = std::iter::repeat_with(|| Slot::Empty)
            .take(model_sizes.len())
            .collect();
        Ok(Self {
            config,
            model_sizes,
            slots: Mutex::new(slots),
            available: Condvar::new(),
            waiters: AtomicUsize::new(0),
            sequence: AtomicU64::new(0),
            stopping: AtomicBool::new(false),
            secret,
            _bundle: bundle,
        })
    }

    pub fn acquire(&self, index: usize) -> Result<Lease<'_>, AcquireError> {
        {
            let mut slots = self.slots.lock().map_err(|_| AcquireError::Start)?;
            let lease = match self.claim(&mut slots, index) {
                Err(AcquireError::Busy) => self.wait_for_slot(slots, index),
                result => result,
            }?;
            if let Some(lease) = lease {
                return Ok(lease);
            }
        }
        let result = self.load(index);
        let mut slots = self.slots.lock().map_err(|_| AcquireError::Start)?;
        match result {
            Ok(mut worker) => {
                if !self.is_stopping() {
                    return Ok(self.lease(&mut slots[index], index, worker));
                }
                slots[index] = if worker.stop().is_ok() {
                    Slot::Empty
                } else {
                    Slot::Broken(worker)
                };
                Err(AcquireError::Start)
            }
            Err(failed) => {
                slots[index] = failed
                    .worker
                    .map_or(Slot::Empty, |worker| Slot::Broken(*worker));
                self.available.notify_all();
                eprintln!(
                    "Could not load model {}: {}",
                    self.config.models[index].id, failed.error
                );
                Err(AcquireError::Start)
            }
        }
    }

    fn wait_for_slot(
        &self,
        mut slots: MutexGuard<'_, Vec<Slot>>,
        index: usize,
    ) -> Result<Option<Lease<'_>>, AcquireError> {
        self.waiters
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n < MAX_WAITERS).then_some(n + 1)
            })
            .map_err(|_| AcquireError::Busy)?;
        let _waiting = Waiting(&self.waiters);
        let deadline = Instant::now() + QUEUE_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let (guard, timeout) = self
                .available
                .wait_timeout(slots, remaining)
                .map_err(|_| AcquireError::Start)?;
            slots = guard;
            self.check_running().map_err(|_| AcquireError::Start)?;
            if timeout.timed_out() || Instant::now() >= deadline {
                return Err(AcquireError::Busy);
            }
            match self.claim(&mut slots, index) {
                Err(AcquireError::Busy) => continue,
                result => return result,
            }
        }
    }

    fn claim(&self, slots: &mut [Slot], index: usize) -> Result<Option<Lease<'_>>, AcquireError> {
        self.check_running().map_err(|_| AcquireError::Start)?;
        for slot in slots.iter_mut() {
            if let Slot::Broken(worker) = slot {
                if worker.stop().is_ok() {
                    *slot = Slot::Empty;
                    self.available.notify_all();
                }
            }
        }
        match std::mem::replace(&mut slots[index], Slot::Empty) {
            Slot::Idle(mut worker, _) => match worker.child.try_wait() {
                Ok(None) => return Ok(Some(self.lease(&mut slots[index], index, worker))),
                Ok(Some(_)) => self.available.notify_all(),
                Err(_) => {
                    slots[index] = Slot::Broken(worker);
                    return Err(AcquireError::Start);
                }
            },
            Slot::Empty => {}
            slot => {
                slots[index] = slot;
                return Err(AcquireError::Busy);
            }
        }
        self.reserve(slots, index)?;
        Ok(None)
    }

    pub fn is_stopping(&self) -> bool {
        self.stopping.load(Ordering::Acquire)
    }

    pub fn request_shutdown(&self) {
        let _slots = self.slots.lock();
        self.stopping.store(true, Ordering::Release);
        self.available.notify_all();
    }

    pub fn stop_workers(&self) {
        let Ok(mut slots) = self.slots.lock() else {
            return;
        };
        for slot in slots.iter_mut() {
            match slot {
                Slot::Idle(worker, _) | Slot::Busy(worker) | Slot::Broken(worker) => {
                    if worker.stop().is_ok() {
                        *slot = Slot::Empty;
                    }
                }
                Slot::Empty | Slot::Starting => {}
            }
        }
    }

    fn check_running(&self) -> io::Result<()> {
        if self.is_stopping() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "server is shutting down",
            ));
        }
        Ok(())
    }

    fn lease(&self, slot: &mut Slot, index: usize, worker: Worker) -> Lease<'_> {
        let lease = Lease {
            pool: self,
            index,
            port: worker.port,
            token: worker.token.clone(),
            complete: false,
        };
        *slot = Slot::Busy(worker);
        lease
    }

    fn reserve(&self, slots: &mut [Slot], index: usize) -> Result<(), AcquireError> {
        let budget = u64::from(self.config.memory_budget_mib) * MIB;
        loop {
            let mut total = self.model_sizes[index];
            let mut count = 1;
            let mut oldest = None;
            for (i, slot) in slots.iter().enumerate() {
                if matches!(slot, Slot::Empty) {
                    continue;
                }
                count += 1;
                total += self.model_sizes[i];
                if let Slot::Idle(_, at) = slot {
                    if oldest.is_none_or(|(_, previous)| *at < previous) {
                        oldest = Some((i, *at));
                    }
                }
            }
            if count <= self.config.max_loaded && total <= budget {
                slots[index] = Slot::Starting;
                return Ok(());
            }
            let (i, _) = oldest.ok_or(AcquireError::Busy)?;
            if let Slot::Idle(mut worker, _) = std::mem::replace(&mut slots[i], Slot::Empty) {
                if worker.stop().is_err() {
                    slots[i] = Slot::Broken(worker);
                } else {
                    self.available.notify_all();
                }
            }
        }
    }

    fn load(&self, index: usize) -> Result<Worker, Failed> {
        let model = &self.config.models[index];
        let (files, template) =
            verify_model(&self.config.models_dir, model, self.model_sizes[index])?;

        let mut worker = self.spawn(model, template, model.device)?;
        if let Err(error) = worker.ready(self) {
            if worker.stop().is_err() {
                worker._files = files;
                return Err(Failed {
                    error,
                    worker: Some(Box::new(worker)),
                });
            }
            if model.device != Device::Auto || self.is_stopping() {
                return Err(error.into());
            }
            eprintln!("Auto placement failed for {}; retrying on CPU", model.id);
            worker = self.spawn(model, template, Device::Cpu)?;
            if let Err(error) = worker.ready(self) {
                worker._files = files;
                let retained = worker.stop().is_err().then(|| Box::new(worker));
                return Err(Failed {
                    error,
                    worker: retained,
                });
            }
        }
        worker._files = files;
        Ok(worker)
    }

    fn spawn(&self, model: &Model, template: Template, device: Device) -> io::Result<Worker> {
        self.check_running()?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        let nonce = self.sequence.fetch_add(1, Ordering::Relaxed);
        let mut hash = Sha256::new();
        hash.update(self.secret);
        hash.update(b"light-llm-serve native worker");
        hash.update(std::process::id().to_le_bytes());
        hash.update(nonce.to_le_bytes());
        hash.update(port.to_le_bytes());
        let token = format!("{:x}", hash.finalize());

        let mut command = Command::new(self.config.backend_dir.join(BACKEND_NAME));
        command
            .current_dir(&self.config.backend_dir)
            .env_clear()
            .env("LLAMA_API_KEY", &token)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .args([
                "--host",
                "127.0.0.1",
                "--port",
                &port.to_string(),
                "--alias",
                &model.id,
            ])
            .args([
                "--offline",
                "--no-webui",
                "--no-slots",
                "--no-cache-prompt",
                "--cache-ram",
                "0",
            ])
            .args([
                "--no-jinja",
                "--chat-template",
                template.name(),
                "--check-tensors",
            ])
            .args([
                "--parallel",
                "1",
                "--threads-http",
                "2",
                "--threads",
                &model.threads.to_string(),
            ])
            .args([
                "--ctx-size",
                &model.context.to_string(),
                "--no-context-shift",
            ])
            .args([
                "--batch-size",
                "128",
                "--ubatch-size",
                "128",
                "--timeout",
                "180",
            ])
            .args([
                "--cache-type-k",
                model.kv_cache.name(),
                "--cache-type-v",
                model.kv_cache.name(),
            ])
            .arg("--model")
            .arg(self.config.models_dir.join(&model.weights.file));
        if model.kv_cache.name() != "f16" {
            command.args(["--flash-attn", "on"]);
        }
        if let Some(projector) = &model.projector {
            command
                .arg("--mmproj")
                .arg(self.config.models_dir.join(&projector.file));
        }
        match device {
            Device::Cpu => {
                command.args([
                    "--device",
                    "none",
                    "--n-gpu-layers",
                    "0",
                    "--fit",
                    "off",
                    "--no-op-offload",
                    "--no-mmproj-offload",
                ]);
            }
            Device::Auto => {
                let reserve = model.vram_reserve_mib.unwrap_or(1024).to_string();
                command.args(["--fit", "on", "--fit-target", &reserve]);
            }
            Device::Hybrid => {
                let layers = model
                    .gpu_layers
                    .ok_or_else(|| invalid("hybrid requires gpu_layers"))?
                    .to_string();
                command.args(["--n-gpu-layers", &layers, "--fit", "off"]);
            }
            Device::Gpu => {
                command.args(["--n-gpu-layers", "all", "--fit", "off"]);
            }
        }
        if device == Device::Cpu || model.kv_cache_on_cpu {
            command.arg("--no-kv-offload");
        }
        #[cfg(windows)]
        if let Some(root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", root);
        }
        drop(listener);
        let child = command.spawn()?;
        Ok(Worker {
            port,
            token,
            child,
            _files: Vec::new(),
        })
    }
}

struct Failed {
    error: io::Error,
    worker: Option<Box<Worker>>,
}

impl From<io::Error> for Failed {
    fn from(error: io::Error) -> Self {
        Self {
            error,
            worker: None,
        }
    }
}
