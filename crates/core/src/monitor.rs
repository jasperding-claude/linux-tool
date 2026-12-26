//! Runs the [`Engine`] against a real data source and clock.
//!
//! This layer only moves data around. Every decision belongs to the engine.

use crate::{
    AvailableRepos, Clock, Command, Effect, Engine, GitHubClient, GitHubError, JobLog,
    Notification, RateLimitInfo, RepoId, Request, RequestId, Response, Snapshot, Token,
};
use futures_util::future::BoxFuture;
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::{AbortHandle, JoinError, JoinHandle, JoinSet},
};

/// The monotonic clock may stand still while the computer sleeps, so the
/// wall clock is checked at least this often.
const MAX_SLEEP: Duration = Duration::from_secs(15);

/// Where the monitor reads GitHub data from.
pub trait DataSource: Send + Sync + 'static {
    /// Uses this token for later requests, or none at all.
    fn use_token(&self, token: Option<&Token>);
    /// Performs one request.
    fn fetch(&self, request: Request) -> BoxFuture<'_, Result<Response, GitHubError>>;
    /// The most recently reported rate limit.
    fn rate_limit(&self) -> Option<RateLimitInfo>;
}

impl DataSource for GitHubClient {
    fn use_token(&self, token: Option<&Token>) {
        self.set_token(token.map_or("", Token::expose));
    }

    fn fetch(&self, request: Request) -> BoxFuture<'_, Result<Response, GitHubError>> {
        Box::pin(async move {
            Ok(match request {
                Request::OwnedRepos => Response::OwnedRepos(self.owned_repos().await?),
                Request::AvailableRepos => {
                    Response::AvailableRepos(self.list_available_repos().await?)
                }
                Request::User => Response::User(self.user().await?),
                Request::Pulls { repo } => {
                    Response::Pulls(self.pulls(&repo.owner, &repo.name).await?)
                }
                Request::Actions { repo } => {
                    Response::Actions(self.actions(&repo.owner, &repo.name).await?)
                }
                Request::Runs { repo, sha } => {
                    Response::Runs(self.runs(&repo.owner, &repo.name, &sha).await?)
                }
                Request::Jobs { repo, run_id } => {
                    Response::Jobs(self.jobs(&repo.owner, &repo.name, run_id).await?)
                }
                Request::Log { repo, job_id } => {
                    let (text, truncated) = self.logs(&repo.owner, &repo.name, job_id).await?;
                    Response::Log(JobLog { text, truncated })
                }
            })
        })
    }

    fn rate_limit(&self) -> Option<RateLimitInfo> {
        GitHubClient::rate_limit(self)
    }
}

type LogReply = oneshot::Sender<Result<JobLog, GitHubError>>;
type ReposReply = oneshot::Sender<Result<AvailableRepos, GitHubError>>;

enum Message {
    ListAvailableRepos(ReposReply),
    Command(Command),
    FetchLog {
        repo: RepoId,
        job_id: u64,
        reply: LogReply,
    },
    Stop,
}

/// Sends instructions to a running [`Monitor`]. Cheap to clone.
#[derive(Clone)]
pub struct MonitorHandle {
    messages: mpsc::UnboundedSender<Message>,
    snapshots: watch::Receiver<Arc<Snapshot>>,
}

impl MonitorHandle {
    /// Sends a command. Does nothing once the monitor has stopped.
    ///
    /// For commands with replies use [`Self::fetch_log`] or [`Self::list_available_repos`].
    pub fn send(&self, command: Command) {
        let _ = self.messages.send(Message::Command(command));
    }

    /// Lists repositories with the currently verified token.
    pub async fn list_available_repos(&self) -> Result<AvailableRepos, GitHubError> {
        let (reply, answer) = oneshot::channel();
        let _ = self.messages.send(Message::ListAvailableRepos(reply));
        answer.await.unwrap_or(Err(GitHubError::Cancelled))
    }

    /// Downloads the log of a completed job.
    pub async fn fetch_log(&self, repo: RepoId, job_id: u64) -> Result<JobLog, GitHubError> {
        let (reply, answer) = oneshot::channel();
        let _ = self.messages.send(Message::FetchLog {
            repo,
            job_id,
            reply,
        });
        answer.await.unwrap_or(Err(GitHubError::Cancelled))
    }

    /// The current state.
    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.snapshots.borrow().clone()
    }

    /// Follows the state. Slow readers skip to the latest one.
    pub fn subscribe(&self) -> watch::Receiver<Arc<Snapshot>> {
        self.snapshots.clone()
    }
}

/// A monitor running in the background.
pub struct Monitor {
    pub(crate) discoveries: mpsc::UnboundedReceiver<crate::Discovery>,
    handle: MonitorHandle,
    task: JoinHandle<()>,
}

