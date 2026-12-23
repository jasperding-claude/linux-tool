use super::*;
use tokio::io::{duplex, AsyncBufReadExt, BufReader};

#[tokio::test(start_paused = true)]
async fn slow_reader_gets_latest_sample_without_delaying_other_readers() {
    let (samples, slow) = watch::channel(Arc::new(Vec::new()));
    let fast = samples.subscribe();
    let (_tx, rx) = mpsc::channel(QUEUE);
    let (_tx2, rx2) = mpsc::channel(QUEUE);
    let (output, mut input) = duplex(1);
    let (other, mut reader) = duplex(32);
    let archive = SharedArchive::default();
    let blocked = tokio::spawn(write(output, slow, rx, archive.clone()));
    let live = tokio::spawn(write(other, fast, rx2, archive));
    samples.send_replace(Arc::new(b"first".to_vec()));
    assert_eq!(input.read_u8().await.unwrap(), b'f');
    let mut buf = [0; 5];
    reader.read_exact(&mut buf).await.unwrap();
    assert_eq!(&buf, b"first");
    for byte in 0..100 {
        samples.send_replace(Arc::new(vec![byte]));
        assert_eq!(reader.read_u8().await.unwrap(), byte);
    }
    input.read_exact(&mut buf).await.unwrap();
    assert_eq!(&buf, b"irst\x63");
    samples.send_replace(Arc::new(vec![0; 64]));
    assert_eq!(input.read_u8().await.unwrap(), 0);
    tokio::time::advance(Duration::from_secs(31)).await;
    assert_eq!(
        blocked.await.unwrap().unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
    live.abort();
}

#[tokio::test]
async fn full_queue_preserves_replies_and_reports_busy() {
    let mut bytes = Vec::new();
    for request_id in 1..=3 {
        bytes.extend(
            Request::GetHistory(GetHistory {
                request_id,
                from: 1,
                to: 2,
                max_points: 1,
            })
            .to_line()
            .unwrap(),
        );
    }
    bytes.extend(b"bad\n");
    let (tx, rx) = mpsc::channel(QUEUE);
    let reading = tokio::spawn(async move { read(bytes.as_slice(), tx).await });
    tokio::task::yield_now().await;
    assert_eq!(rx.len(), 2);
    let (output, input) = duplex(1);
    let (samples, watch) = watch::channel(Arc::new(Vec::new()));
    let writer = tokio::spawn(write(output, watch, rx, SharedArchive::default()));
    let mut lines = BufReader::new(input).lines();
    for id in 1..=2 {
        let line = lines.next_line().await.unwrap().unwrap();
        assert!(
            line.contains("\"type\":\"history\"") && line.contains(&format!("\"request_id\":{id}"))
        );
    }
    let busy = lines.next_line().await.unwrap().unwrap();
    assert!(busy.contains("\"request_id\":3") && busy.contains("\"code\":\"busy\""));
    assert!(lines
        .next_line()
        .await
        .unwrap()
        .unwrap()
        .contains("invalid_request"));
    drop(samples);
    reading.await.unwrap().unwrap();
    writer.await.unwrap().unwrap();
}
