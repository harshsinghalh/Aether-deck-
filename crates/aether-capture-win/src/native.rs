use super::{Capabilities, Codec, Mode};
use std::{marker::PhantomData, mem::ManuallyDrop, ptr, rc::Rc};
use windows::{
    Graphics::{
        Capture::*,
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
    },
    Win32::{
        Foundation::*,
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Direct3D11::*,
            Dxgi::{Common::*, *},
        },
        Media::MediaFoundation::*,
        System::{
            Com::CoTaskMemFree,
            Variant::VARIANT,
            WinRT::{
                Direct3D11::*, Graphics::Capture::IGraphicsCaptureItemInterop,
                RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize,
            },
        },
    },
    core::{Error, GUID, Interface, Result, factory},
};

fn required<T>(item: Option<T>) -> Result<T> {
    item.ok_or_else(|| E_POINTER.into())
}

struct Runtime(PhantomData<Rc<()>>);
impl Runtime {
    fn new() -> Result<Self> {
        // SAFETY: Initialize an MTA on this worker. The !Send owner balances both calls on this thread.
        unsafe {
            RoInitialize(RO_INIT_MULTITHREADED)?;
            if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                RoUninitialize();
                return Err(e);
            }
        }
        Ok(Self(PhantomData))
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        // SAFETY: Capture declares runtime last, after all COM and MFT owners.
        unsafe {
            let _ = MFShutdown();
            RoUninitialize()
        }
    }
}

#[derive(Clone, Copy)]
pub enum Source {
    /// Capture every pixel on this explicitly authorized monitor, including overlapping windows.
    Monitor {
        output: u32,
        expected_name: [u16; 32],
    },
    /// Capture just one window, with no fallback to a monitor.
    Window(HWND),
}

enum Input {
    Output(IDXGIOutputDuplication),
    Window {
        session: GraphicsCaptureSession,
        pool: Direct3D11CaptureFramePool,
    },
}
impl Drop for Input {
    fn drop(&mut self) {
        if let Self::Window { session, pool } = self {
            let _ = session.Close();
            let _ = pool.Close();
        }
    }
}
impl Input {
    fn new(
        source: Source,
        dev: &ID3D11Device,
        adapter: &IDXGIAdapter1,
        mode: Mode,
    ) -> Result<Self> {
        // SAFETY: The adapter owns the device. Each borrowed handle is checked by DXGI or WinRT.
        // No raw window pointer is dereferenced here. WGC copies the handle synchronously.
        unsafe {
            match source {
                Source::Monitor {
                    output,
                    expected_name,
                } => {
                    let out: IDXGIOutput1 = adapter.EnumOutputs(output)?.cast()?;
                    let info = out.GetDesc()?;
                    if !info.AttachedToDesktop.as_bool() || info.DeviceName != expected_name {
                        return Err(E_ACCESSDENIED.into());
                    }
                    let dup = out.DuplicateOutput(dev)?;
                    let desc = dup.GetDesc();
                    if desc.DesktopImageInSystemMemory.as_bool()
                        || desc.Rotation != DXGI_MODE_ROTATION_IDENTITY
                        || desc.ModeDesc.Width != mode.width
                        || desc.ModeDesc.Height != mode.height
                    {
                        return Err(E_INVALIDARG.into());
                    }
                    Ok(Self::Output(dup))
                }
                Source::Window(hwnd) => {
                    if hwnd.0.is_null() || !GraphicsCaptureSession::IsSupported()? {
                        return Err(E_INVALIDARG.into());
                    }
                    let item: GraphicsCaptureItem =
                        factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?
                            .CreateForWindow(hwnd)?;
                    let size = item.Size()?;
                    if size.Width as u32 != mode.width || size.Height as u32 != mode.height {
                        return Err(E_INVALIDARG.into());
                    }
                    let device: IDirect3DDevice =
                        CreateDirect3D11DeviceFromDXGIDevice(&dev.cast::<IDXGIDevice>()?)?
                            .cast()?;
                    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                        &device,
                        DirectXPixelFormat::B8G8R8A8UIntNormalized,
                        3,
                        size,
                    )?;
                    let session = pool.CreateCaptureSession(&item)?;
                    session.StartCapture()?;
                    Ok(Self::Window { session, pool })
                }
            }
        }
    }
    fn grab(&self, processor: &Processor) -> Result<Option<ID3D11Texture2D>> {
        // SAFETY: Acquired frames remain live through the GPU blit, and are released on
        // every return path. A size change requires a fresh authorized session.
        unsafe {
            match self {
                Self::Output(dup) => {
                    let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
                    let mut texture = None;
                    if let Err(e) = dup.AcquireNextFrame(0, &mut info, &mut texture) {
                        if e.code() == DXGI_ERROR_WAIT_TIMEOUT {
                            return Ok(None);
                        }
                        return Err(e);
                    }
                    let result = (|| {
                        if info.ProtectedContentMaskedOut.as_bool() {
                            return Err(Error::from(E_ACCESSDENIED));
                        }
                        if info.LastPresentTime == 0 {
                            return Ok(None);
                        }
                        if info.TotalMetadataBufferSize > 0 {
                            // Track whether damage is real. Encode the complete surface on
                            // moves or if the small stack buffer is insufficient.
                            let mut dirty = [RECT::default(); 32];
                            let mut count = 0;
                            match dup.GetFrameDirtyRects(
                                size_of_val(&dirty) as u32,
                                dirty.as_mut_ptr(),
                                &mut count,
                            ) {
                                Err(e) if e.code() != DXGI_ERROR_MORE_DATA => return Err(e),
                                _ => {}
                            }
                        }
                        processor.convert(&required(texture)?.cast()?).map(Some)
                    })();
                    dup.ReleaseFrame()?;
                    result
                }
                Self::Window { pool, .. } => {
                    let frame = match pool.TryGetNextFrame() {
                        Ok(f) => f,
                        Err(e) if e.code() == Error::empty().code() => return Ok(None),
                        Err(e) => return Err(e),
                    };
                    let result = (|| {
                        let size = frame.ContentSize()?;
                        if size.Width as u32 != processor.mode.width
                            || size.Height as u32 != processor.mode.height
                        {
                            return Err(Error::from(E_INVALIDARG));
                        }
                        let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
                        processor.convert(&access.GetInterface()?).map(Some)
                    })();
                    frame.Close()?;
                    result
                }
            }
        }
    }
}

