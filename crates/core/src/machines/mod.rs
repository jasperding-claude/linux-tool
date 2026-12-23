//! Independent desktop connections to CI machines.

mod alerts;
mod associations;
mod engine;
mod history;
mod ssh;
mod worker;

pub use alerts::{Alert, Alerts, Problem, Raised};
pub use associations::{associate, Association, JobLink};
pub use engine::{Connection, MachineState, Reason};
pub use pr_monitor_protocol::History;

use crate::{config::valid_target, App, AppError, Machine, MAX_MACHINES};
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::{oneshot, watch, Mutex};
use worker::{Command, Worker};

type Publish = Arc<dyn Fn(MachineState) + Send + Sync>;

/// SSH workers sharing the application's settings store.
pub struct Machines {
    app: App,
    path: PathBuf,
    publish: Publish,
    workers: Mutex<Vec<Worker>>,
    stopping: watch::Sender<bool>,
}

impl Machines {
    /// Starts the saved destinations inside the current Tokio runtime.
    pub fn start(
        app: App,
        path: impl Into<PathBuf>,
        publish: impl Fn(MachineState) + Send + Sync + 'static,
    ) -> Self {
        let path = path.into();
        let publish: Publish = Arc::new(publish);
        let (stopping, stop) = watch::channel(false);
        let workers = app
            .machines()
            .into_iter()
            .map(|m| Worker::start(m, path.clone(), publish.clone(), stop.clone()))
            .collect();
        Self {
            app,
            path,
            publish,
            workers: Mutex::new(workers),
            stopping,
        }
    }

    /// Latest snapshots in configuration order.
    pub async fn get_machines(&self) -> Vec<MachineState> {
        self.workers
            .lock()
            .await
            .iter()
            .map(Worker::snapshot)
            .collect()
    }

    fn save(&self, workers: &[Worker]) {
        self.app.save_machines(
            workers
                .iter()
                .map(|w| w.state.borrow().machine.clone())
                .collect(),
        );
    }

    /// Adds a new destination and returns its stable id.
    pub async fn add_machine(&self, name: String, target: String) -> Result<String, AppError> {
        if !valid_target(&target) {
            return Err(AppError::InvalidTarget);
        }
        let name = display_name(name, &target);
        let mut workers = self.workers.lock().await;
        if *self.stopping.borrow() {
            return Err(AppError::System);
        }
        if workers.len() >= MAX_MACHINES {
            return Err(AppError::MachineLimit);
        }
        let id = uuid::Uuid::new_v4().to_string();
        let machine = Machine {
            id: id.clone(),
            name,
            target,
        };
        workers.push(Worker::start(
            machine,
            self.path.clone(),
            self.publish.clone(),
            self.stopping.subscribe(),
        ));
        self.save(&workers);
        Ok(id)
    }

    /// Renaming preserves the session. A target change waits for the old process.
    pub async fn update_machine(
        &self,
        id: String,
        name: String,
        target: String,
    ) -> Result<(), AppError> {
        if !valid_target(&target) {
            return Err(AppError::InvalidTarget);
        }
        let name = display_name(name, &target);
        let workers = self.workers.lock().await;
        let worker = find(&workers, &id)?;
        let (done, answer) = oneshot::channel();
        worker.send(Command::Update(Machine { id, name, target }, done))?;
        answer.await.map_err(|_| AppError::System)?;
        self.save(&workers);
        Ok(())
    }

    /// Stops monitoring and waits for SSH to exit before returning.
    pub async fn remove_machine(&self, id: &str) -> Result<(), AppError> {
        let mut workers = self.workers.lock().await;
        let index = workers
            .iter()
            .position(|w| w.id == id)
            .ok_or(AppError::UnknownMachine)?;
        let worker = workers.remove(index);
        self.save(&workers);
        worker.send(Command::Remove)?;
        worker.task.await.map_err(|_| AppError::System)
    }

    /// Bypasses any pending retry delay.
    pub async fn retry_machine(&self, id: &str) -> Result<(), AppError> {
        find(&self.workers.lock().await, id)?.send(Command::Retry)
    }

    /// One desktop-time history in [from, to), bounded per series.
    pub async fn get_machine_history(
        &self,
        id: &str,
        from: i64,
        to: i64,
        max_points: u32,
    ) -> Result<History, AppError> {
        let (reply, answer) = oneshot::channel();
        find(&self.workers.lock().await, id)?
            .send(Command::History(from, to, max_points, reply))?;
        answer.await.map_err(|_| AppError::System)
    }

    /// Stops all workers concurrently with a single deadline for application exit.
    pub async fn shutdown(&self) {
        // A concurrent edit may hold the list lock while waiting for an old SSH process.
        self.stopping.send_replace(true);
        let _ = tokio::time::timeout(Duration::from_secs(3), async {
            let mut workers = self.workers.lock().await;
            for w in workers.drain(..) {
                let _ = w.task.await;
            }
        })
        .await;
    }
}

fn display_name(name: String, target: &str) -> String {
    match name.trim() {
        "" => target.to_owned(),
        name => name.to_owned(),
    }
}

fn find<'a>(workers: &'a [Worker], id: &str) -> Result<&'a Worker, AppError> {
    workers
        .iter()
        .find(|w| w.id == id)
        .ok_or(AppError::UnknownMachine)
}
