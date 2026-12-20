//! Bootstrap a single user-selected local emulator through its existing ADB authorization.
use super::{InputError, Packet, Result, Target, TouchSession};
use aether_crypto::LockedBytes;
use aether_proto::HEADER_LEN;
use chacha20poly1305::{ChaCha20Poly1305, aead::AeadInOut};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, Shutdown, SocketAddrV4, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroize;

fn local_serial(s: &str) -> bool {
    fn number(v: &str) -> Option<u16> {
        v.parse::<u16>()
            .ok()
            .filter(|n| *n != 0 && n.to_string() == v)
    }
    s.strip_prefix("emulator-")
        .and_then(number)
        .is_some_and(|n| n >= 1024 && n % 2 == 0)
        || s.strip_prefix("127.0.0.1:").and_then(number).is_some()
}

fn random(out: &mut [u8]) -> Result<()> {
    getrandom::fill(out).map_err(|_| InputError::Target)
}

// Use an independent random challenge for each connection. No key bytes in
// process arguments, device files, logs, or the untrusted forwarded socket.
fn challenge(stream: &mut TcpStream, key: &[u8]) -> Result<Forward> {
    let mut nonce = [0; 32];
    random(&mut nonce)?;
    stream.write_all(&nonce)?;
    let mut response = [0; 32];
    stream.read_exact(&mut response)?;
    let tag = |side: u8| -> Result<Hmac<Sha256>> {
        let mut mac = Hmac::<Sha256>::new_from_slice(key).map_err(|_| InputError::Target)?;
        mac.update(&[side]);
        mac.update(&nonce);
        Ok(mac)
    };
    tag(0)?
        .verify_slice(&response)
        .map_err(|_| InputError::Target)?;
    stream.write_all(&tag(1)?.finalize().into_bytes())?;
    // Require the authenticated guest to acknowledge that the cipher is available.
    stream.read_exact(&mut response)?;
    tag(4)?
        .verify_slice(&response)
        .map_err(|_| InputError::Target)?;
    let mut traffic = LockedBytes::new(32)?;
    let mut k = tag(2)?.finalize().into_bytes();
    traffic.copy_from_slice(&k);
    k.as_mut_slice().zeroize();
    Ok(Forward {
        key: traffic,
        epoch: 0,
        sequence: 0,
        bytes: 0,
        started: Instant::now(),
    })
}

const PREFIX: usize = 2 + 12 + 16;
const BUFFER: usize = PREFIX + HEADER_LEN + 8 * aether_proto::MAX_TOUCHES;

// Separate from the phone's QUIC keys. The adbd relay sees only sealed records.
struct Forward {
    key: LockedBytes,
    epoch: u32,
    sequence: u64,
    bytes: u64,
    started: Instant,
}
impl Forward {
    fn seal(&mut self, packet: Packet<'_>, out: &mut [u8; BUFFER]) -> Result<usize> {
        let len = PREFIX + HEADER_LEN + packet.payload().len();
        if len > BUFFER {
            return Err(InputError::Target);
        }
        if self.bytes + len as u64 > 100_000_000
            || self.started.elapsed() >= Duration::from_secs(60)
        {
            self.epoch = self.epoch.checked_add(1).ok_or(InputError::Closed)?;
            let mut mac =
                Hmac::<Sha256>::new_from_slice(&self.key).map_err(|_| InputError::Target)?;
            mac.update(&[3]);
            mac.update(&self.epoch.to_be_bytes());
            let mut next = mac.finalize().into_bytes();
            self.key.copy_from_slice(&next);
            next.as_mut_slice().zeroize();
            self.sequence = 0;
            self.bytes = 0;
            self.started = Instant::now();
        }
        let (prefix, body) = out[..len].split_at_mut(PREFIX);
        packet
            .header()
            .write(body)?
            .copy_from_slice(packet.payload());
        let mut nonce = [0u8; 12];
        nonce[..4].copy_from_slice(&self.epoch.to_be_bytes());
        nonce[4..].copy_from_slice(&self.sequence.to_be_bytes());
        let tag = ChaCha20Poly1305::new_from_slice(&self.key)
            .map_err(|_| InputError::Target)?
            .encrypt_inout_detached((&nonce).into(), b"AetherDeck/1 guest", body.into())
            .map_err(|_| InputError::Target)?;
        prefix[..2].copy_from_slice(&((len - 2) as u16).to_be_bytes());
        prefix[2..14].copy_from_slice(&nonce);
        prefix[14..].copy_from_slice(&tag);
        self.sequence = self.sequence.checked_add(1).ok_or(InputError::Closed)?;
        self.bytes += len as u64;
        Ok(len)
    }
}

