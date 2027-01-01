//! New connections to a gateway that has a certificate: HTTPS, or plain HTTP.
//!
//! Programs on the gateway's own machine may use plain HTTP even so. `wye run`,
//! `wye status` and a container's health check do, so they needn't know a name
//! that's in the certificate, or trust its CA.

use std::{io, net::IpAddr, sync::Arc, time::Duration};

use rustls::ServerConfig;
use tokio::{net::TcpStream, time::timeout};
use tokio_rustls::{TlsAcceptor, server::TlsStream};
use tokio_util::either::Either;

/// How long a client may take to begin, and then to agree on the encryption.
/// The gateway waits as long for one when it stops.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// The first byte of an HTTPS connection: its first record is a handshake's.
/// Plain HTTP begins with a letter.
const HANDSHAKE: u8 = 0x16;

/// A client's connection, plain or encrypted.
pub(super) type ClientStream = Either<TcpStream, Box<TlsStream<TcpStream>>>;

/// The connection `stream`, encrypted with `https` if the client wants that.
pub(super) async fn open(stream: TcpStream, https: Arc<ServerConfig>) -> io::Result<ClientStream> {
    let open = async {
        let mut first = [0];
        // Nothing to read means that the client has closed.
        if stream.peek(&mut first).await? == 0 || first != [HANDSHAKE] {
            return Ok(Either::Left(stream));
        }
        let encrypted = TlsAcceptor::from(https).accept(stream).await?;
        Ok(Either::Right(Box::new(encrypted)))
    };
    timeout(HANDSHAKE_TIMEOUT, open).await?
}

/// Whether a client at `peer`, connected to the gateway's address `here`, runs
/// on the same machine, so that nobody else can read what it sends. A program
/// that connects to an address of its own machine does so from that address.
pub(crate) fn same_machine(peer: IpAddr, here: IpAddr) -> bool {
    // One that listens on IPv6 sees IPv4 addresses as `::ffff:127.0.0.1`.
    let peer = peer.to_canonical();
    peer.is_loopback() || peer == here.to_canonical()
}

#[cfg(test)]
mod tests {
    use gateway_core::config::Certificate;
    use tokio::{io::AsyncWriteExt, net::TcpListener, time::Instant};
    use wye_testkit::{TempDir, TestCa};

    use super::*;
    use crate::startup;

    /// What [`open`] makes of a client that sends `bytes` and then waits, and
    /// the seconds that takes.
    async fn opened(bytes: &[u8]) -> (io::Result<ClientStream>, u64) {
        let dir = TempDir::new("https");
        let (cert, key) = TestCa::generate().issue(2020..2040);
        std::fs::write(dir.join("cert.pem"), cert).unwrap();
        std::fs::write(dir.join("key.pem"), key).unwrap();
        let files = Certificate {
            cert_file: "cert.pem".into(),
            key_file: "key.pem".into(),
        };
        let https = startup::https(&files, &dir).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let mut client = TcpStream::connect(address).await.unwrap();
        client.write_all(bytes).await.unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        // The paused clock would run ahead of bytes that are still on their way.
        if !bytes.is_empty() {
            stream.peek(&mut [0]).await.unwrap();
        }
        let started = Instant::now();
        (open(stream, https).await, started.elapsed().as_secs())
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_begins_and_finishes_in_time() {
        let (plain, waited) = opened(b"G").await;
        assert!(matches!(plain, Ok(Either::Left(_))));
        assert_eq!(waited, 0);
        for begun in [&[][..], &[HANDSHAKE], &[HANDSHAKE, 3, 1, 2, 0, 1]] {
            let (none, waited) = opened(begun).await;
            assert_eq!(none.err().unwrap().kind(), io::ErrorKind::TimedOut);
            assert_eq!(waited, HANDSHAKE_TIMEOUT.as_secs());
        }
    }

    #[test]
    fn a_client_is_on_this_machine_or_on_another() {
        for (peer, here, same) in [
            ("127.0.0.1", "127.0.0.1", true),
            ("127.0.0.1", "127.0.0.2", true),
            ("::1", "::1", true),
            ("::ffff:127.0.0.1", "::ffff:127.0.0.1", true),
            ("192.168.1.5", "192.168.1.5", true),
            ("::ffff:192.168.1.5", "192.168.1.5", true),
            ("2001:db8::5", "2001:db8::5", true),
            ("192.168.1.6", "192.168.1.5", false),
            ("::ffff:192.168.1.6", "::ffff:192.168.1.5", false),
            // From a container's host, through the bridge.
            ("172.17.0.1", "172.17.0.2", false),
            ("2001:db8::6", "2001:db8::5", false),
        ] {
            let [peer, here] = [peer, here].map(|address| address.parse().unwrap());
            assert_eq!(same_machine(peer, here), same, "{peer} {here}");
        }
    }
}
