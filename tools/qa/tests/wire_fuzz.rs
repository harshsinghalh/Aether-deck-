//! Deliberately independent byte parser for differential fuzzing of protocol v1.
//! This lives in the test binary only. No generated frame is sent to a device.
use aether_proto::{Event, Packet, Role, SessionState, TouchState};
use proptest::prelude::*;
use std::collections::BTreeSet;

fn valid_touch(bytes: &[u8], reliable: bool) -> bool {
    if !(8..=80).contains(&bytes.len()) || !bytes.len().is_multiple_of(8) {
        return false;
    }
    let mut ids = BTreeSet::new();
    let mut transition = false;
    for c in bytes.chunks_exact(8) {
        if c[0] > 9 || !ids.insert(c[0]) {
            return false;
        }
        match c[1] {
            1 => continue,
            0 | 2 => transition = true,
            3 if bytes.len() == 8 => transition = true,
            _ => return false,
        }
    }
    transition == reliable
}

fn valid(bytes: &[u8]) -> bool {
    if !(20..=1200).contains(&bytes.len()) || !bytes.starts_with(&[125, 174, 1]) {
        return false;
    }
    if usize::from(u16::from_le_bytes([bytes[18], bytes[19]])) != bytes.len() - 20 {
        return false;
    }
    let flags = u16::from_le_bytes([bytes[4], bytes[5]]);
    match bytes[3] {
        1 | 2 => matches!(flags,0..=3|8..=11),
        3 => matches!(flags, 0 | 8),
        16 => matches!(flags, 0 | 4) && valid_touch(&bytes[20..], flags == 4),
        17 => matches!(flags, 0 | 4),
        18 | 32 | 33 => flags == 0,
        48 => flags == 4,
        _ => false,
    }
}

fn exercise(bytes: &[u8]) {
    let parsed = Packet::parse(bytes);
    assert_eq!(valid(bytes), parsed.is_ok());
    if let Ok(packet) = parsed {
        let mut output = [0; 1200];
        let written = packet.header().write(&mut output);
        assert!(written.is_ok());
        if let Ok(payload) = written {
            payload.copy_from_slice(packet.payload());
            assert_eq!(bytes, &output[..bytes.len()]);
        }
        let mut session = SessionState::default();
        for event in [Event::Begin, Event::KeysConfirmed, Event::Start] {
            assert!(session.transition(event).is_ok());
            for stream in [false, true] {
                assert!(
                    session
                        .receive(Role::SpectatorReadOnly, packet, stream)
                        .is_err()
                );
            }
        }
        assert_eq!(
            session.can_fan_out(packet),
            bytes[3] <= 3 && bytes[4] & 8 != 0
        );
        if let Ok(frame) = packet.touches() {
            assert_eq!(frame.bytes(), packet.payload());
            let mut state = TouchState::default();
            if state.apply(frame, 100).is_err() {
                assert_eq!(state.active_mask(), 0)
            }
            let before = state.active_mask();
            assert_eq!(state.expire(150_101), before);
            assert_eq!(state.active_mask(), 0);
        }
    }
}

#[test]
fn every_single_byte_substitution_on_ten_finger_down() {
    let mut frame = [0; 100];
    frame[..5].copy_from_slice(&[125, 174, 1, 16, 4]);
    frame[18] = 80;
    for (id, contact) in frame[20..].chunks_exact_mut(8).enumerate() {
        contact[0] = id as u8;
    }
    assert!(valid(&frame));
    for i in 0..frame.len() {
        let previous = frame[i];
        for candidate in 0..=u8::MAX {
            frame[i] = candidate;
            exercise(&frame);
        }
        frame[i] = previous;
    }
}

proptest! {
    #[test]
    fn arbitrary_and_structured_bytes(
        mut bytes in prop::collection::vec(any::<u8>(),0..=1210),
        kind in prop::sample::select(vec![1u8,2,3,16,17,18,32,33,48,255]),
        flags in 0u8..16,
        mutations in prop::collection::vec((0usize..1210,any::<u8>()),0..12)
    ){
        exercise(&bytes);
        if bytes.len()>=20{
            bytes[..6].copy_from_slice(&[125,174,1,kind,flags,0]);
            let n=(bytes.len()-20) as u16;
            bytes[18..20].copy_from_slice(&n.to_le_bytes());
            exercise(&bytes);
            for (idx,delta) in mutations {
                let pos=idx % bytes.len();
                bytes[pos]^=delta;
                exercise(&bytes);
            }
        }
    }

    #[test]
    fn touch_state_matches_set_model(
        ops in prop::collection::vec((0_u8..10,0_u8..4,0_u64..180_000),1..100)
    ){
        let mut reference=BTreeSet::new();
        let mut state=TouchState::default();
        let mut time=0_u64;
        let mut last=0_u64;
        for (id,action,step) in ops{
            time+=step;
            if time-last>150_000 {reference.clear()}
            state.expire(time);
            let c=[id,action,0,0,0,0,255,9];
            let frame=aether_proto::TouchFrame::parse(&c)?;
            let allowed=match action {
                0=>reference.insert(id),
                1=>reference.contains(&id),
                2=>reference.remove(&id),
                _=>{reference.clear(); true}
            };
            if allowed {last=time;}
            prop_assert_eq!(state.apply(frame,time).is_ok(),allowed);
            let mask=reference.iter().fold(0u16,|a,i|a|(1<<i));
            prop_assert_eq!(state.active_mask(),mask);
        }
    }
}
