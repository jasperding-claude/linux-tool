use crate::error::GitHubError;
use futures_util::StreamExt;
use reqwest::Response;
use std::time::Duration;

pub(crate) const LOG_LIMIT: usize = 1024 * 1024;
pub(crate) const ERROR_BODY_LIMIT: usize = 64 * 1024;
pub(crate) const LOG_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const LOG_TOTAL_TIMEOUT: Duration = Duration::from_secs(10 * 60);

pub(crate) async fn read_log(response: Response) -> Result<(String, bool), GitHubError> {
    if !response.status().is_success() {
        return Err(GitHubError::Server(response.status().as_u16()));
    }
    let mut tail = std::collections::VecDeque::with_capacity(LOG_LIMIT);
    let mut total = 0usize;
    let mut stream = response.bytes_stream();
    loop {
        let next = tokio::time::timeout(LOG_IDLE_TIMEOUT, stream.next())
            .await
            .map_err(|_| GitHubError::Network)?;
        let Some(chunk) = next else { break };
        let chunk = chunk.map_err(|_| GitHubError::Network)?;
        total = total.saturating_add(chunk.len());
        if chunk.len() >= LOG_LIMIT {
            tail.clear();
            tail.extend(&chunk[chunk.len() - LOG_LIMIT..]);
        } else {
            tail.extend(&chunk);
        }
        while tail.len() > LOG_LIMIT {
            let _ = tail.pop_front();
        }
    }
    let bytes: Vec<u8> = tail.into_iter().collect();
    let start = valid_utf8_start(&bytes, total > LOG_LIMIT);
    Ok((
        String::from_utf8_lossy(&bytes[start..]).into_owned(),
        total > LOG_LIMIT,
    ))
}

pub(crate) async fn read_limited(response: Response, limit: usize) -> Vec<u8> {
    let mut output = Vec::new();
    let mut stream = response.bytes_stream();
    while output.len() < limit {
        let Some(chunk) = stream.next().await else {
            break;
        };
        let Ok(chunk) = chunk else { break };
        let take = (limit - output.len()).min(chunk.len());
        output.extend_from_slice(&chunk[..take]);
    }
    output
}

pub(crate) fn valid_utf8_start(bytes: &[u8], truncated: bool) -> usize {
    if !truncated
        || bytes
            .first()
            .is_none_or(|byte| !(*byte & 0b1100_0000 == 0b1000_0000))
    {
        return 0;
    }
    let mut start = 0;
    while start < bytes.len().min(3) && (bytes[start] & 0b1100_0000) == 0b1000_0000 {
        start += 1;
    }
    start
}
