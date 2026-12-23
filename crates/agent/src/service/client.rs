//! One bounded request queue and one replaceable sample per connection.

use crate::history::Archive;
use pr_monitor_protocol::{
    AgentMessage, ErrorCode, GetHistory, Request, RequestError, RequestReader,
};
use std::{io, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::UnixStream,
    sync::{mpsc, watch, RwLock, Semaphore},
    time::timeout,
};

const WRITE_LIMIT: Duration = Duration::from_secs(30);
const QUEUE: usize = 2;
static ENCODERS: Semaphore = Semaphore::const_new(2);

pub(super) type Samples = watch::Receiver<Arc<Vec<u8>>>;
pub(super) type SharedArchive = Arc<RwLock<Archive>>;

enum Reply {
    History(GetHistory),
    Error(RequestError),
}

async fn read(mut input: impl AsyncRead + Unpin, tx: mpsc::Sender<Reply>) -> io::Result<()> {
    let mut reader = RequestReader::default();
    let mut buffer = [0; 8192];
    loop {
        let n = input.read(&mut buffer).await?;
        if n == 0 {
            return Ok(());
        }
        reader.push(&buffer[..n]);
        while let Some(request) = reader.next_request().map_err(io::Error::other)? {
            let reply = match request {
                Ok(Request::GetHistory(q)) if tx.capacity() > 0 => Reply::History(q),
                Ok(Request::GetHistory(q)) => Reply::Error(RequestError {
                    request_id: Some(q.request_id),
                    code: ErrorCode::Busy,
                }),
                Err(e) => Reply::Error(RequestError {
                    request_id: e.request_id,
                    code: ErrorCode::InvalidRequest,
                }),
            };
            if tx.send(reply).await.is_err() {
                return Ok(());
            }
        }
    }
}

async fn send(output: &mut (impl AsyncWrite + Unpin), line: &[u8]) -> io::Result<()> {
    timeout(WRITE_LIMIT, output.write_all(line)).await?
}

async fn answer(archive: &SharedArchive, reply: Reply) -> io::Result<Vec<u8>> {
    let error = match reply {
        Reply::Error(error) => error,
        Reply::History(request) => {
            // Keep the permit until encoding ends, even if the peer disappears.
            let permit = ENCODERS.acquire().await.map_err(io::Error::other)?;
            let snapshot = archive.read().await.clone();
            let result = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                snapshot.answer(request)
            })
            .await?;
            if let Ok(line) = result {
                return Ok(line);
            }
            RequestError {
                request_id: Some(request.request_id),
                code: ErrorCode::Busy,
            }
        }
    };
    AgentMessage::Error(error)
        .to_line()
        .map_err(io::Error::other)
}

async fn write(
    mut output: impl AsyncWrite + Unpin,
    mut samples: Samples,
    mut rx: mpsc::Receiver<Reply>,
    archive: SharedArchive,
) -> io::Result<()> {
    loop {
        tokio::select! {
            Ok(()) = samples.changed() => {
                let line = samples.borrow_and_update().clone();
                send(&mut output, &line).await?;
            }
            Some(reply) = rx.recv() => {
                let line = answer(&archive, reply).await?;
                send(&mut output, &line).await?;
            }
            else => return Ok(()),
        }
    }
}

/// Stop both directions as soon as either fails or the peer closes.
pub(super) async fn run(
    mut stream: UnixStream,
    hello: Vec<u8>,
    samples: Samples,
    archive: SharedArchive,
) -> io::Result<()> {
    let (input, mut output) = stream.split();
    send(&mut output, &hello).await?;
    let (tx, rx) = mpsc::channel(QUEUE);
    tokio::select! {
        result = read(input, tx) => result,
        result = write(output, samples, rx, archive) => result,
    }
}

#[cfg(test)]
mod tests;
