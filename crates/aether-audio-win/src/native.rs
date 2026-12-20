use super::{AudioEncoder, AudioError, RATE};
use std::{marker::PhantomData, mem::ManuallyDrop, ptr, rc::Rc, sync::mpsc, time::Duration};
use windows::{
    Win32::{
        Foundation::*,
        Media::Audio::*,
        System::{
            Com::{StructuredStorage::*, *},
            Variant::VT_BLOB,
        },
    },
    core::{Interface, Ref, implement},
};

struct Apartment(PhantomData<Rc<()>>);
impl Apartment {
    fn new() -> Result<Self, AudioError> {
        // SAFETY: The non-Send owner balances the MTA initialization on this thread.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? }
        Ok(Self(PhantomData))
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: Initialized exactly once, and all COM fields were already dropped.
        unsafe { CoUninitialize() }
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Completed(mpsc::SyncSender<()>);
impl IActivateAudioInterfaceCompletionHandler_Impl for Completed_Impl {
    fn ActivateCompleted(
        &self,
        _: Ref<IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        let _ = self.0.try_send(());
        Ok(())
    }
}

fn activate(pid: u32) -> Result<IAudioClient, AudioError> {
    if pid == 0 {
        return Err(AudioError::Invalid);
    }
    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    // The VARIANT borrows stack storage only for activation. Never let PropVariantClear
    // attempt to free this stack-allocated BLOB.
    let blob = ManuallyDrop::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                Anonymous: PROPVARIANT_0_0_0 {
                    blob: BLOB {
                        cbSize: size_of_val(&params) as u32,
                        pBlobData: ptr::from_mut(&mut params).cast(),
                    },
                },
                ..Default::default()
            }),
        },
    });
    let (tx, rx) = mpsc::sync_channel(1);
    let handler: IActivateAudioInterfaceCompletionHandler = Completed(tx).into();
    // SAFETY: The function captures an input PROPVARIANT before returning, and COM
    // retains the agile completion handler. All activation results remain on this MTA.
    unsafe {
        let operation = ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*blob),
            &handler,
        )?;
        rx.recv_timeout(Duration::from_secs(5))
            .map_err(|_| AudioError::Timeout)?;
        let mut status = E_FAIL;
        let mut activated = None;
        operation.GetActivateResult(&mut status, &mut activated)?;
        status.ok()?;
        Ok(activated.ok_or(AudioError::Invalid)?.cast()?)
    }
}

pub struct ProcessAudio {
    capture: IAudioCaptureClient,
    client: IAudioClient,
    encoder: AudioEncoder,
    gap: bool,
    _apartment: Apartment,
}
impl ProcessAudio {
    /// Only the authorized process and its children are audible. Unsupported Windows
    /// versions fail activation, with no system-mix or microphone fallback.
    pub fn open(pid: u32) -> Result<Self, AudioError> {
        let apartment = Apartment::new()?;
        let encoder = AudioEncoder::new()?;
        let client = activate(pid)?;
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 2,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * 4,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        // SAFETY: The WAVEFORMATEX describes the complete packed stereo PCM format.
        // Client, service and all buffer calls are confined to the initializing thread.
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                0,
                0,
                &format,
                None,
            )?;
            let capture = client.GetService()?;
            client.Start()?;
            Ok(Self {
                capture,
                client,
                encoder,
                gap: true,
                _apartment: apartment,
            })
        }
    }

    /// Read one available WASAPI packet. Emits 5 ms Opus units with QPC microsecond stamps.
    pub fn pump(&mut self, on_packet: impl FnMut(&[u8], u64)) -> Result<usize, AudioError> {
        // SAFETY: A successful GetBuffer borrows frames of the negotiated format. The guard
        // releases them before another acquisition, even if the callback unwinds.
        unsafe {
            if self.capture.GetNextPacketSize()? == 0 {
                return Ok(0);
            }
            let mut data = ptr::null_mut();
            let mut flags = 0;
            let mut frames = 0;
            let mut pts = 0;
            self.capture
                .GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut pts))?;
            if frames == 0 {
                return Ok(0);
            }
            let release = Packet {
                capture: &self.capture,
                frames,
            };
            if flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0 {
                self.gap = true;
                return Ok(0);
            }
            let pcm = if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                None
            } else {
                if data.is_null() || frames > RATE || !data.cast::<i16>().is_aligned() {
                    return Err(AudioError::Invalid);
                }
                Some(std::slice::from_raw_parts(
                    data.cast::<i16>(),
                    frames as usize * 2,
                ))
            };
            let dropped = self.gap || flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0;
            let count = self
                .encoder
                .push(pcm, frames as usize, pts / 10, dropped, on_packet)?;
            drop(release);
            self.gap = false;
            Ok(count)
        }
    }
}
struct Packet<'a> {
    capture: &'a IAudioCaptureClient,
    frames: u32,
}
impl Drop for Packet<'_> {
    fn drop(&mut self) {
        // SAFETY: Each WASAPI packet is released once with exactly its returned frame count.
        unsafe {
            let _ = self.capture.ReleaseBuffer(self.frames);
        }
    }
}
impl Drop for ProcessAudio {
    fn drop(&mut self) {
        // SAFETY: The initialized client is stopped on its owner thread.
        unsafe {
            let _ = self.client.Stop();
        }
    }
}
