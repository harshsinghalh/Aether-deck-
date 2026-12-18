use aether_proto::{timing::*, *};
use proptest::prelude::*;

fn contact(id: u8, action: u8) -> TouchContactWire {
    TouchContactWire {
        pointer_id: id,
        action,
        x_norm: 0x1122,
        y_norm: 0xeeff,
        pressure: 45,
        touch_major: 63,
    }
}
#[test]
fn v1_golden_at_odd_address() -> Result<(), Error> {
    let mut buf = [0u8; 29];
    let bytes = &mut buf[1..];
    let h = PacketHeader::new(
        PacketType::MultiTouch,
        RELIABLE,
        0x01020304,
        0x0908070605040302,
        8,
    )?;
    h.write(bytes)?
        .copy_from_slice(TouchFrame::new(&[contact(1, DOWN)])?.bytes());
    assert_eq!(
        &*bytes,
        &[
            0x7d, 0xae, 1, 0x10, 4, 0, 4, 3, 2, 1, 2, 3, 4, 5, 6, 7, 8, 9, 8, 0, 1, 0, 0x22, 0x11,
            0xff, 0xee, 45, 63
        ]
    );
    let parsed = Packet::parse(bytes)?;
    assert_eq!(parsed.header(), &h);
    assert_eq!(parsed.touches()?.contacts(), &[contact(1, DOWN)]);
    assert_eq!(
        parsed.header() as *const PacketHeader as *const u8,
        bytes.as_ptr()
    );
    assert_eq!(parsed.payload().as_ptr(), bytes[20..].as_ptr());
    for n in 0..bytes.len() {
        assert!(Packet::parse(&bytes[..n]).is_err())
    }
    for (i, b) in [
        (0, 0),
        (2, 2),
        (3, 0),
        (4, 0),
        (5, 1),
        (18, 0),
        (20, 10),
        (21, 4),
    ] {
        let orig = bytes[i];
        bytes[i] = b;
        assert!(Packet::parse(bytes).is_err());
        bytes[i] = orig;
    }
    Ok(())
}
#[test]
fn transitions_are_transactional() -> Result<(), Error> {
    let mut state = TouchState::default();
    let all: [_; 10] = std::array::from_fn(|i| contact(i as u8, DOWN));
    state.apply(TouchFrame::new(&all)?, 99)?;
    assert_eq!(state.active_mask(), 1023);
    assert_eq!(
        state.apply(TouchFrame::new(&[contact(9, UP), contact(2, DOWN)])?, 100),
        Err(Error::Transition)
    );
    assert_eq!(state.active_mask(), 1023);
    assert_eq!(state.expire(150099), 0);
    assert_eq!(state.expire(150100), 1023);
    assert_eq!(state.disconnect(), 0);
    assert!(
        state
            .apply(TouchFrame::new(&[contact(9, MOVE)])?, 150101)
            .is_err()
    );
    state.apply(TouchFrame::new(&all)?, 150102)?;
    state.apply(TouchFrame::new(&[contact(4, CANCEL)])?, 150103)?;
    assert_eq!(state.active_mask(), 0);
    assert!(TouchFrame::new(&[contact(0, CANCEL), contact(1, MOVE)]).is_err());
    assert!(TouchFrame::parse(&[]).is_err());
    Ok(())
}
#[test]
fn role_and_channel_matrix() -> Result<(), Error> {
    let mut state = SessionState::default();
    assert!(state.transition(Event::Start).is_err());
    state.transition(Event::Begin)?;
    state.transition(Event::KeysConfirmed)?;
    state.transition(Event::Start)?;
    let mut buf = [0u8; 28];
    for (kind, flags) in [
        (PacketType::MultiTouch, RELIABLE),
        (PacketType::Gamepad, 0),
        (PacketType::Gyro, 0),
        (PacketType::VideoSlice, 8),
        (PacketType::VideoFec, 8),
        (PacketType::AudioOpus, 0),
        (PacketType::Control, 4),
        (PacketType::SyncPing, 0),
        (PacketType::SyncPong, 0),
    ] {
        PacketHeader::new(kind, flags, 0, 0, 8)?
            .write(&mut buf)?
            .copy_from_slice(TouchFrame::new(&[contact(3, DOWN)])?.bytes());
        let p = Packet::parse(&buf)?;
        assert_eq!(
            state.receive(Role::SpectatorReadOnly, p, p.reliable()),
            Err(Error::Forbidden)
        );
        assert_eq!(
            state.receive(Role::Player, p, p.reliable()).is_ok(),
            !kind.media()
        );
        assert_eq!(
            state.receive(Role::Host, p, p.reliable()).is_ok(),
            !kind.input()
        );
        assert_eq!(state.can_fan_out(p), flags == 8);
        assert!(state.receive(Role::Host, p, !p.reliable()).is_err());
    }
    state.transition(Event::Pause)?;
    state.transition(Event::Close)?;
    assert!(state.transition(Event::Begin).is_err());
    Ok(())
}
#[test]
fn serial_wrap_and_clock_bounds() -> Result<(), Error> {
    let mut s = Sequence::default();
    s.advance(u32::MAX)?;
    s.advance(0)?;
    for n in [0, 1 << 31, u32::MAX] {
        assert_eq!(s.advance(n), Err(Error::Stale))
    }
    s.advance(1)?;
    let mut c = Clock::default();
    assert!(ClockSample::new(12, 14, 19, 13).is_none());
    assert!(ClockSample::new(0, u64::MAX, u64::MAX, 0).is_none());
    c.push(ClockSample::new(3, 109, 110, 16).ok_or(Error::Length)?);
    c.push(ClockSample::new(0, 5, 6, 55).ok_or(Error::Length)?);
    assert_eq!(c.local_pts(300), Some(200));
    assert_eq!(c.local_pts(30), None);
    for _ in 0..16 {
        c.push(ClockSample {
            rtt_us: 23,
            offset_us: -40,
        })
    }
    assert_eq!(c.local_pts(300), Some(340));
    Ok(())
}
proptest! {
    #[test]
    fn exact_framing(data in prop::collection::vec(any::<u8>(),0..=1181),ts in any::<u64>(),seq in any::<u32>()){
        let mut buf=[0;MAX_PACKET+1];
        let head=PacketHeader::new(PacketType::VideoSlice,3,seq,ts,data.len());
        if data.len()>MAX_PAYLOAD {prop_assert_eq!(head,Err(Error::Length));return Ok(())}
        let h=head?;
        h.write(&mut buf)?.copy_from_slice(&data);
        let n=HEADER_LEN+data.len();
        let p=Packet::parse(&buf[..n])?;
        prop_assert_eq!(*p.header(),h);
        prop_assert_eq!(p.payload(),data.as_slice());
        prop_assert!(Packet::parse(&buf[..n+1]).is_err());
    }
    #[test]
    fn arbitrary_contacts(raw in prop::collection::vec(any::<u8>(),0..=90)){
        if let Ok(frame)=TouchFrame::parse(&raw) {
            prop_assert_eq!(frame.bytes(),raw.as_slice());
            prop_assert!((1..=10).contains(&frame.contacts().len()));
            let mut seen=[false;10];
            for c in frame.contacts(){
                prop_assert!(c.action<=3);
                prop_assert!(!std::mem::replace(&mut seen[c.pointer_id as usize],true));
            }
        }
    }
    #[test]
    fn duplicate_id_rejected(id in 0u8..10,a in 0u8..3,b in 0u8..3){
        prop_assert!(TouchFrame::new(&[contact(id,a),contact(id,b)]).is_err());
    }
    #[test]
    fn serial_order(prev in any::<u32>(),next in any::<u32>()){
        let mut s=Sequence::default();s.advance(prev)?;
        prop_assert_eq!(s.advance(next).is_ok(),(next.wrapping_sub(prev) as i32)>0);
    }
}
