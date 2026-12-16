//! The tunnel over a Tokio stream, as the daemon runs it.

use super::*;
use crate::{
    Error, Initiator, Responder,
    stream::{accept, connect},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};

#[tokio::test]
async fn bytes_cross_a_tunnel_both_ways_and_close_cleanly() {
    let (phone, computer) = (keys(1), keys(2));
    let (dialer_side, listener_side) = duplex(4_096);
    let listener = tokio::spawn(async move {
        let computer = keys(2);
        let paired = keys(1).identity().x25519();
        let responder = Responder::session(&computer, &ROUTE).unwrap();
        accept(listener_side, responder, |remote| *remote == paired).await
    });
    let identity = computer.identity();
    let (initiator, first) = Initiator::session(&phone, &identity, &ROUTE).unwrap();
    let mut dialing = connect(dialer_side, initiator, &first, identity.x25519())
        .await
        .unwrap();
    assert!(!listener.is_finished());
    dialing.io.write_all(b"first").await.unwrap();
    let mut listening = listener.await.unwrap().unwrap();
    let mut first_bytes = [0; 5];
    listening.io.read_exact(&mut first_bytes).await.unwrap();
    assert_eq!(&first_bytes, b"first");
    assert_eq!(dialing.hash, listening.hash);
    assert_eq!(listening.remote, phone.identity().x25519());

    // More than one record's worth, to cross record boundaries.
    let big = vec![0x42; 100_000];
    let writer = {
        let big = big.clone();
        tokio::spawn(async move {
            dialing.io.write_all(&big).await.unwrap();
            dialing.io.shutdown().await.unwrap();
            dialing
        })
    };
    let mut received = Vec::new();
    listening.io.read_to_end(&mut received).await.unwrap();
    assert_eq!(received, big);
    let mut dialing = writer.await.unwrap();
    listening.io.write_all(b"reply").await.unwrap();
    listening.io.shutdown().await.unwrap();
    let mut reply = Vec::new();
    dialing.io.read_to_end(&mut reply).await.unwrap();
    assert_eq!(reply, b"reply");
    assert!(listening.task.await.unwrap().is_ok());
    assert!(dialing.task.await.unwrap().is_ok());
}

#[tokio::test]
async fn an_unpaired_dialer_is_refused_and_hears_nothing() {
    let (stranger, computer) = (keys(9), keys(2));
    let (dialer_side, listener_side) = duplex(4_096);
    let listener = tokio::spawn(async move {
        let computer = keys(2);
        let responder = Responder::session(&computer, &ROUTE).unwrap();
        accept(listener_side, responder, |_| false).await
    });
    let identity = computer.identity();
    let (initiator, first) = Initiator::session(&stranger, &identity, &ROUTE).unwrap();
    let listener_key = identity.x25519();
    let dialing =
        tokio::spawn(async move { connect(dialer_side, initiator, &first, listener_key).await });
    assert!(matches!(listener.await.unwrap(), Err(Error::Refused)));
    // The listener dropped its side without answering.
    assert!(matches!(dialing.await.unwrap(), Err(Error::Closed)));
}

/// A paired phone and computer with a tunnel between them, over a stream
/// that holds `capacity` bytes each way.
async fn tunnels(capacity: usize) -> (crate::stream::Tunnel, crate::stream::Tunnel) {
    let (phone, computer) = (keys(1), keys(2));
    let (dialer_side, listener_side) = duplex(capacity);
    let listener = tokio::spawn(async move {
        let computer = keys(2);
        let responder = Responder::session(&computer, &ROUTE).unwrap();
        accept(listener_side, responder, |_| true).await
    });
    let identity = computer.identity();
    let (initiator, first) = Initiator::session(&phone, &identity, &ROUTE).unwrap();
    let mut dialing = connect(dialer_side, initiator, &first, identity.x25519())
        .await
        .unwrap();
    dialing.io.write_u8(7).await.unwrap();
    let mut listening = listener.await.unwrap().unwrap();
    assert_eq!(listening.io.read_u8().await.unwrap(), 7);
    (dialing, listening)
}