struct Lease {
    adb: PathBuf,
    serial: String,
    path: String,
    pushed: bool,
    child: Option<Child>,
    forward: Option<String>,
}

impl Lease {
    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.adb);
        cmd.args(["-H", "127.0.0.1", "-P", "5037", "-s", &self.serial]);
        cmd
    }
    fn run(&self, args: &[&str]) -> Result<Vec<u8>> {
        let process = self.command().args(args).output()?;
        if !process.status.success() {
            return Err(InputError::Target);
        }
        Ok(process.stdout)
    }
    fn connect(&mut self, name: &str, width: u16, height: u16) -> Result<(TcpStream, Forward)> {
        let port_text = self.run(&["forward", "tcp:0", &format!("localabstract:{name}")])?;
        let port = std::str::from_utf8(&port_text)
            .ok()
            .and_then(|v| v.trim().parse::<u16>().ok())
            .filter(|n| *n != 0)
            .ok_or(InputError::Target)?;
        self.forward = Some(format!("tcp:{port}"));
        let mut key = LockedBytes::new(32)?;
        random(&mut key)?;
        let child = self
            .command()
            .args([
                "shell",
                "-T",
                &format!("CLASSPATH={}", self.path),
                "app_process",
                "/",
                "dev.aetherdeck.touch.Daemon",
                name,
                &width.to_string(),
                &height.to_string(),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let child = self.child.insert(child);
        child
            .stdin
            .take()
            .ok_or(InputError::Target)?
            .write_all(&key)?;
        let target = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
        let deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < deadline && child.try_wait()?.is_none() {
            let attempt = (|| {
                let mut stream =
                    TcpStream::connect_timeout(&target.into(), Duration::from_millis(200))?;
                stream.set_nodelay(true)?;
                stream.set_read_timeout(Some(Duration::from_secs(1)))?;
                stream.set_write_timeout(Some(Duration::from_millis(75)))?;
                let forward = challenge(&mut stream, &key)?;
                Ok((stream, forward))
            })();
            match attempt {
                Err(InputError::Io(_)) => thread::sleep(Duration::from_millis(25)),
                other => return other,
            }
        }
        Err(InputError::Target)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            // Give EOF-driven ACTION_CANCEL time to finish. Only our adb process
            // is terminated if the emulator disappears during teardown.
            let limit = Instant::now() + Duration::from_millis(500);
            while Instant::now() < limit && matches!(child.try_wait(), Ok(None)) {
                thread::sleep(Duration::from_millis(10));
            }
            if matches!(child.try_wait(), Ok(None)) {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        if let Some(local) = self.forward.take() {
            let _ = self.run(&["forward", "--remove", &local]);
        }
        if self.pushed {
            let _ = self.run(&["shell", "rm", "-f", &self.path]);
        }
    }
}

pub struct Guest {
    socket: TcpStream,
    forward: Forward,
    _lease: Lease,
}

impl Guest {
    /// Caller supplies trusted absolute paths, exact emulator serial from
    /// "adb devices" and the current logical guest display size. This never
    /// enables debugging, connects to new devices or requests elevation.
    pub fn connect(
        adb: &Path,
        serial: &str,
        dex: &Path,
        width: u16,
        height: u16,
    ) -> Result<TouchSession> {
        if !local_serial(serial)
            || !adb.is_absolute()
            || !adb.is_file()
            || !dex.is_absolute()
            || !dex.is_file()
            || width == 0
            || height == 0
        {
            return Err(InputError::Target);
        }
        #[cfg(windows)]
        if !adb
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            return Err(InputError::Target);
        }
        let mut file = std::fs::File::open(dex)?;
        let mut magic = [0; 4];
        file.read_exact(&mut magic)?;
        if &magic != b"dex\n" || !(112..150_000).contains(&file.metadata()?.len()) {
            return Err(InputError::Target);
        }
        let mut id = [0; 16];
        random(&mut id)?;
        let name = format!("aetherdeck-{:032x}", u128::from_le_bytes(id));
        let mut lease = Lease {
            adb: adb.to_owned(),
            serial: serial.to_owned(),
            path: format!("/data/local/tmp/{name}.dex"),
            pushed: false,
            child: None,
            forward: None,
        };
        if !lease
            .command()
            .arg("push")
            .arg(dex)
            .arg(&lease.path)
            .output()?
            .status
            .success()
        {
            return Err(InputError::Target);
        }
        lease.pushed = true;
        lease.run(&["shell", "chmod", "400", &lease.path])?;
        let (socket, forward) = lease.connect(&name, width, height)?;
        TouchSession::start(Self {
            socket,
            forward,
            _lease: lease,
        })
    }
}

impl Target for Guest {
    fn apply(&mut self, packet: Packet<'_>) -> Result<()> {
        let mut bytes = [0u8; BUFFER];
        let n = self.forward.seal(packet, &mut bytes)?;
        self.socket.write_all(&bytes[..n])?;
        Ok(())
    }
    fn cancel(&mut self) -> Result<()> {
        match self.socket.shutdown(Shutdown::Both) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotConnected => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn never_auto_select_or_contact_remote_devices() {
        for serial in [
            "",
            "emulator-5555",
            "phone-abc",
            "10.0.0.2:5555",
            "127.0.0.1:0",
            "127.0.0.1:+1234",
            "127.0.0.1:15; echo",
            "-d",
            "127.0.0.1:65536",
        ] {
            assert!(!local_serial(serial));
        }
        assert!(local_serial("emulator-5554"));
        assert!(local_serial("127.0.0.1:5555"));
    }
}

#[cfg(test)]
mod vectors {
    use super::*;
    #[test]
    fn guest_record_interoperability() -> Result<()> {
        let packet = [
            0x7d, 0xae, 1, 0x10, 4, 0, 4, 3, 2, 1, 2, 3, 4, 5, 6, 7, 8, 9, 8, 0, 1, 0, 0x22, 0x11,
            0xff, 0xee, 45, 63,
        ];
        let key: [u8; 32] = std::array::from_fn(|n| n as u8);
        let nonce: [u8; 32] = std::array::from_fn(|n| n as u8 + 32);
        let mut mac = Hmac::<Sha256>::new_from_slice(&key).map_err(|_| InputError::Target)?;
        mac.update(&[2]);
        mac.update(&nonce);
        let mut traffic = LockedBytes::new(32)?;
        traffic.copy_from_slice(&mac.finalize().into_bytes());
        let mut tx = Forward {
            key: traffic,
            epoch: 0,
            sequence: 0,
            bytes: 0,
            started: Instant::now(),
        };
        let mut bytes = [0; BUFFER];
        let n = tx.seal(Packet::parse(&packet)?, &mut bytes)?;
        let expected = "003800000000000000000000000004e386c2c318162852309020ab101435cc99de650ba2a8d402b073af08f9695d95357fee5f3641b5eccf4b3f";
        assert_eq!(n * 2, expected.len());
        for (i, b) in bytes[..n].iter().enumerate() {
            assert_eq!(format!("{b:02x}"), &expected[i * 2..i * 2 + 2]);
        }
        tx.bytes = 100_000_000;
        tx.seal(Packet::parse(&packet)?, &mut bytes)?;
        let rotated = "00380000000100000000000000008497599bf908b259558ed6249c9fd6dfd87126fbbc3964af38ba89acd8457bf6e567edf2e309c770fddbb687";
        for (i, b) in bytes[..n].iter().enumerate() {
            assert_eq!(format!("{b:02x}"), &rotated[i * 2..i * 2 + 2]);
        }
        Ok(())
    }
}