struct Processor {
    device: ID3D11Device,
    video: ID3D11VideoDevice,
    context: ID3D11VideoContext1,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    mode: Mode,
}
impl Processor {
    fn new(device: ID3D11Device, ctx: ID3D11DeviceContext, mode: Mode) -> Result<Self> {
        let video: ID3D11VideoDevice = device.cast()?;
        let context: ID3D11VideoContext1 = ctx.cast()?;
        let rate = DXGI_RATIONAL {
            Numerator: mode.hz,
            Denominator: 1,
        };
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: mode.width,
            InputHeight: mode.height,
            OutputFrameRate: rate,
            OutputWidth: mode.width,
            OutputHeight: mode.height,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        // SAFETY: Use the same device and immediate context throughout. No shared context
        // access is allowed before multithread protection is enabled.
        unsafe {
            let _ = ctx
                .cast::<ID3D11Multithread>()?
                .SetMultithreadProtected(true);
            let enumerator = video.CreateVideoProcessorEnumerator(&desc)?;
            if enumerator.CheckVideoProcessorFormat(DXGI_FORMAT_B8G8R8A8_UNORM)?
                & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT.0 as u32
                == 0
                || enumerator.CheckVideoProcessorFormat(DXGI_FORMAT_NV12)?
                    & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0 as u32
                    == 0
            {
                return Err(E_NOINTERFACE.into());
            }
            let processor = video.CreateVideoProcessor(&enumerator, 0)?;
            context.VideoProcessorSetStreamColorSpace1(
                &processor,
                0,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );
            context.VideoProcessorSetOutputColorSpace1(
                &processor,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            );
            Ok(Self {
                device,
                video,
                context,
                enumerator,
                processor,
                mode,
            })
        }
    }
    fn convert(&self, src: &ID3D11Texture2D) -> Result<ID3D11Texture2D> {
        // SAFETY: Only the captured BGRA surface is read. Each destination is a fresh GPU
        // texture which cannot be reused while an encoder holds it. No CPU mapping.
        unsafe {
            let mut in_desc = D3D11_TEXTURE2D_DESC::default();
            src.GetDesc(&mut in_desc);
            if in_desc.Width != self.mode.width
                || in_desc.Height != self.mode.height
                || in_desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM
            {
                return Err(E_INVALIDARG.into());
            }
            let mut input = None;
            self.video.CreateVideoProcessorInputView(
                src,
                &self.enumerator,
                &D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                },
                Some(&mut input),
            )?;
            let mut dst = None;
            self.device.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: self.mode.width,
                    Height: self.mode.height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_NV12,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_VIDEO_ENCODER).0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut dst),
            )?;
            let dst = required(dst)?;
            let mut view = None;
            self.video.CreateVideoProcessorOutputView(
                &dst,
                &self.enumerator,
                &D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                },
                Some(&mut view),
            )?;
            let view = required(view)?;
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(Some(required(input)?)),
                ..Default::default()
            };
            let result = self.context.VideoProcessorBlt(
                &self.processor,
                &view,
                0,
                std::slice::from_ref(&stream),
            );
            // The generated C struct wraps the COM pointer in ManuallyDrop. Release once.
            ManuallyDrop::drop(&mut stream.pInputSurface);
            result?;
            Ok(dst)
        }
    }
}

