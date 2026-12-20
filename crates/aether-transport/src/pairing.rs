use super::{Peer, Result, TransportError};
use aether_crypto::{
    LockedBytes,
    pairing::{ClientOffer, Comparison, HostOffer, destination},
    session::EXPORTER_LABEL,
};
use aether_proto::Role;
use quinn::{
    Connection, Endpoint, RecvStream, SendStream, TransportConfig,
    crypto::rustls::{QuicClientConfig, QuicServerConfig},
};
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
};
use sha2::{Digest, Sha256};
use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};

const NAME: &str = "aetherdeck.local";
const PROTOCOL: &[u8] = b"aetherdeck/1";
const DEADLINE: Duration = Duration::from_secs(120);

// v1 explicitly negotiates classical ephemeral DH. The ring backend
// supports the two protocol ciphers on the Android and Windows targets.
fn default_provider() -> rustls::crypto::CryptoProvider {
    #[expect(
        deprecated,
        reason = "v1 specifies classical X25519; ring lacks hybrid post-quantum KEM"
    )]
    let mut provider = rustls::crypto::ring::default_provider();
    // RFC 9001 §5.2 requires AES-128-GCM in both providers for public
    // Initial packets. Our server prioritizes AES-256 and ChaCha20 for traffic.
    provider
        .cipher_suites
        .sort_by_key(|suite| suite.suite() == rustls::CipherSuite::TLS13_AES_128_GCM_SHA256);
    provider
}

#[derive(Debug)]
struct Pin([u8; 32]);

impl ServerCertVerifier for Pin {
    fn verify_server_cert(
        &self,
        leaf: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        if !chain.is_empty() || self.0 != fingerprint(leaf) {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::UnknownIssuer,
            ));
        }
        // A QR pins exactly this one-use certificate. Additionally verify validity,
        // server name, EKU and constraints via WebPKI, without any public roots.
        let mut roots = rustls::RootCertStore::empty();
        roots.add(leaf.clone().into_owned())?;
        rustls::client::WebPkiServerVerifier::builder_with_provider(
            Arc::new(roots),
            Arc::new(default_provider()),
        )
        .build()
        .map_err(|_| rustls::Error::InvalidCertificate(rustls::CertificateError::BadEncoding))?
        .verify_server_cert(leaf, chain, name, ocsp, now)
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.3 required".into()))
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            signature,
            &default_provider().signature_verification_algorithms,
        )
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn fingerprint(cert: &CertificateDer<'_>) -> [u8; 32] {
    Sha256::digest(cert.as_ref()).into()
}

fn transport() -> Arc<TransportConfig> {
    let mut cfg = TransportConfig::default();
    cfg.max_concurrent_bidi_streams(1u32.into())
        .max_concurrent_uni_streams(0u32.into())
        .stream_receive_window(65536u32.into())
        .send_window(65536)
        .datagram_receive_buffer_size(Some(2 * 1024 * 1024))
        .datagram_send_buffer_size(256 * 1024)
        .keep_alive_interval(Some(Duration::from_secs(3)))
        .initial_rtt(Duration::from_millis(10))
        .allow_spin(false);
    Arc::new(cfg)
}

pub(crate) fn local(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(a) => a.is_loopback() || a.is_link_local() || a.is_private(),
        IpAddr::V6(a) => a.is_loopback() || a.is_unique_local(),
    }
}

/// One QR per endpoint. Bind to an explicit local interface rather than all NICs.
pub struct Host {
    endpoint: Endpoint,
    offer: HostOffer,
}
impl Host {
    pub fn bind(addr: SocketAddr) -> Result<Self> {
        if !local(addr.ip()) {
            return Err(TransportError::Tls);
        }
        let generated = rcgen::generate_simple_self_signed(vec![NAME.into()])
            .map_err(|_| TransportError::Tls)?;
        let pin = fingerprint(generated.cert.der());
        let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|_| TransportError::Tls)?
            .with_no_client_auth()
            .with_single_cert(
                vec![generated.cert.der().clone()],
                PrivatePkcs8KeyDer::from(generated.signing_key.serialize_der()).into(),
            )
            .map_err(|_| TransportError::Tls)?;
        tls.alpn_protocols = vec![PROTOCOL.into()];
        tls.ignore_client_order = true;
        tls.max_early_data_size = 0;
        tls.send_tls13_tickets = 0;
        let mut config = quinn::ServerConfig::with_crypto(Arc::new(
            QuicServerConfig::try_from(tls).map_err(|_| TransportError::Tls)?,
        ));
        config.transport_config(transport());
        let endpoint = Endpoint::server(config, addr)?;
        let offer = HostOffer::new(endpoint.local_addr()?, pin)?;
        Ok(Self { endpoint, offer })
    }

    pub fn local_addr(&self) -> Result<SocketAddr> {
        Ok(self.endpoint.local_addr()?)
    }

    pub fn qr(&self) -> &[u8] {
        self.offer.qr()
    }

    pub async fn accept(self) -> Result<PendingPeer> {
        timed(async move {
            let incoming = self.endpoint.accept().await.ok_or(TransportError::Closed)?;
            if !local(incoming.remote_address().ip()) {
                incoming.refuse();
                return Err(TransportError::Tls);
            }
            let connection = incoming.await?;
            let (mut tx, mut rx) = connection.accept_bi().await?;
            let mut hello = [0; 97];
            rx.read_exact(&mut hello).await?;
            let (pending, reply) = self.offer.accept(&hello)?;
            tx.write_all(&reply).await?;
            let mut proof = [0; 32];
            rx.read_exact(&mut proof).await?;
            let comparison = pending.finish(&proof)?;
            Ok(PendingPeer {
                endpoint: self.endpoint,
                connection,
                tx,
                rx,
                role: Role::Host,
                comparison,
            })
        })
        .await
    }
}
async fn timed<T>(op: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(DEADLINE, op)
        .await
        .map_err(|_| TransportError::Timeout)?
}

