//! Link-local DNS-SD discovery. A result is an untrusted hint. Only a QR and
//! subsequent mutual authentication may establish the peer's identity.
use crate::pairing::local;
use mdns_sd::{DaemonStatus, Error, IfKind, Result, ServiceDaemon, ServiceEvent, ServiceInfo};
use std::{
    collections::BTreeMap,
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant},
};

pub const SERVICE: &str = "_aetherdeck._udp.local.";
const TTL: u32 = 15;
const MAX_RESULTS: usize = 32;

struct Discovery(ServiceDaemon);
impl Drop for Discovery {
    fn drop(&mut self) {
        let _ = self.0.shutdown();
    }
}

impl Discovery {
    fn start(interface: IpAddr) -> Result<Self> {
        if !local(interface) {
            return Err(Error::Msg("Select a private local interface".into()));
        }
        let daemon = Self(ServiceDaemon::new()?);
        daemon.0.disable_interface(IfKind::All)?;
        daemon.0.enable_interface(IfKind::Addr(interface))?;
        let status = daemon
            .0
            .status()?
            .recv_timeout(Duration::from_millis(500))
            .map_err(|_| Error::Msg("mDNS did not start".into()))?;
        let joined = matches!(status,DaemonStatus::Running(ref s) if
            s.enabled_intfs().iter().flat_map(|intf|[intf.ipv4(),intf.ipv6()])
            .flatten().any(|m|m.is_joined()&&m.addrs().contains(&interface)));
        if !joined {
            return Err(Error::Msg(
                "Selected interface cannot receive multicast".into(),
            ));
        }
        Ok(daemon)
    }
}

/// Dropping the owner sends a goodbye and shuts down the service. If multicast
/// goodbye packets are lost, the announcement expires after at most 15 seconds.
#[must_use = "Keep this guard until the pairing offer is consumed or expires"]
pub struct Advertisement {
    daemon: Discovery,
    fullname: String,
}
impl Drop for Advertisement {
    fn drop(&mut self) {
        if let Ok(ack) = self.daemon.0.unregister(&self.fullname) {
            let _ = ack.recv_timeout(Duration::from_millis(100));
        }
    }
}
fn service(addr: SocketAddr) -> Result<ServiceInfo> {
    if addr.port() == 0 || !local(addr.ip()) {
        return Err(Error::Msg(
            "An explicit local listener and port are required".into(),
        ));
    }
    let name = format!("AetherDeck {}", addr.port());
    let hostname = format!("ad-{}.local.", addr.port());
    let mut info = ServiceInfo::new(
        SERVICE,
        &name,
        &hostname,
        addr.ip(),
        addr.port(),
        &[("v", "1")][..],
    )?;
    info.set_interfaces(vec![IfKind::Addr(addr.ip())]);
    info.set_host_ttl(TTL)?;
    info.set_other_ttl(TTL)?;
    Ok(info)
}
/// Advertise the address of an already-bound host without exposing its name,
/// identity, pairing code, keys or certificate fingerprint in DNS.
pub fn advertise(addr: SocketAddr) -> Result<Advertisement> {
    let info = service(addr)?;
    let daemon = Discovery::start(addr.ip())?;
    let fullname = info.get_fullname().to_owned();
    daemon.0.register(info)?;
    Ok(Advertisement { daemon, fullname })
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct DiscoveredHost {
    pub name: String,
    pub address: SocketAddr,
}
fn instance(name: &str) -> Option<&str> {
    name.strip_suffix(SERVICE)?
        .strip_suffix('.')
        .filter(|name| {
            !name.is_empty()
                && name.len() <= 63
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b" ._-".contains(&b))
        })
}

/// Bounded blocking browse. Use a worker thread, never the media or UI thread.
/// Scope discovery to the selected interface. The QR determines where to connect.
pub fn discover(interface: IpAddr, timeout: Duration) -> Result<Vec<DiscoveredHost>> {
    let daemon = Discovery::start(interface)?;
    let events = daemon.0.browse(SERVICE)?;
    let mut found = BTreeMap::new();
    let start = Instant::now();
    let duration = timeout.min(Duration::from_secs(30));
    while let Some(remaining) = duration.checked_sub(start.elapsed()) {
        let event = match events.recv_timeout(remaining) {
            Ok(event) => event,
            Err(mdns_sd::RecvTimeoutError::Timeout) => break,
            Err(mdns_sd::RecvTimeoutError::Disconnected) => return Err(Error::DaemonShutdown),
        };
        match event {
            ServiceEvent::ServiceResolved(info)
                if info.get_property_val_str("v") == Some("1") && info.port != 0 =>
            {
                let Some(name) = instance(&info.fullname) else {
                    continue;
                };
                found.retain(|_, previous| previous != name);
                for addr in info.get_addresses() {
                    let ip = addr.to_ip_addr().to_canonical();
                    if found.len() >= MAX_RESULTS {
                        break;
                    }
                    if local(ip)
                        && ip.is_ipv4() == interface.is_ipv4()
                        && ip.is_loopback() == interface.is_loopback()
                    {
                        found.insert(SocketAddr::new(ip, info.port), name.to_owned());
                    }
                }
            }
            ServiceEvent::ServiceRemoved(_, fullname) => {
                if let Some(name) = instance(&fullname) {
                    found.retain(|_, previous| previous != name)
                }
            }
            _ => {}
        }
    }
    daemon.0.stop_browse(SERVICE)?;
    Ok(found
        .into_iter()
        .map(|(address, name)| DiscoveredHost { address, name })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_secret_or_wildcard_in_announcement() -> Result<()> {
        let info = service(([192, 168, 1, 4], 8081).into())?;
        assert_eq!(info.get_property_val_str("v"), Some("1"));
        assert_eq!(info.get_properties().iter().count(), 1);
        assert_eq!(info.get_host_ttl(), TTL);
        assert_eq!(info.get_other_ttl(), TTL);
        assert_eq!(instance(info.get_fullname()), Some("AetherDeck 8081"));
        assert_eq!(instance("poison\n._aetherdeck._udp.local."), None);
        for bad in [
            ([8, 8, 8, 8], 80),
            ([0, 0, 0, 0], 1234),
            ([127, 0, 0, 1], 0),
        ] {
            assert!(service(bad.into()).is_err())
        }
        Ok(())
    }
}
