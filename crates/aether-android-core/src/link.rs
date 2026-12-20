//! Process-local player lifecycle. One owner thread runs QUIC and feeds the NDK queues.
//! No Java handles cross the thread boundary.
mod profile;
use crate::{AetherVideoMeta, Error, MAX_TOUCH_PACKET, OpusDecoder, Session};
use aether_crypto::{
    LockedBytes,
    pairing::{QR_LEN, destination},
};
use aether_proto::{
    media::{LIMIT, READY_FEC, REFRESH, VideoMode},
    *,
};
use aether_transport::{Peer, TransportError};
use jni_sys::{JNIEnv, jclass, jint, jlong, jobject};
use std::{
    net::{SocketAddr, UdpSocket},
    sync::atomic::{AtomicBool, AtomicI64, Ordering::SeqCst},
    time::{Duration, Instant},
};
use tokio::time::{MissedTickBehavior, interval, timeout};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

static RUNNING: AtomicBool = AtomicBool::new(false);
static CANCELLED: AtomicBool = AtomicBool::new(false);
static CONFIRMED: AtomicBool = AtomicBool::new(false);
static PLAY: AtomicBool = AtomicBool::new(false);
static STAGE: AtomicI64 = AtomicI64::new(0);
static SAS: AtomicI64 = AtomicI64::new(0);
static MODE: AtomicI64 = AtomicI64::new(0);
static RTT: AtomicI64 = AtomicI64::new(0);
static FPS: AtomicI64 = AtomicI64::new(0);
static BPS: AtomicI64 = AtomicI64::new(0);

