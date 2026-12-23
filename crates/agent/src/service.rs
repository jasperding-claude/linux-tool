//! Sample once for all clients, including when nobody is connected.

mod client;
mod socket;

use crate::{HostSampler, Root, SAMPLE_INTERVAL};
use pr_monitor_protocol::{AgentMessage, Hello, Sample, PREAMBLE, VERSION};
use std::{
    future::Future,
    io,
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    signal::unix::{signal, SignalKind},
    sync::watch,
    task::JoinSet,
    time::{Instant, MissedTickBehavior},
};

const CLIENTS: usize = 8;
const ACCEPT_PAUSE: Duration = Duration::from_millis(100);

fn utc() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(time) => time.as_millis() as i64,
        Err(e) => -(e.duration().as_millis() as i64),
    }
}

fn hello(root: &Root) -> io::Result<Hello> {
    let cpu_cores = root.text("proc/stat").and_then(|text| {
        let count = text
            .lines()
            .filter(|line| {
                line.split_whitespace()
                    .next()
                    .and_then(|s| s.strip_prefix("cpu")?.parse::<u32>().ok())
                    .is_some()
            })
            .count();
        u32::try_from(count).ok().filter(|n| *n > 0)
    });
    let memory_total = root.text("proc/meminfo").and_then(|text| {
        text.lines().find_map(|line| {
            line.strip_prefix("MemTotal:")?
                .trim()
                .strip_suffix("kB")?
                .trim()
                .parse::<u64>()
                .ok()?
                .checked_mul(1024)
        })
    });
    let mut random = [0; 16];
    getrandom::fill(&mut random).map_err(|e| io::Error::other(e.to_string()))?;
    Ok(Hello {
        protocol: VERSION,
        agent_version: env!("CARGO_PKG_VERSION").into(),
        hostname: root
            .text("proc/sys/kernel/hostname")
            .unwrap_or_default()
            .trim()
            .into(),
        start_id: format!("{:032x}", u128::from_ne_bytes(random)),
        time: 0,
        cpu_cores,
        memory_total,
        sample_interval: SAMPLE_INTERVAL.as_millis() as u32,
    })
}

fn sanitize(sample: &mut Sample) {
    let host = &mut sample.host;
    host.cpu = host
        .cpu
        .filter(|v| v.busy.is_finite() && v.iowait.is_finite() && v.steal.is_finite());
    host.load = host
        .load
        .filter(|v| v.one.is_finite() && v.five.is_finite() && v.fifteen.is_finite());
    for job in sample.runners.iter_mut().filter_map(|r| r.job.as_mut()) {
        job.cpu = job.cpu.filter(|v| v.is_finite());
    }
}

async fn serve(
    path: &Path,
    root: Root,
    config: &Path,
    mut now: impl FnMut() -> i64,
    shutdown: impl Future<Output = ()>,
) -> io::Result<()> {
    let mut greeting = hello(&root)?;
    let mut host = HostSampler::new(root.clone());
    let mut sampler = crate::runner::Sampler::default();
    let bound = socket::bind(path).await?;
    let archive = client::SharedArchive::default();
    let (samples, _) = watch::channel(Arc::new(Vec::new()));
    let mut clients = JoinSet::new();
    let start = Instant::now();
    let mut ticks = tokio::time::interval(SAMPLE_INTERVAL);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            biased;
            _ = &mut shutdown => return Ok(()),
            _ = ticks.tick() => {
                let elapsed = start.elapsed();
                let time = now();
                let (runners, processes_restricted) = sampler.sample(&root, config, elapsed, time);
                let mut sample = Sample {
                    time,
                    host: host.sample_with_runners(elapsed, &runners, processes_restricted),
                    runners,
                    processes_restricted,
                };
                sanitize(&mut sample);
                archive.write().await.record(&sample);
                if let Ok(line) = AgentMessage::Sample(sample).to_line() {
                    samples.send_replace(Arc::new(line));
                }
            }
            Some(_) = clients.join_next(), if !clients.is_empty() => {}
            result = bound.listener.accept() => {
                let Ok((stream, _)) = result else {
                    // Usually too many open files. Sampling must go on.
                    tokio::time::sleep(ACCEPT_PAUSE).await;
                    continue;
                };
                if clients.len() >= CLIENTS {
                    continue;
                }
                greeting.time = now();
                let mut line = format!("{PREAMBLE}\n").into_bytes();
                let hello = AgentMessage::Hello(greeting.clone());
                line.extend(hello.to_line().map_err(io::Error::other)?);
                let mut latest = samples.subscribe();
                if !latest.borrow().is_empty() {
                    latest.mark_changed();
                }
                clients.spawn(client::run(stream, line, latest, archive.clone()));
            }
        }
    }
}

/// Listen until the service manager or terminal asks us to stop.
pub(crate) async fn start(path: &Path, root: Root, config: &Path) -> io::Result<()> {
    let mut term = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    serve(path, root, config, utc, async move {
        tokio::select! {
            _ = term.recv() => {}
            _ = interrupt.recv() => {}
        }
    })
    .await
}

#[cfg(test)]
mod tests;