struct Activation(IMFActivate);
impl Drop for Activation {
    fn drop(&mut self) {
        // SAFETY: This is the retained activation owning the encoder, closed once.
        unsafe {
            let _ = self.0.ShutdownObject();
        }
    }
}

struct Encoder {
    codec: Codec,
    mft: IMFTransform,
    events: IMFMediaEventGenerator,
    input: u32,
    output: u32,
    credits: u32,
    _activation: Activation,
    _manager: IMFDXGIDeviceManager,
}

fn media_type(mode: Mode, format: &GUID) -> Result<IMFMediaType> {
    let ratio = |a: u32, b: u32| (u64::from(a) << 32) | u64::from(b);
    // SAFETY: All attribute GUIDs and values are live through their synchronous calls.
    unsafe {
        let mt = MFCreateMediaType()?;
        mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        mt.SetGUID(&MF_MT_SUBTYPE, format)?;
        mt.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        mt.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        mt.SetUINT64(&MF_MT_FRAME_SIZE, ratio(mode.width, mode.height))?;
        mt.SetUINT64(&MF_MT_FRAME_RATE, ratio(mode.hz, 1))?;
        mt.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, ratio(1, 1))?;
        if format != &MFVideoFormat_NV12 {
            mt.SetUINT32(&MF_MT_AVG_BITRATE, mode.bitrate)?;
        }
        if format == &MFVideoFormat_H264 {
            mt.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
        }
        Ok(mt)
    }
}

fn enumerate(out: GUID) -> Result<Vec<IMFActivate>> {
    let input = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_NV12,
    };
    let output = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: out,
    };
    let mut items = ptr::null_mut();
    let mut count = 0;
    // SAFETY: MF returns a CoTaskMem array of count owned nullable COM references.
    // Transfer each reference at most once, then free only the array, even for zero results.
    unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&input),
            Some(&output),
            &mut items,
            &mut count,
        )?;
        if items.is_null() {
            return Ok(Vec::new());
        }
        let encoders = std::slice::from_raw_parts_mut(items, count as usize)
            .iter_mut()
            .filter_map(Option::take)
            .collect();
        CoTaskMemFree(Some(items.cast()));
        Ok(encoders)
    }
}

impl Encoder {
    fn choose(device: &ID3D11Device, mode: Mode, peer: Capabilities) -> Result<Self> {
        let mut last = Error::from(MF_E_TOPO_CODEC_NOT_FOUND);
        for codec in peer.preference() {
            let guid = match codec {
                Codec::Av1 => MFVideoFormat_AV1,
                Codec::Hevc => MFVideoFormat_HEVC,
                Codec::Avc => MFVideoFormat_H264,
            };
            for activation in enumerate(guid)? {
                match Self::activate(device, mode, codec, &guid, Activation(activation)) {
                    Ok(encoder) => return Ok(encoder),
                    Err(e) => last = e,
                }
            }
        }
        Err(last)
    }

