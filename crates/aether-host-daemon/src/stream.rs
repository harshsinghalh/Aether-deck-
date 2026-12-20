use aether_capture_win::{Capabilities, Capture, Mode, Source, qpc_us};
use aether_crypto::LockedBytes;
use aether_host_daemon::{Result, controls::ControlSync, display_code};
use aether_input_win::{ForegroundWindow, Guest, InputError};
use aether_proto::{
    Event, Packet, PacketType, Role, SessionState,
    media::{REFRESH, VideoMode},
};
use aether_transport::{Host, Peer, TransportError, advertise};
use std::{
    io::{self, IsTerminal, Write},
    net::{IpAddr, SocketAddr},
    time::Duration,
};
use tokio::{sync::mpsc, time::timeout};
use windows::Win32::{
    Foundation::{HWND, LPARAM},
    UI::WindowsAndMessaging::{
        EnumWindows, GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    },
};

fn owner(hwnd: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: Win32 validates the handle. A null/invalid HWND leaves pid at zero.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

unsafe extern "system" fn visit(hwnd: HWND, _: LPARAM) -> windows::core::BOOL {
    // SAFETY: EnumWindows supplies a top-level handle. Title storage stays live for the call.
    if unsafe { IsWindowVisible(hwnd) }.as_bool() {
        let mut title = [0; 256];
        // SAFETY: GetWindowTextW uses the supplied slice's bounded length.
        let n = unsafe { GetWindowTextW(hwnd, &mut title) };
        if n > 0 {
            let label = String::from_utf16_lossy(&title[..n as usize]);
            let _ = writeln!(
                io::stdout(),
                "{}  {}  {}",
                hwnd.0 as isize,
                owner(hwnd),
                label.escape_default()
            );
        }
    }
    true.into()
}
pub fn list() -> Result<()> {
    // SAFETY: The synchronous callback needs no borrowed state.
    unsafe { EnumWindows(Some(visit), LPARAM(0)) }?;
    Ok(())
}
use windows::Win32::System::Console::{
    CONSOLE_MODE, ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetStdHandle,
    STD_OUTPUT_HANDLE, SetConsoleMode,
};
struct Clear(CONSOLE_MODE);
impl Clear {
    fn enter() -> Result<Self> {
        let mut mode = CONSOLE_MODE::default();
        // SAFETY: The console owns this standard handle. GetConsoleMode also checks
        // that it is still attached before we set any flags.
        unsafe {
            let output = GetStdHandle(STD_OUTPUT_HANDLE)?;
            GetConsoleMode(output, &mut mode)?;
            SetConsoleMode(output, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING)?;
        }
        Ok(Self(mode))
    }
}
impl Drop for Clear {
    fn drop(&mut self) {
        let _ = write!(io::stdout(), "\x1b[0m\x1b[2J\x1b[H\x1b[?1049l");
        let _ = io::stdout().flush();
        // SAFETY: Restore the saved mode only on our process console, ignoring detach.
        unsafe {
            if let Ok(output) = GetStdHandle(STD_OUTPUT_HANDLE) {
                let _ = SetConsoleMode(output, self.0);
            }
        }
    }
}
async fn pair(ip: IpAddr) -> Result<Peer> {
    if !io::stdout().is_terminal() || !io::stdin().is_terminal() {
        return Err("Use a private interactive terminal for pairing".into());
    }
    let host = Host::bind(SocketAddr::new(ip, 0))?;
    let advertisement = advertise(host.local_addr()?).ok();
    let screen = Clear::enter()?;
    {
        let code = display_code(host.qr())?;
        print!(
            "\x1b[?1049h\x1b[2J\x1b[HScan with AetherDeck on your phone.\n\x1b[97;40m{}\x1b[0m\n",
            *code
        );
        io::stdout().flush()?;
    }
    let pending = tokio::select! {
        event=host.accept()=>event?,
        _=tokio::signal::ctrl_c()=>return Err("pairing cancelled".into()),
    };
    drop(advertisement);
    print!(
        "\x1b[2J\x1b[HHost code  {}\nCompare both displays, then type the phone code to allow video, process audio and touch.\n",
        std::str::from_utf8(&pending.sas())?
    );
    io::stdout().flush()?;
    let mut line = zeroize::Zeroizing::new(String::new());
    io::stdin().read_line(&mut line)?;
    line.make_ascii_uppercase();
    let value: [u8; 6] = line.trim().as_bytes().try_into()?;
    drop(screen);
    Ok(pending.confirm(&value).await?)
}
enum Sample {
    Video(LockedBytes, u64, bool),
    Audio(LockedBytes, u64),
}
fn owned(data: &[u8]) -> Result<LockedBytes> {
    let mut bytes = LockedBytes::new(data.len())?;
    bytes.copy_from_slice(data);
    Ok(bytes)
}
fn produce(
    id: isize,
    pid: u32,
    mode: Mode,
    tx: mpsc::Sender<Sample>,
    mut refresh: mpsc::Receiver<()>,
) -> Result<()> {
    let hwnd = HWND(id as *mut _);
    let mut capture = Capture::open(
        0,
        Source::Window(hwnd),
        mode,
        Capabilities {
            av1: false,
            hevc: false,
            avc: true,
        },
    )?;
    let mut audio = aether_audio_win::ProcessAudio::open(pid)?;
    while !tx.is_closed() {
        if owner(hwnd) != pid {
            return Err("selected window closed or changed owner".into());
        }
        if refresh.try_recv().is_ok() {
            capture.force_keyframe()?
        }
        let mut failure: Result<()> = Ok(());
        let progress = capture.pump(qpc_us()?, |data, pts, key| {
            failure = owned(data).and_then(|unit| {
                tx.try_send(Sample::Video(unit, pts, key))
                    .map_err(|_| "video backpressure".into())
            })
        })?;
        failure?;
        let mut failure: Result<()> = Ok(());
        audio.pump(|data, pts| {
            if failure.is_ok() {
                failure = owned(data).and_then(|unit| {
                    tx.try_send(Sample::Audio(unit, pts))
                        .map_err(|_| "audio backpressure".into())
                })
            }
        })?;
        failure?;
        if progress == aether_capture_win::Progress::Idle {
            std::thread::sleep(Duration::from_micros(400))
        }
    }
    Ok(())
}
pub async fn run(args: &[String]) -> Result<()> {
    use windows::Win32::UI::HiDpi::*;
    // SAFETY: Change only this fresh host process before querying Windows
    // geometry or starting capture. Respect an existing per-monitor manifest.
    unsafe {
        if GetAwarenessFromDpiAwarenessContext(GetThreadDpiAwarenessContext())
            != DPI_AWARENESS_PER_MONITOR_AWARE
        {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
        }
    }
    let (args, package) = match args {
        [base @ .., flag, p] if flag == "--profile" => (base, Some(p.as_str())),
        _ => (args, None),
    };
    let mut controls = ControlSync::new(package)?;
    if !matches!(args.len(), 6 | 9) {
        return Err("Use --help for stream arguments".into());
    }
    let id: isize = args[1].parse()?;
    let pid: u32 = args[2].parse()?;
    let mode = VideoMode {
        width: args[3].parse()?,
        height: args[4].parse()?,
        rate: args[5].parse()?,
        codec: 1,
    };
    let settings = Mode {
        width: mode.width.into(),
        height: mode.height.into(),
        hz: mode.rate.into(),
        bitrate: 18_000_000,
    };
    if !settings.supported()
        || ![60, 90, 120, 144].contains(&mode.rate)
        || pid == 0
        || id == 0
        || owner(HWND(id as *mut _)) != pid
    {
        return Err("invalid target or mode".into());
    }
    if let Some(name) = package {
        println!("PC game controls for {name}. Saved layout revisions will sync to this player.");
    }
    let mut peer = pair(args[0].parse()?).await?;
    println!("Bring the selected game to the foreground. Press Ctrl+C here to stop.");
    if args.len() == 6 {
        timeout(Duration::from_secs(15), async {
            loop {
                // SAFETY: Reads a borrowed handle only, no dereference or ownership transfer.
                if unsafe { GetForegroundWindow() }.0 as isize == id {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
        })
        .await?;
    }
    if owner(HWND(id as *mut _)) != pid {
        return Err("target changed".into());
    }
    if let Some(name) = package
        && args.len() == 9
        && aether_emulator_bridge::foreground_package(args[6].as_ref(), &args[7])? != name
    {
        return Err("Selected profile does not match the foreground emulator app".into());
    }
    let mut input = if args.len() == 9 {
        let (guest_w, guest_h) = aether_emulator_bridge::display_size(args[6].as_ref(), &args[7])?;
        let ratio = (guest_w as f64 * mode.height as f64) / (guest_h as f64 * mode.width as f64);
        if !(0.98..=1.02).contains(&ratio) {
            return Err("Capture and Android aspect ratios differ. Use the fullscreen game window without sidebars or switch to PC touch.".into());
        }
        Guest::connect(
            args[6].as_ref(),
            &args[7],
            args[8].as_ref(),
            guest_w,
            guest_h,
        )?
    } else {
        ForegroundWindow::connect(id, pid)?
    };
    if let Some(name) = package
        && let Some(profile) = aether_emulator_bridge::profiles::load(name)?
    {
        timeout(Duration::from_secs(4), controls.send(&mut peer, &profile)).await??;
    }
    let mut sender =
        timeout(Duration::from_secs(15), controls.configure(&mut peer, mode)).await??;
    let mut updates = controls.changes();
    let mut state = SessionState::default();
    for event in [Event::Begin, Event::KeysConfirmed, Event::Start] {
        state.transition(event)?;
    }
    let (tx, mut rx) = mpsc::channel(16);
    let (refresh, requests) = mpsc::channel(1);
    let mut worker = tokio::task::spawn_blocking(move || produce(id, pid, settings, tx, requests));
    let stop = tokio::signal::ctrl_c();
    tokio::pin!(stop);
    loop {
        tokio::select! {
            _=&mut stop=>break,
            status=&mut worker=>return status?,
            changed=updates.changed(),if package.is_some() && !controls.pending()=>{
                changed?;
                let current=updates.borrow_and_update().clone();
                if let Some(profile)=current{
                    timeout(Duration::from_secs(4),controls.send(&mut peer,&profile)).await??;
                }
            }
            Some(sample)=rx.recv()=>match sample{
                Sample::Audio(a,t)=>sender.audio(&mut peer,t,&a).await?,
                Sample::Video(v,t,k)=>sender.video(&mut peer,t,&v,k).await?,
            },
            record=peer.recv_next()=>{
                let bytes=match record{
                    Err(TransportError::Protocol(aether_proto::Error::Stale))=>continue,
                    other=>other?,
                };
                let packet=Packet::parse(&bytes)?;
                match packet.kind(){
                    PacketType::MultiTouch=>match input.submit(&state,Role::Player,&bytes,packet.reliable()){
                        Err(InputError::Wire(_)) if !packet.reliable()=>continue,
                        result=>result?,
                    },
                    PacketType::Control if packet.payload()==[REFRESH]=>{let _=refresh.try_send(());}
                    PacketType::Control=>{
                        let revision=controls.acknowledge(packet)?;
                        println!("Handheld applied PC controls, revision {revision}.");
                    }
                    _=>return Err("unexpected player packet".into())
                }
            }
        }
    }
    drop(rx);
    input.disconnect()?;
    peer.close();
    worker.await?
}
