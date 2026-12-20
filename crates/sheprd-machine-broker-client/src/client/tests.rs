#[allow(clippy::expect_used)]
mod suite {
    use super::super::*;
    use crate::protocol::{
        CapacityInfo, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES, Reply, Request, WireResponse,
        read_frame, write_frame,
    };
    use std::{os::unix::net::UnixStream, thread};

    #[test]
    fn incomplete_exchange_poisons_client_against_late_replies() {
        let (client_stream, server_stream) = UnixStream::pair().expect("pair");
        let server = thread::spawn(move || {
            let _req: Request = read_frame(&server_stream, MAX_REQUEST_BYTES).expect("read req");
            // Delay reply past client's read timeout so a late reply sits on the wire.
            thread::sleep(Duration::from_millis(120));
            let _ = write_frame(
                &server_stream,
                &WireResponse::ok(Reply::Capacity {
                    capacity: CapacityInfo::new(0, 0, 2),
                }),
                MAX_RESPONSE_BYTES,
            );
        });

        let mut client = Client {
            stream: client_stream,
            broken: false,
            write_timeout: Duration::from_secs(1),
            read_timeout: Duration::from_millis(40),
        };
        let first = client.capacity();
        assert!(matches!(first, Err(Error::Io(_))));

        // Even after the server's late reply arrives, the next call must refuse
        // rather than consuming the stale reply.
        let _ = server.join();
        let second = client.capacity();
        assert!(matches!(second, Err(Error::Protocol(_))));
    }
}