/// # Safety
/// Called by NativeLink with a live, direct 102-byte ByteBuffer. The caller
/// must not alter the buffer until this synchronous copy has completed.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_dev_aetherdeck_NativeLink_begin(
    env: *mut JNIEnv,
    _: jclass,
    buffer: jobject,
) -> jint {
    if env.is_null() || buffer.is_null() {
        return -1;
    }
    // SAFETY: JNI owns this thread's table for the full native call.
    let Some(table) = (unsafe { (*env).as_ref() }) else {
        return -1;
    };
    let (Some(capacity), Some(address)) =
        (table.GetDirectBufferCapacity, table.GetDirectBufferAddress)
    else {
        return -1;
    };
    // SAFETY: Java declares buffer as a ByteBuffer and holds the local reference.
    if unsafe { capacity(env, buffer) } != QR_LEN as i64 {
        return -1;
    }
    // SAFETY: We check for a null direct address and retain no pointer.
    let p = unsafe { address(env, buffer) }.cast::<u8>();
    if p.is_null() {
        return -1;
    }
    let Ok(mut qr) = LockedBytes::new(QR_LEN) else {
        return -2;
    };
    // SAFETY: Direct buffer capacity and non-null base were checked above.
    qr.copy_from_slice(unsafe { std::slice::from_raw_parts(p, QR_LEN) });
    if destination(&qr).is_err() {
        return -1;
    }
    if RUNNING.swap(true, SeqCst) {
        return -3;
    }
    CANCELLED.store(false, SeqCst);
    CONFIRMED.store(false, SeqCst);
    PLAY.store(false, SeqCst);
    for a in [&SAS, &MODE, &RTT, &FPS, &BPS] {
        a.store(0, SeqCst)
    }
    STAGE.store(1, SeqCst);
    if std::thread::Builder::new()
        .name("Aether network".into())
        .spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { Box::new(e) })
                .and_then(|rt| {
                    rt.block_on(async {
                        tokio::select! {
                            r=player(qr)=>r,
                            ()=wait(&CANCELLED)=>Ok(())
                        }
                    })
                });
            SAS.store(0, SeqCst);
            MODE.store(0, SeqCst);
            STAGE.store(
                if result.is_err() {
                    -STAGE.load(SeqCst).max(1)
                } else {
                    0
                },
                SeqCst,
            );
            RUNNING.store(false, SeqCst);
        })
        .is_err()
    {
        RUNNING.store(false, SeqCst);
        STAGE.store(-1, SeqCst);
        return -2;
    }
    0
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aetherdeck_NativeLink_read(
    _: *mut JNIEnv,
    _: jclass,
    field: jint,
) -> jlong {
    match field {
        0 => &STAGE,
        1 => &SAS,
        2 => &MODE,
        3 => &RTT,
        4 => &FPS,
        5 => &BPS,
        6 => &profile::REVISION,
        _ => return -1,
    }
    .load(SeqCst)
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aetherdeck_NativeLink_signal(
    _: *mut JNIEnv,
    _: jclass,
    action: jint,
) {
    match action {
        1 if STAGE.load(SeqCst) == 2 => CONFIRMED.store(true, SeqCst),
        2 if STAGE.load(SeqCst) == 4 => PLAY.store(true, SeqCst),
        0 => CANCELLED.store(true, SeqCst),
        _ => {}
    }
}
async fn wait(value: &AtomicBool) {
    while !value.load(SeqCst) {
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

async fn player(qr: LockedBytes) -> Result<()> {
    let (addr, _) = destination(&qr)?;
    let socket = UdpSocket::bind(if addr.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    })?;
    // UDP connect selects a local route. No application data is sent.
    socket.connect(addr)?;
    let bind = SocketAddr::new(socket.local_addr()?.ip(), 0);
    drop(socket);
    let pending = timeout(
        Duration::from_secs(30),
        aether_transport::connect(bind, &qr),
    )
    .await??;
    drop(qr);
    let sas = pending.sas();
    let shown = i64::from_str_radix(std::str::from_utf8(&sas)?, 16)?;
    SAS.store(shown, SeqCst);
    STAGE.store(2, SeqCst);
    // The player must explicitly compare both displays. The host independently
    // enters the value displayed on the handset before accepting.
    timeout(Duration::from_secs(75), wait(&CONFIRMED)).await?;
    STAGE.store(3, SeqCst);
    let mut peer = timeout(Duration::from_secs(75), pending.confirm(&sas)).await??;
    SAS.store(0, SeqCst);
    let _profiles = profile::Lifetime;
    let mut config = timeout(Duration::from_secs(15), peer.recv_reliable()).await??;
    let first = Packet::parse(&config)?;
    if first.payload().first() == Some(&aether_proto::profile::PROFILE) {
        profile::receive(first)?;
        config = timeout(Duration::from_secs(5), peer.recv_reliable()).await??;
    }
    let mode = VideoMode::parse(Packet::parse(&config)?)?;
    let session = Session::open(LIMIT)?;
    MODE.store(i64::from_le_bytes(mode.bytes()), SeqCst);
    STAGE.store(4, SeqCst);
    timeout(Duration::from_secs(12), wait(&PLAY)).await?;
    STAGE.store(5, SeqCst);
    stream(&mut peer, &session, mode).await
}
async fn control(peer: &mut Peer, op: u8, sequence: u32) -> Result<()> {
    let mut buf = [0u8; HEADER_LEN + 1];
    PacketHeader::new(PacketType::Control, RELIABLE, sequence, 0, 1)?.write(&mut buf)?[0] = op;
    peer.send_reliable(&buf).await?;
    Ok(())
}
async fn stream(peer: &mut Peer, session: &Session, mode: VideoMode) -> Result<()> {
    let mut decoder = OpusDecoder::new()?;
    let mut assembly = aether_transport::fec::VideoReceiver::default();
    let mut unit = LockedBytes::new(LIMIT)?;
    let mut input = [0u8; MAX_TOUCH_PACKET];
    let mut audio = Sequence::default();
    let mut tick = interval(Duration::from_millis(1));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut window = Instant::now();
    let (mut frames, mut bytes) = (0i64, 0i64);
    let mut last_refresh = Instant::now();
    let mut request = 1u32;
    let mut last_pts = None;
    let mut complete = true;
    let mut acknowledged = 0;
    control(peer, READY_FEC, request).await?;
    loop {
        tokio::select! {
            _=tick.tick()=>{
                let applied=profile::applied();
                if applied>acknowledged{
                    request=request.wrapping_add(1);
                    let mut ack=[0;HEADER_LEN+5];
                    let body=PacketHeader::new(PacketType::Control,RELIABLE,request,0,5)?.write(&mut ack)?;
                    body[0]=aether_proto::profile::APPLIED;
                    body[1..].copy_from_slice(&applied.to_le_bytes());
                    peer.send_reliable(&ack).await?;
                    acknowledged=applied;
                }
                for _ in 0..32 {
                    let n=session.pop_touch(&mut input)?;
                    if n==0{break}
                    let packet=&input[..n];
                    if Packet::parse(packet)?.reliable(){peer.send_reliable(packet).await?}
                    else{peer.send_datagram(packet).await?}
                }
                let elapsed=window.elapsed().as_millis() as i64;
                if elapsed>=1000{
                    RTT.store(peer.rtt().as_millis() as i64,SeqCst);
                    FPS.store(frames*1000/elapsed,SeqCst);
                    BPS.store(bytes*8000/elapsed,SeqCst);
                    window=Instant::now();frames=0;bytes=0;
                }
            }
            result=peer.recv_next()=>{
                let buf=match result{
                    Err(TransportError::Protocol(aether_proto::Error::Stale))=>continue,
                    other=>other?,
                };
                let p=Packet::parse(&buf)?;
                let h=*p.header();
                bytes+=buf.len() as i64;
                match p.kind(){
                    PacketType::Control if p.payload().first()==Some(&aether_proto::profile::PROFILE)=>{
                        profile::receive(p)?;
                    }
                    PacketType::AudioOpus if audio.advance(h.sequence).is_ok()=>{
                        if let Err(e)=decoder.decode(session,h.timestamp_us,p.payload()) && !matches!(e,Error::Full){return Err(e.into())}
                    }
                    PacketType::VideoSlice | PacketType::VideoFec=>{
                        if last_pts.is_none_or(|pts|h.timestamp_us>pts) {
                            if !complete && last_refresh.elapsed()>=Duration::from_millis(250){
                                request=request.wrapping_add(1);control(peer,REFRESH,request).await?;last_refresh=Instant::now();
                            }
                            complete=false;last_pts=Some(h.timestamp_us);
                        }
                        if let Some(frame)=assembly.push(&buf,&mut unit)?{
                            let meta=AetherVideoMeta{timestamp_us:frame.pts,sequence:frame.sequence,codec:mode.codec,
                                flags:(if frame.key {KEY_FRAME} else {0})|END_OF_FRAME,reserved:0};
                            match session.submit_video(meta,&unit[..frame.size]){
                                Ok(())=>{frames+=1;complete=true;}
                                Err(Error::Full)=>{}
                                Err(e)=>return Err(e.into()),
                            }
                        }
                    }
                    _=>{}
                }
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