/// Bind a handheld socket to the selected local address and authenticate a QR-scanned host.
pub async fn connect(bind: SocketAddr, qr: &[u8]) -> Result<PendingPeer> {
    let (remote, pin) = destination(qr)?;
    if !local(bind.ip()) || remote.is_ipv4() != bind.is_ipv4() {
        return Err(TransportError::Tls);
    }
    timed(async {
        let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|_| TransportError::Tls)?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pin(pin)))
            .with_no_client_auth();
        tls.alpn_protocols = vec![PROTOCOL.into()];
        tls.enable_early_data = false;
        tls.resumption = rustls::client::Resumption::disabled();
        let mut config = quinn::ClientConfig::new(Arc::new(
            QuicClientConfig::try_from(tls).map_err(|_| TransportError::Tls)?,
        ));
        config.transport_config(transport());
        let endpoint = Endpoint::client(bind)?;
        let connection = endpoint.connect_with(config, remote, NAME)?.await?;
        let certs = connection
            .peer_identity()
            .and_then(|identity| identity.downcast::<Vec<CertificateDer<'static>>>().ok())
            .ok_or(TransportError::Tls)?;
        let observed = fingerprint(certs.first().ok_or(TransportError::Tls)?);
        let (client, hello) = ClientOffer::start(qr, observed)?;
        let (mut tx, mut rx) = connection.open_bi().await?;
        tx.write_all(&hello).await?;
        let mut reply = [0; 97];
        rx.read_exact(&mut reply).await?;
        let (comparison, proof) = client.finish(&reply)?;
        tx.write_all(&proof).await?;
        Ok(PendingPeer {
            endpoint,
            connection,
            tx,
            rx,
            role: Role::Player,
            comparison,
        })
    })
    .await
}

pub struct PendingPeer {
    endpoint: Endpoint,
    connection: Connection,
    tx: SendStream,
    rx: RecvStream,
    role: Role,
    comparison: Comparison,
}
impl PendingPeer {
    pub fn sas(&self) -> [u8; 6] {
        self.comparison.sas()
    }
    /// The caller supplies the code seen on the *other* device.
    pub async fn confirm(mut self, other: &[u8; 6]) -> Result<Peer> {
        let paired = self.comparison.confirm(other)?;
        timed(async move {
            let mut exporter = LockedBytes::new(32)?;
            self.connection
                .export_keying_material(&mut exporter, EXPORTER_LABEL, &[])
                .map_err(|_| TransportError::Tls)?;
            let exporter = exporter[..].try_into().map_err(|_| TransportError::Tls)?;
            let keys = if self.role == Role::Host {
                let mut hello = [0; 96];
                self.rx.read_exact(&mut hello).await?;
                let (session, reply) = paired.respond(exporter, &hello)?;
                self.tx.write_all(&reply).await?;
                session
            } else {
                let (pending, hello) = paired.initiate(exporter)?;
                self.tx.write_all(&hello).await?;
                let mut reply = [0; 80];
                self.rx.read_exact(&mut reply).await?;
                pending.finish(&reply)?
            };
            Peer::start(
                self.endpoint,
                self.connection,
                self.tx,
                self.rx,
                self.role,
                keys,
            )
            .await
        })
        .await
    }
}

/// Local diagnostic only. Both SAS displays live in this process. Never
/// compare SAS programmatically across a network or auto-accept a remote QR.
pub async fn loopback_pair() -> Result<(Peer, Peer)> {
    let bind = SocketAddr::from(([127, 0, 0, 1], 0));
    let host = Host::bind(bind)?;
    let mut qr = LockedBytes::new(host.qr().len())?;
    qr.copy_from_slice(host.qr());
    let (host, player) = tokio::try_join!(host.accept(), connect(bind, &qr))?;
    let (host_code, player_code) = (host.sas(), player.sas());
    tokio::try_join!(host.confirm(&player_code), player.confirm(&host_code))
}
