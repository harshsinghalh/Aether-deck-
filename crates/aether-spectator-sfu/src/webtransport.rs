//! Adapter for an existing host-owned HTTP/3 endpoint. Never opens a listener.
//! Pin the ephemeral WebTransport leaf independently of the trusted HTTPS origin.
use super::{
    FanOut, ViewerId,
    viewer::{HELLO, PATH, READY, media_record},
};
use aether_crypto::{
    LockedBytes,
    approval::{Authority, viewer_subject},
    session::Session,
    spectator::{Issuer, Revocation, TOKEN_LEN},
};
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    sync::Mutex,
    time::Duration,
};
use tokio::time::timeout;
use wtransport::{Connection, RecvStream, SendStream, endpoint::SessionRequest};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("viewer connection refused")]
    Origin,
    #[error("viewer connection ended")]
    Transport,
    #[error("invalid viewer handshake")]
    Protocol,
    #[error("viewer deadline passed")]
    Deadline,
    #[error("approval failed")]
    Approval(#[from] aether_crypto::Error),
    #[error("viewer unavailable")]
    Viewer(#[from] super::Error),
}
type Result<T> = std::result::Result<T, Error>;
fn local(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local() || ip.is_loopback()
}
fn authority(addr: SocketAddrV4) -> String {
    if addr.port() == 443 {
        addr.ip().to_string()
    } else {
        addr.to_string()
    }
}

/// URL includes the publicly verifiable certificate pin only. Never put a
/// connection-bound invitation or a signed capability into a URL.
pub fn link(addr: SocketAddrV4, pin: &[u8; 32]) -> Result<String> {
    if !local(*addr.ip()) || addr.port() == 0 {
        return Err(Error::Origin);
    }
    let hex: String = pin.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!("https://{}/watch/#{hex}", authority(addr)))
}

pub struct BrowserRequest {
    connection: Connection,
    tx: SendStream,
    rx: RecvStream,
    exporter: LockedBytes,
}
impl BrowserRequest {
    /// Pass the actual bound address. Require same-origin and an approved
    /// local IPv4 address. No application data is sent before explicit consent.
    pub async fn accept(request: SessionRequest, addr: SocketAddrV4) -> Result<Self> {
        let remote = request.remote_address().ip().to_canonical();
        let allowed = addr.port() != 0
            && local(*addr.ip())
            && matches!(remote,std::net::IpAddr::V4(ip) if local(ip)&&ip.is_loopback()==addr.ip().is_loopback())
            && request.authority() == authority(addr)
            && request.path() == PATH
            && request.origin() == Some(format!("https://{}", authority(addr)).as_str());
        if !allowed {
            request.forbidden().await;
            return Err(Error::Origin);
        }
        timeout(Duration::from_secs(5), async {
            let connection = request.accept().await.map_err(|_| Error::Transport)?;
            let (tx, mut rx) = connection.accept_bi().await.map_err(|_| Error::Transport)?;
            let mut hello = [0; 4];
            rx.read_exact(&mut hello)
                .await
                .map_err(|_| Error::Transport)?;
            if &hello != HELLO {
                return Err(Error::Protocol);
            }
            let mut exporter = LockedBytes::new(32).map_err(|_| Error::Transport)?;
            connection
                .export_keying_material(
                    &mut exporter,
                    b"EXPORTER-AetherDeck-v1-viewer",
                    b"read-only",
                )
                .map_err(|_| Error::Transport)?;
            Ok(Self {
                connection,
                tx,
                rx,
                exporter,
            })
        })
        .await
        .map_err(|_| Error::Deadline)?
    }
    fn binding(&self) -> Result<&[u8; 32]> {
        self.exporter[..].try_into().map_err(|_| Error::Transport)
    }
    /// Use with Authority::challenge(Purpose::ApproveSpectator, subject_id).
    pub fn subject_id(&self) -> Result<u64> {
        Ok(viewer_subject(self.binding()?))
    }

    /// The authority must have already verified a signature for this subject
    /// on this active host session. Both the approval and signed token are consumed.
    pub async fn authorize(
        mut self,
        authority: &mut Authority,
        session: &Session,
        request_id: u64,
        issuer: &Issuer,
        fan: &Mutex<FanOut>,
    ) -> Result<BrowserViewer> {
        let invite = authority.invite(session, request_id, issuer, self.binding()?)?;
        timeout(Duration::from_secs(5), async move {
            self.tx
                .write_all(invite.token())
                .await
                .map_err(|_| Error::Transport)?;
            let mut token = LockedBytes::new(TOKEN_LEN).map_err(|_| Error::Transport)?;
            self.rx
                .read_exact(&mut token)
                .await
                .map_err(|_| Error::Transport)?;
            // Require FIN. No reusable uplink, commands, keyboard or input channel.
            if self
                .rx
                .read(&mut [0])
                .await
                .map_err(|_| Error::Transport)?
                .is_some()
            {
                return Err(Error::Protocol);
            }
            let (grant, revoke) = issuer.redeem(invite, &token, self.binding()?)?;
            let id = fan.lock().map_err(|_| Error::Transport)?.subscribe(grant)?;
            self.tx
                .write_all(READY)
                .await
                .map_err(|_| Error::Transport)?;
            Ok(BrowserViewer {
                connection: self.connection,
                tx: self.tx,
                id,
                revoke,
            })
        })
        .await
        .map_err(|_| Error::Deadline)?
    }
}

pub struct BrowserViewer {
    connection: Connection,
    tx: SendStream,
    id: ViewerId,
    revoke: Revocation,
}
impl BrowserViewer {
    pub fn id(&self) -> ViewerId {
        self.id
    }
    /// Submit one record. A slow writer fails closed instead of blocking
    /// gameplay. The host must drive each viewer from a separate worker.
    pub async fn send_next(&mut self, fan: &Mutex<FanOut>) -> Result<bool> {
        let Some(media) = fan.lock().map_err(|_| Error::Transport)?.take(self.id)? else {
            return Ok(false);
        };
        let bytes = media_record(&media)?;
        let sent = timeout(Duration::from_millis(150), self.tx.write_all(bytes)).await;
        match sent {
            Ok(Ok(())) => Ok(true),
            _ => {
                self.close();
                Err(Error::Transport)
            }
        }
    }
    fn close(&mut self) {
        self.revoke.revoke();
        self.connection.close(0u32.into(), b"viewer ended");
    }
    pub fn revoke(mut self, fan: &Mutex<FanOut>) {
        self.close();
        if let Ok(mut fan) = fan.lock() {
            fan.remove(self.id)
        }
    }
}
impl Drop for BrowserViewer {
    fn drop(&mut self) {
        self.close()
    }
}
