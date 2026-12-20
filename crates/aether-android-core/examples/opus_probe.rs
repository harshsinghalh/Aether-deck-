#![forbid(unsafe_op_in_unsafe_fn)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Run on Linux with the distribution libopus. These short SILK/CELT packet
//! probes test the real decoder and callback without writing media to disk.
use aether_android_core::{Error, OpusDecoder, Session, aether_pull_audio_pcm};
fn main() -> Result<(), Error> {
    let s = Session::open(4096)?;
    let mut d = OpusDecoder::new()?;
    // CELT full-band stereo silence. Only 2.5 and 5 ms packets are valid.
    d.decode(&s, 0, &[0xe4, 0xff, 0xfe])?;
    d.decode(&s, 2500, &[0xec, 0xff, 0xfe])?;
    assert!(d.decode(&s, 7500, &[0xfc, 0xff, 0xfe]).is_err());
    let mut out = [1i16; 960];
    // SAFETY: The callback receives 480 writable stereo frames.
    assert_eq!(unsafe { aether_pull_audio_pcm(out.as_mut_ptr(), 480) }, 360);
    assert_eq!(&out[720..], &[0; 240]);
    println!("Decoded 360 stereo frames in 2.5 and 5 ms packets.");
    Ok(())
}