    fn activate(
        device: &ID3D11Device,
        mode: Mode,
        codec: Codec,
        guid: &GUID,
        activation: Activation,
    ) -> Result<Self> {
        // SAFETY: Only hardware D3D11-aware asynchronous encoders qualify. Activation and
        // device manager outlive all calls and the MFT retains its input surfaces.
        unsafe {
            let mft: IMFTransform = activation.0.ActivateObject()?;
            let attrs = mft.GetAttributes()?;
            if attrs.GetUINT32(&MF_TRANSFORM_ASYNC)? == 0
                || attrs.GetUINT32(&MF_SA_D3D11_AWARE)? == 0
            {
                return Err(E_NOINTERFACE.into());
            }
            attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            attrs.SetUINT32(&MF_LOW_LATENCY, 1)?;
            let events = mft.cast::<IMFMediaEventGenerator>()?;
            let mut token = 0;
            let mut manager = None;
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = required(manager)?;
            manager.ResetDevice(device, token)?;
            mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;
            let (mut ni, mut no) = (0, 0);
            mft.GetStreamCount(&mut ni, &mut no)?;
            if ni != 1 || no != 1 {
                return Err(E_NOINTERFACE.into());
            }
            let (mut input, mut output) = ([0], [0]);
            if let Err(e) = mft.GetStreamIDs(&mut input, &mut output) {
                if e.code() != E_NOTIMPL {
                    return Err(e);
                }
                input = [0];
                output = [0];
            }
            let (input, output) = (input[0], output[0]);
            let api: ICodecAPI = mft.cast()?;
            api.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(true))?;
            api.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &VARIANT::from(0u32))?;
            mft.SetOutputType(output, &media_type(mode, guid)?, 0)?;
            mft.SetInputType(input, &media_type(mode, &MFVideoFormat_NV12)?, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Self {
                codec,
                mft,
                events,
                input,
                output,
                credits: 0,
                _activation: activation,
                _manager: manager,
            })
        }
    }

    fn submit(&mut self, texture: ID3D11Texture2D, pts: i64, duration: i64) -> Result<()> {
        // SAFETY: The buffer wraps a valid NV12 texture on the encoder's device.
        // The sample takes a COM reference, so delayed hardware reads remain valid.
        unsafe {
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &texture, 0, false)?;
            buffer.SetCurrentLength(buffer.GetMaxLength()?)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(pts)?;
            sample.SetSampleDuration(duration)?;
            self.mft.ProcessInput(self.input, &sample, 0)?;
            self.credits -= 1;
            Ok(())
        }
    }

    fn output(&self, send: impl FnOnce(&[u8], u64, bool)) -> Result<Progress> {
        // SAFETY: We supply a sample only if the encoder requires one. Move both owned
        // out fields exactly once, including errors, before inspecting the HRESULT.
        unsafe {
            let info = self.mft.GetOutputStreamInfo(self.output)?;
            let supplied = info.dwFlags
                & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0)
                    as u32
                != 0;
            let mut out = MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: self.output,
                ..Default::default()
            };
            if !supplied {
                if info.cbSize == 0 {
                    return Err(E_INVALIDARG.into());
                }
                let sample = MFCreateSample()?;
                sample.AddBuffer(&MFCreateAlignedMemoryBuffer(
                    info.cbSize,
                    info.cbAlignment.saturating_sub(1),
                )?)?;
                out.pSample = ManuallyDrop::new(Some(sample));
            }
            let mut status = 0;
            let result = self
                .mft
                .ProcessOutput(0, std::slice::from_mut(&mut out), &mut status);
            let sample = ManuallyDrop::take(&mut out.pSample);
            drop(ManuallyDrop::take(&mut out.pEvents));
            if let Err(e) = result {
                if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT {
                    return Ok(Progress::Idle);
                }
                return Err(e);
            }
            let sample = required(sample)?;
            let ts =
                u64::try_from(sample.GetSampleTime()?).map_err(|_| Error::from(E_INVALIDARG))? / 10;
            let key = sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
            let bytes = sample.ConvertToContiguousBuffer()?;
            let mut start = ptr::null_mut();
            let (mut size, mut max) = (0, 0);
            bytes.Lock(&mut start, Some(&mut max), Some(&mut size))?;
            let _unlock = Unlock(&bytes);
            if start.is_null() || size > max || size == 0 || size as usize > isize::MAX as usize {
                return Err(E_INVALIDARG.into());
            }
            // Only compressed bytes reach the caller. No mapped pixel buffers.
            send(std::slice::from_raw_parts(start, size as usize), ts, key);
            Ok(Progress::Encoded)
        }
    }
}
struct Unlock<'a>(&'a IMFMediaBuffer);
impl Drop for Unlock<'_> {
    fn drop(&mut self) {
        // SAFETY: This guard exists only for a successful Lock, including unwinding.
        unsafe {
            let _ = self.0.Unlock();
        }
    }
}
impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: A successfully started MFT is flushed on disconnect, before shutdown.
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
        }
    }
}

