use super::*;
use crate::desktop::{
    broker::{serve_until, socket_path, splice_io},
    connect::Pool,
    record::Record,
};
use sheprd_client::relay_host::host_name;
use std::{
    io::{BufRead as _, BufReader, Read as _, Write as _},
    os::unix::net::UnixStream,
    time::Duration,
};
use tokio::sync::watch;

#[tokio::test(flavor = "multi_thread")]
async fn broker_reuses_one_warm_quic_connection_across_sessions() {
    let other = flow::other().await;
    let here = tempfile::tempdir().unwrap();
    let id = flow::pair_into(&other, here.path()).await;
    let host = host_name(&id);
    assert!(!Record::load(here.path(), &id).unwrap().relays.is_empty());

    let pool = Pool::default();
    let (stop, stopped) = watch::channel(false);
    let broker_dir = here.path().to_owned();
    let broker_pool = pool.clone();
    let server = tokio::spawn(async move { serve_until(&broker_dir, broker_pool, stopped).await });

    let socket = socket_path(here.path());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !socket.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "broker did not bind"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Two sequential sessions through the broker both reach the stand-in SSH
    // server and share a single cached QUIC connection.
    for payload in [&b"first"[..], &b"second"[..]] {
        let socket = socket.clone();
        let host = host.clone();
        let reply = tokio::task::spawn_blocking(move || {
            let mut stream = UnixStream::connect(&socket).unwrap();
            stream.write_all(format!("{host}\n").as_bytes()).unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut status = String::new();
            reader.read_line(&mut status).unwrap();
            assert_eq!(status, "OK\n");
            stream.write_all(payload).unwrap();
            let mut banner = [0u8; 14];
            reader.read_exact(&mut banner).unwrap();
            assert_eq!(&banner, b"SSH-2.0-test\r\n");
            let mut echoed = vec![0u8; payload.len()];
            reader.read_exact(&mut echoed).unwrap();
            echoed
        })
        .await
        .unwrap();
        assert_eq!(reply, payload);
    }
    assert_eq!(pool.len().await, 1);

    let _ = stop.send(true);
    server.await.unwrap().unwrap();
    assert!(!socket.exists());
}

#[test]
fn splice_io_returns_when_broker_closes_while_input_is_blocked() {
    struct BlockedInput(std::sync::mpsc::Receiver<()>);
    impl std::io::Read for BlockedInput {
        fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
            let _ = self.0.recv();
            Ok(0)
        }
    }

    let (client, mut broker) = UnixStream::pair().unwrap();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let mut output = Vec::new();
    let from_broker = BufReader::new(client.try_clone().unwrap());

    broker.write_all(b"goodbye").unwrap();
    drop(broker);

    let (done_tx, done_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        splice_io(BlockedInput(release_rx), &mut output, from_broker, client);
        let _ = done_tx.send(output);
    });

    let received = done_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("splice_io hung waiting for blocked input");
    assert_eq!(received, b"goodbye");
    let _ = release_tx.send(());
}

#[test]
fn splice_io_flushes_binary_frames_through_line_buffered_output() {
    let (client, mut broker) = UnixStream::pair().unwrap();
    let (mut ssh_read, ssh_write) = UnixStream::pair().unwrap();
    let (ssh_in_read, ssh_in_write) = UnixStream::pair().unwrap();
    ssh_read
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();

    let from_broker = BufReader::new(client.try_clone().unwrap());
    let output = std::io::LineWriter::new(ssh_write);
    let handle = std::thread::spawn(move || {
        splice_io(ssh_in_read, output, from_broker, client);
    });

    // Small binary SSH-like frame with no newline while the broker stays open.
    let frame = b"\x00\x00\x00\x1c\x06encrypted-without-newline";
    broker.write_all(frame).unwrap();
    let mut got = vec![0u8; frame.len()];
    ssh_read
        .read_exact(&mut got)
        .expect("line-buffered output deadlocked waiting for newline");
    assert_eq!(got, frame);

    drop(broker);
    drop(ssh_in_write);
    handle.join().unwrap();
}
