//! Raw Opus packets to the locked producer queue. libopus owns no allocation:
//! its state is initialized in place and freed by the underlying mapping.
use crate::{Error, MAX_AUDIO_FRAMES, Session};
use aether_crypto::LockedBytes;
use libloading::Library;
use std::ffi::c_void;
use zeroize::Zeroize;

type Size = unsafe extern "C" fn(i32) -> i32;
type Init = unsafe extern "C" fn(*mut c_void, i32, i32) -> i32;
type Samples = unsafe extern "C" fn(*const u8, i32, i32) -> i32;
type Decode = unsafe extern "C" fn(*mut c_void, *const u8, i32, *mut i16, i32, i32) -> i32;

pub struct OpusDecoder {
    state: LockedBytes,
    pcm: LockedBytes,
    decode: Decode,
    samples: Samples,
    _library: Library,
}
impl OpusDecoder {
    pub fn new() -> Result<Self, Error> {
        #[cfg(target_os = "android")]
        let name = "libaether_opus.so";
        #[cfg(target_os = "linux")]
        let name = "libopus.so.0";
        #[cfg(windows)]
        let name = std::env::current_exe()?.with_file_name("opus.dll");
        #[cfg(not(any(target_os = "linux", target_os = "android", windows)))]
        let name = "libopus.dylib";
        // SAFETY: Only the package's trusted decoder or the development
        // machine's trusted system libopus is loaded. No peer-selected path.
        let library = unsafe { Library::new(name) }.map_err(|_| Error::CodecUnavailable)?;
        // SAFETY: Signatures match opus.h. Copied function pointers never
        // outlive the library, which remains owned by this decoder.
        let (size, init, samples, decode) = unsafe {
            (
                *library
                    .get::<Size>(c"opus_decoder_get_size")
                    .map_err(|_| Error::CodecUnavailable)?,
                *library
                    .get::<Init>(c"opus_decoder_init")
                    .map_err(|_| Error::CodecUnavailable)?,
                *library
                    .get::<Samples>(c"opus_packet_get_nb_samples")
                    .map_err(|_| Error::CodecUnavailable)?,
                *library
                    .get::<Decode>(c"opus_decode")
                    .map_err(|_| Error::CodecUnavailable)?,
            )
        };
        // SAFETY: Two is a valid libopus channel count.
        let len = unsafe { size(2) };
        if !(1..=1_048_576).contains(&len) {
            return Err(Error::CodecUnavailable);
        }
        let mut state = LockedBytes::new(len as usize)?;
        // SAFETY: A page-aligned, exclusive region sized by the same library
        // for stereo decoding. No opus_decoder_destroy on caller-owned state.
        if unsafe { init(state.as_mut_ptr().cast(), 48_000, 2) } != 0 {
            return Err(Error::CodecUnavailable);
        }
        Ok(Self {
            state,
            pcm: LockedBytes::new(MAX_AUDIO_FRAMES * 4)?,
            decode,
            samples,
            _library: library,
        })
    }

    /// Decode one authenticated, in-order frame. The jitter stage must not
    /// retry a packet if backpressure prevents its decoded PCM being enqueued.
    pub fn decode(
        &mut self,
        session: &Session,
        timestamp_us: u64,
        packet: &[u8],
    ) -> Result<(), Error> {
        if packet.is_empty() || packet.len() > aether_proto::MAX_PAYLOAD {
            return Err(Error::Invalid);
        }
        // SAFETY: This read-only packet slice is nonempty and its length fits i32.
        let frames = unsafe { (self.samples)(packet.as_ptr(), packet.len() as i32, 48_000) };
        if !matches!(frames, 120 | 240) {
            return Err(Error::Invalid);
        }
        // SAFETY: The state is initialized for two channels, PCM has space
        // for 240 stereo frames and neither mapping aliases the input.
        let n = unsafe {
            (self.decode)(
                self.state.as_mut_ptr().cast(),
                packet.as_ptr(),
                packet.len() as i32,
                self.pcm.as_mut_ptr().cast(),
                frames,
                0,
            )
        };
        let result = if n == frames {
            let samples =
                bytemuck::try_cast_slice(&self.pcm[..n as usize * 4]).map_err(|_| Error::Invalid);
            samples.and_then(|pcm| session.submit_audio(timestamp_us, pcm))
        } else {
            Err(Error::Invalid)
        };
        self.pcm.zeroize();
        result
    }
}