/// Construct on a dedicated MTA thread. Open only the source the user selected.
pub struct Capture {
    input: Input,
    encoder: Encoder,
    processor: Processor,
    _runtime: Runtime,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    Idle,
    Submitted,
    Encoded,
}

impl Capture {
    pub fn open(
        adapter_index: u32,
        source: Source,
        mode: Mode,
        peer: Capabilities,
    ) -> Result<Self> {
        if !mode.supported() {
            return Err(E_INVALIDARG.into());
        }
        let runtime = Runtime::new()?;
        // SAFETY: Valid factory interfaces and output storage. Explicit adapter selection
        // and rejection of software devices prevent a WARP fallback.
        unsafe {
            let adapter = CreateDXGIFactory1::<IDXGIFactory1>()?.EnumAdapters1(adapter_index)?;
            if adapter.GetDesc1()?.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                return Err(E_NOINTERFACE.into());
            }
            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device = required(device)?;
            let processor = Processor::new(device.clone(), required(context)?, mode)?;
            let encoder = Encoder::choose(&device, mode, peer)?;
            let input = Input::new(source, &device, &adapter, mode)?;
            Ok(Self {
                input,
                encoder,
                processor,
                _runtime: runtime,
            })
        }
    }
    pub fn codec(&self) -> Codec {
        self.encoder.codec
    }
    pub fn set_bitrate(&self, bps: u32) -> Result<()> {
        if !(2_000_000..=80_000_000).contains(&bps) {
            return Err(E_INVALIDARG.into());
        }
        // SAFETY: SetValue copies the borrowed VT_UI4 before returning.
        unsafe {
            self.encoder
                .mft
                .cast::<ICodecAPI>()?
                .SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(bps))
        }
    }
    pub fn force_keyframe(&self) -> Result<()> {
        // SAFETY: The borrowed flag is valid through the synchronous control call.
        unsafe {
            self.encoder
                .mft
                .cast::<ICodecAPI>()?
                .SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32))
        }
    }

    /// Poll once. Caller supplies monotonic microseconds, consuming a timestamp only
    /// on Submitted. The callback borrows an encoded access unit for this call.
    pub fn pump(
        &mut self,
        timestamp_us: u64,
        on_packet: impl FnOnce(&[u8], u64, bool),
    ) -> Result<Progress> {
        let pts = i64::try_from(timestamp_us)
            .ok()
            .and_then(|t| t.checked_mul(10))
            .ok_or_else(|| Error::from(E_INVALIDARG))?;
        // SAFETY: Events and transform are from the same asynchronous MFT. Submission
        // and output occur only in response to corresponding event credits.
        unsafe {
            match self.encoder.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                Ok(event) => {
                    event.GetStatus()?.ok()?;
                    let kind = event.GetType()?;
                    if kind == METransformHaveOutput.0 as u32 {
                        return self.encoder.output(on_packet);
                    }
                    if kind == METransformNeedInput.0 as u32 {
                        self.encoder.credits = self
                            .encoder
                            .credits
                            .checked_add(1)
                            .ok_or_else(|| Error::from(E_FAIL))?;
                    }
                    if kind == MEError.0 as u32 {
                        return Err(E_FAIL.into());
                    }
                }
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => {}
                Err(e) => return Err(e),
            }
        }
        if self.encoder.credits == 0 {
            return Ok(Progress::Idle);
        }
        let Some(frame) = self.input.grab(&self.processor)? else {
            return Ok(Progress::Idle);
        };
        self.encoder
            .submit(frame, pts, 10_000_000 / i64::from(self.processor.mode.hz))?;
        Ok(Progress::Submitted)
    }
}

/// Match the QPC timescale returned by WASAPI process loopback.
pub fn qpc_us() -> Result<u64> {
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    let mut frequency = 0;
    let mut ticks = 0;
    // SAFETY: Both out parameters are valid writable integers for these synchronous calls.
    unsafe {
        QueryPerformanceFrequency(&mut frequency)?;
        QueryPerformanceCounter(&mut ticks)?;
    }
    if frequency <= 0 || ticks < 0 {
        return Err(E_FAIL.into());
    }
    u64::try_from(i128::from(ticks) * 1_000_000 / i128::from(frequency)).map_err(|_| E_FAIL.into())
}
