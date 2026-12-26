//! Connects to servers with TLS. A program chooses only once which certificates it trusts, so the
//! client runs in a second copy of this test program.

use std::io::Write;
use std::process::Command;
use std::sync::Arc;

use rcgen::{CertifiedKey, KeyPair};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::crypto::ring;
use tokio_rustls::rustls::pki_types::PrivateKeyDer;

use super::*;
use crate::address;

/// Tells the second copy where to connect.
const URL: &str = "GAME_TEST_URL";

fn new_certificate() -> CertifiedKey<KeyPair> {
    rcgen::generate_simple_self_signed(["localhost".to_owned()]).unwrap()
}

/// Runs the real server behind TLS with `certificate`, and returns its address.
async fn start_tls_server(certificate: &CertifiedKey<KeyPair>) -> String {
    let server = start_server().await;
    let key = PrivateKeyDer::try_from(certificate.signing_key.serialize_der()).unwrap();
    // Deprecated for lacking post-quantum key exchange, but it is what the `ring` feature gives.
    #[expect(deprecated)]
    let provider = ring::default_provider();
    let config = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate.cert.der().clone()], key)
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let (listener, address) = listen().await;
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            // Fails when the client rejects the certificate.
            let Ok(mut player) = acceptor.accept(stream).await else {
                continue;
            };
            let mut server = TcpStream::connect(server).await.unwrap();
            // Fails when the client leaves without a TLS goodbye.
            let _ = tokio::io::copy_bidirectional(&mut player, &mut server).await;
        }
    });
    format!("wss://localhost:{}/play", address.port())
}

/// Joins from another program that trusts only `trusted`, and returns what it says. Blocks the
/// thread.
fn join_trusting(trusted: &CertifiedKey<KeyPair>, url: &str) -> String {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(trusted.cert.pem().as_bytes()).unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "game::session::tests::tls::second_copy"])
        .args(["--ignored", "--nocapture"])
        .env(URL, url)
        .env("SSL_CERT_FILE", file.path())
        .env_remove("SSL_CERT_DIR")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "the other tests start it"]
async fn second_copy() {
    let Ok(url) = std::env::var(URL) else {
        return;
    };
    let mut session = Session::new(url, "Ann".to_owned(), Login::None, false).unwrap();
    let has_ended = |session: &Session| {
        can_walk(session) || title(session).starts_with("No game server answers")
    };
    play_until(&mut session, "land or an error", has_ended).await;
    match session.message(Instant::now()) {
        None => println!("can walk"),
        Some(message) => println!("{message:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_player_joins_a_server_with_tls() {
    let certificate = new_certificate();
    let url = start_tls_server(&certificate).await;
    assert_eq!(address::check_url(&url), Ok(url.clone()));

    let said = join_trusting(&certificate, &url);

    assert!(said.contains("can walk"), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_with_the_wrong_certificate_is_not_trusted() {
    let url = start_tls_server(&new_certificate()).await;

    let said = join_trusting(&new_certificate(), &url);

    assert!(said.contains("No game server answers"), "{said}");
    assert!(said.contains("invalid peer certificate"), "{said}");
}