impl Monitor {
    /// Starts monitoring. Must be called within a Tokio runtime.
    ///
    /// Notifications arrive on the returned receiver.
    pub fn start(
        source: Arc<dyn DataSource>,
        clock: Arc<dyn Clock>,
    ) -> (Self, mpsc::UnboundedReceiver<Notification>) {
        let engine = Engine::new();
        let (messages, inbox) = mpsc::unbounded_channel();
        let (snapshots, snapshot) = watch::channel(Arc::new(engine.snapshot().clone()));
        let (notifications, notification) = mpsc::unbounded_channel();
        let (discoveries, discovered) = mpsc::unbounded_channel();
        let driver = Driver {
            discoveries,
            engine,
            source,
            clock,
            snapshots,
            notifications,
            requests: JoinSet::new(),
            in_flight: HashMap::new(),
            repos: HashMap::new(),
            logs: HashMap::new(),
            last_ticket: 0,
        };
        let monitor = Self {
            discoveries: discovered,
            handle: MonitorHandle {
                messages,
                snapshots: snapshot,
            },
            task: tokio::spawn(driver.run(inbox)),
        };
        (monitor, notification)
    }

    /// Returns a handle for sending commands and reading state.
    pub fn handle(&self) -> MonitorHandle {
        self.handle.clone()
    }

    /// Stops monitoring and waits until no request is left running.
    pub async fn stop(self) {
        let _ = self.handle.messages.send(Message::Stop);
        let _ = self.task.await;
    }
}

struct Driver {
    discoveries: mpsc::UnboundedSender<crate::Discovery>,
    engine: Engine,
    source: Arc<dyn DataSource>,
    clock: Arc<dyn Clock>,
    snapshots: watch::Sender<Arc<Snapshot>>,
    notifications: mpsc::UnboundedSender<Notification>,
    requests: JoinSet<(RequestId, Result<Response, GitHubError>)>,
    in_flight: HashMap<RequestId, AbortHandle>,
    repos: HashMap<u64, ReposReply>,
    logs: HashMap<u64, LogReply>,
    last_ticket: u64,
}

impl Driver {
    async fn run(mut self, mut inbox: mpsc::UnboundedReceiver<Message>) {
        loop {
            let pause = self.sleep_time();
            let effects = tokio::select! {
                message = inbox.recv() => match message {
                    Some(Message::Command(command)) => {
                        self.engine.handle_command(self.clock.now(), command)
                    }
                    Some(Message::ListAvailableRepos(reply)) => {
                        self.last_ticket += 1;
                        let ticket = self.last_ticket;
                        self.repos.insert(ticket, reply);
                        self.engine.handle_command(self.clock.now(), Command::ListAvailableRepos { ticket })
                    }
                    Some(Message::FetchLog { repo, job_id, reply }) => {
                        self.last_ticket += 1;
                        let ticket = self.last_ticket;
                        self.logs.insert(ticket, reply);
                        let command = Command::FetchLog { repo, job_id, ticket };
                        self.engine.handle_command(self.clock.now(), command)
                    }
                    Some(Message::Stop) | None => break,
                },
                Some(done) = self.requests.join_next() => self.finish(done),
                () = tokio::time::sleep(pause) => {
                    self.engine.tick(self.clock.now())
                }
            };
            self.perform(effects);
        }
        self.requests.shutdown().await;
    }

    fn sleep_time(&self) -> Duration {
        self.engine.next_wakeup().map_or(MAX_SLEEP, |wake| {
            (wake - self.clock.now())
                .to_std()
                .unwrap_or(Duration::ZERO)
                .min(MAX_SLEEP)
        })
    }

    fn finish(
        &mut self,
        done: Result<(RequestId, Result<Response, GitHubError>), JoinError>,
    ) -> Vec<Effect> {
        let (id, result) = match done {
            Ok(done) => done,
            Err(error) => {
                // Cancelled requests are already forgotten; a crashed one is
                // reported so that its refresh can finish.
                let crashed = self
                    .in_flight
                    .iter()
                    .find(|(_, task)| task.id() == error.id())
                    .map(|(id, _)| *id);
                match crashed {
                    Some(id) => (id, Err(GitHubError::Decode)),
                    None => return Vec::new(),
                }
            }
        };
        self.in_flight.remove(&id);
        let quota = self.source.rate_limit();
        self.engine
            .handle_response(self.clock.now(), id, result, quota)
    }

    fn perform(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Discovered(check) => {
                    let _ = self.discoveries.send(check);
                }
                Effect::UseToken(token) => self.source.use_token(token.as_ref()),
                Effect::Send(id, request) => {
                    let source = Arc::clone(&self.source);
                    let task = self
                        .requests
                        .spawn(async move { (id, source.fetch(request).await) });
                    self.in_flight.insert(id, task);
                }
                Effect::Cancel(id) => {
                    if let Some(task) = self.in_flight.remove(&id) {
                        task.abort();
                    }
                }
                Effect::Notify(notification) => {
                    let _ = self.notifications.send(notification);
                }
                Effect::Publish(snapshot) => {
                    self.snapshots.send_replace(Arc::new(snapshot));
                }
                Effect::DeliverRepos { ticket, result } => {
                    if let Some(reply) = self.repos.remove(&ticket) {
                        let _ = reply.send(result);
                    }
                }
                Effect::DeliverLog { ticket, result } => {
                    if let Some(reply) = self.logs.remove(&ticket) {
                        let _ = reply.send(result);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