#[tokio::test]
async fn pending_input_does_not_discard_a_reply_on_drop() {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        for trial in 0..8 {
            let (mut dialing, mut listening) = tunnels(1 << 20).await;
            // More than both plaintext pipes combined. The listener's reader
            // goes away while its pump is trying to deliver this input.
            dialing.io.write_all(&vec![1; 300_000]).await.unwrap();
            dialing.io.shutdown().await.unwrap();
            listening.io.write_all(b"reply").await.unwrap();
            if trial % 2 == 0 {
                listening.io.shutdown().await.unwrap();
            }
            drop(listening.io);
            let mut reply = Vec::new();
            dialing.io.read_to_end(&mut reply).await.unwrap();
            assert_eq!(reply, b"reply");
            listening.task.await.unwrap().unwrap();
            dialing.task.await.unwrap().unwrap();
        }
    })
    .await
    .unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_silent_peer_cannot_keep_a_dropped_tunnel_alive() {
    let (dialing, listening) = tunnels(4096).await;
    let ended = tokio::time::timeout(std::time::Duration::from_secs(4), dialing.close()).await;
    assert!(matches!(ended, Ok(Err(Error::Closed))));
    drop(listening);
}

#[tokio::test]
async fn explicit_close_flushes_both_directions_over_a_one_byte_stream() {
    let (a, b) = tunnels(1).await;
    let (a, b) = tokio::join!(a.close(), b.close());
    a.unwrap();
    b.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_blocked_write_cannot_hold_the_pump_past_drop() {
    let (mut dialing, listening) = tunnels(64).await;
    // Fill the peer's plaintext pipe, then leave our own write blocked.
    dialing.io.write_all(&vec![1; 100_000]).await.unwrap();
    drop(dialing.io);
    let ended = tokio::time::timeout(std::time::Duration::from_secs(4), dialing.task).await;
    assert!(matches!(ended, Ok(Ok(Err(Error::Closed)))));
    drop(listening);
}

#[tokio::test]
async fn a_cut_is_not_clean_eof() {
    let (dialing, mut listening) = tunnels(4096).await;
    dialing.task.abort();
    let error = listening.io.read(&mut [0]).await.unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::UnexpectedEof);
    assert!(matches!(listening.task.await.unwrap(), Err(Error::Closed)));
}

#[tokio::test]
async fn no_confirmation_means_no_accepted_session() {
    let computer = keys(2);
    let identity = computer.identity();
    let (initiator, first) = Initiator::session(&keys(1), &identity, &ROUTE).unwrap();
    let (a, b) = duplex(4096);
    let responder = Responder::session(&computer, &ROUTE).unwrap();
    let dial = async {
        let mut tunnel = connect(a, initiator, &first, identity.x25519())
            .await
            .unwrap();
        tunnel.io.shutdown().await.unwrap();
    };
    let ((), result) = tokio::join!(dial, accept(b, responder, |_| true));
    assert!(matches!(result, Err(Error::Closed)));
}

#[tokio::test]
async fn wrong_pairing_secret_never_returns_a_listener_tunnel() {
    let computer = keys(2);
    let identity = computer.identity();
    let (initiator, first) = Initiator::pairing(
        &keys(1),
        &identity.x25519(),
        &identity.fingerprint(),
        &ROUTE,
        &[3; 32],
    )
    .unwrap();
    let (a, b) = duplex(4096);
    let responder = Responder::pairing(&computer, &ROUTE, &[4; 32]).unwrap();
    let (dial, listen) = tokio::join!(
        connect(a, initiator, &first, identity.x25519()),
        accept(b, responder, |_| true)
    );
    assert!(matches!(dial, Err(Error::Handshake(_))));
    assert!(matches!(listen, Err(Error::Closed)));
}

#[tokio::test]
async fn a_wrong_handshake_length_is_rejected_before_reading_the_body() {
    let (mut a, b) = duplex(2);
    a.write_u16(u16::MAX).await.unwrap();
    let computer = keys(2);
    let responder = Responder::session(&computer, &ROUTE).unwrap();
    assert!(matches!(
        accept(b, responder, |_| true).await,
        Err(Error::Malformed)
    ));
}

#[tokio::test]
async fn both_sides_sending_at_once_do_not_wait_on_each_other() {
    // A stream far smaller than what each side sends: each pump's write
    // waits for the other pump to read, which it must keep doing.
    let (dialing, listening) = tunnels(1_024).await;
    let exchange = |tunnel: crate::stream::Tunnel, byte: u8, expected: u8| async move {
        let (mut read, mut write) = tokio::io::split(tunnel.io);
        let sent = vec![byte; 1_000_000];
        let writer = tokio::spawn(async move {
            write.write_all(&sent).await.unwrap();
            write
        });
        let mut received = vec![0; 1_000_000];
        read.read_exact(&mut received).await.unwrap();
        assert!(received.iter().all(|byte| *byte == expected));
        writer.await.unwrap();
    };
    let both = async {
        tokio::join!(
            exchange(dialing, 0x11, 0x22),
            exchange(listening, 0x22, 0x11)
        );
    };
    tokio::time::timeout(std::time::Duration::from_secs(30), both)
        .await
        .expect("two-way traffic froze");
}
