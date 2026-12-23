//! Moves events between a single engine and its SSH session.

use super::{
    engine::{Engine, Now},
    ssh::Session,
    History, MachineState, Publish, Reason,
};
use crate::{AppError, Machine};
use std::{path::PathBuf, time::Duration};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::Instant,
};

pub(super) enum Command {
    Update(Machine, oneshot::Sender<()>),
    Retry,
    History(i64, i64, u32, oneshot::Sender<History>),
    Remove,
}

pub(super) struct Worker {
    pub id: String,
    pub state: watch::Receiver<MachineState>,
    pub task: JoinHandle<()>,
    commands: mpsc::UnboundedSender<Command>,
}

impl Worker {
    pub fn start(
        machine: Machine,
        path: PathBuf,
        publish: Publish,
        stop: watch::Receiver<bool>,
    ) -> Self {
        let id = machine.id.clone();
        let (commands, inbox) = mpsc::unbounded_channel();
        let start = Instant::now();
        let engine = Engine::new(machine, 1, now(start));
        let (states, state) = watch::channel(engine.state.clone());
        let task = tokio::spawn(run(engine, start, path, publish, states, inbox, stop));
        Self {
            id,
            state,
            task,
            commands,
        }
    }

    pub fn snapshot(&self) -> MachineState {
        self.state.borrow().clone()
    }

    pub fn send(&self, command: Command) -> Result<(), AppError> {
        self.commands.send(command).map_err(|_| AppError::System)
    }
}

fn now(start: Instant) -> Now {
    Now {
        wall: chrono::Utc::now().timestamp_millis(),
        mono: start.elapsed().as_millis() as i64,
    }
}

async fn close(session: &mut Option<Session>) {
    if let Some(ssh) = session.take() {
        ssh.finish(None).await;
    }
}

async fn run(
    mut engine: Engine,
    start: Instant,
    path: PathBuf,
    publish: Publish,
    states: watch::Sender<MachineState>,
    mut inbox: mpsc::UnboundedReceiver<Command>,
    mut stop: watch::Receiver<bool>,
) {
    let mut session = None;
    let mut connect = true;
    let mut ack: Option<oneshot::Sender<()>> = None;
    publish(engine.state.clone());
    loop {
        if *stop.borrow() {
            close(&mut session).await;
            return;
        }
        if engine.state != *states.borrow() {
            engine.state.revision += 1;
            states.send_replace(engine.state.clone());
            publish(engine.state.clone());
        }
        if let Some(done) = ack.take() {
            let _ = done.send(());
        }
        if connect {
            connect = false;
            close(&mut session).await;
            match Session::open(&path, &engine.state.machine.target) {
                Ok(ssh) => session = Some(ssh),
                Err(error) => {
                    engine.fail(
                        now(start),
                        Reason::Interrupted,
                        error.to_string(),
                        fastrand::i64(-20..=20),
                    );
                    continue;
                }
            }
        }
        let pause = Duration::from_millis(engine.pause_ms(now(start)));
        let event = tokio::select! {
            _ = stop.changed() => {
                close(&mut session).await;
                return;
            }
            command = inbox.recv() => {
                match command {
                    Some(Command::Retry) => {
                        engine.restart(now(start));
                        connect = true;
                    }
                    Some(Command::Update(machine, done)) => {
                        if engine.state.machine.target != machine.target {
                            close(&mut session).await;
                            engine = Engine::new(machine, engine.state.revision, now(start));
                            connect = true;
                        } else {
                            engine.state.machine = machine;
                        }
                        ack = Some(done);
                    }
                    Some(Command::History(from, to, max_points, reply)) => {
                        let offset = engine.state.clock_offset_ms;
                        engine.history.expire(now(start).wall.saturating_sub(offset));
                        let _ = reply.send(engine.history.range(from, to, offset, max_points));
                    }
                    stop => {
                        close(&mut session).await;
                        if matches!(stop, Some(Command::Remove)) {
                            engine.state.revision += 1;
                            engine.state.removed = true;
                            publish(engine.state);
                        }
                        return;
                    }
                }
                continue;
            }
            _ = tokio::time::sleep(pause) => None,
            message = async {
                match session.as_mut() {
                    Some(ssh) => ssh.next().await,
                    None => std::future::pending().await,
                }
            } => Some(message),
        };
        let time = now(start);
        if engine.tick(time) {
            connect = true;
            continue;
        }
        let (Some(event), Some(ssh)) = (event, session.as_mut()) else {
            continue;
        };
        let failure = match event {
            Ok(message) => {
                let Some(request) = engine.receive(time, message) else {
                    continue;
                };
                if ssh.write(request).await.is_ok() {
                    continue;
                }
                Some(Reason::Interrupted)
            }
            Err(reason) => reason,
        };
        if let Some(ssh) = session.take() {
            let (reason, stderr) = ssh.finish(failure).await;
            engine.fail(now(start), reason, stderr, fastrand::i64(-20..=20));
        }
    }
}
