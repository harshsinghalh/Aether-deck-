//! Audited native boundaries. All borrowed buffers are released before returning.
use crate::{AetherVideoMeta, Error, session};
use aether_proto::{MAX_TOUCHES, TouchContactWire};
use jni_sys::{JNIEnv, jclass, jint, jlong, jobject};

/// # Safety
/// The VM must supply a live thread-local JNI environment and a ByteBuffer
/// reference. No other thread may modify the selected bytes during this call.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_dev_aetherdeck_engine_NativeBridge_submitTouchFrame(
    env: *mut JNIEnv,
    _bridge: jclass,
    direct_byte_buffer: jobject,
    count: jint,
    ts_us: jlong,
) -> jint {
    if env.is_null()
        || direct_byte_buffer.is_null()
        || !(1..=MAX_TOUCHES as i32).contains(&count)
        || ts_us < 0
    {
        return Error::Invalid.code();
    }
    // SAFETY: JNI provides a valid, immutable function table for this thread.
    let Some(table) = (unsafe { (*env).as_ref() }) else {
        return Error::Invalid.code();
    };
    let (Some(capacity), Some(address)) =
        (table.GetDirectBufferCapacity, table.GetDirectBufferAddress)
    else {
        return Error::Invalid.code();
    };
    // SAFETY: The class method's signature fixes this argument to ByteBuffer.
    let bytes = unsafe { capacity(env, direct_byte_buffer) };
    if bytes != 512 {
        return Error::Invalid.code();
    }
    // SAFETY: The live local reference pins this direct buffer through return.
    let ptr = unsafe { address(env, direct_byte_buffer) }.cast::<u8>();
    if ptr.is_null() {
        return Error::Invalid.code();
    }
    let len = count as usize * size_of::<TouchContactWire>();
    // SAFETY: At most 80 bytes of the 512-byte direct buffer, no mutation per contract.
    let frame = unsafe { std::slice::from_raw_parts(ptr, len) };
    match session::submit_touch(frame, ts_us as u64) {
        Ok(()) => 0,
        Err(e) => e.code(),
    }
}

/// # Safety
/// The caller supplies a writable non-overlapping buffer of max_len bytes
/// and an aligned, writable metadata pointer. No pointer is retained.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aether_poll_video_nal(
    out_ptr: *mut u8,
    max_len: u32,
    out_meta: *mut AetherVideoMeta,
) -> i32 {
    if max_len == 0
        || max_len as usize > isize::MAX as usize
        || out_ptr.is_null()
        || out_meta.is_null()
        || !out_meta.is_aligned()
    {
        return Error::Invalid.code();
    }
    match session::read_video(|m, unit| {
        if unit.len() > max_len as usize {
            return Err(Error::TooSmall);
        }
        // SAFETY: The destination is exclusive, disjoint from the ring and
        // large enough. Write raw memory since codec input may be uninitialized.
        unsafe {
            std::ptr::copy_nonoverlapping(unit.as_ptr(), out_ptr, unit.len());
            out_meta.write(m);
        }
        Ok(unit.len())
    }) {
        Ok(n) => n as i32,
        Err(e) => e.code(),
    }
}

/// # Safety
/// The caller provides exclusive access to 2 * frames aligned i16 samples.
/// The pointer may be null for zero frames. The callback never blocks.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aether_pull_audio_pcm(out_ptr: *mut i16, frames: u32) -> i32 {
    if frames == 0 {
        return 0;
    }
    if frames as usize > isize::MAX as usize / 4
        || frames > i32::MAX as u32
        || out_ptr.is_null()
        || !out_ptr.is_aligned()
    {
        return Error::Invalid.code();
    }
    // SAFETY: The caller provides two exclusive samples per frame. The byte
    // count is bounded by isize::MAX above, including on 32-bit platforms.
    let out = unsafe {
        std::ptr::write_bytes(out_ptr, 0, frames as usize * 2);
        std::slice::from_raw_parts_mut(out_ptr, frames as usize * 2)
    };
    match session::read_pcm(out) {
        Ok(n) => n as i32,
        Err(e) => e.code(),
    }
}

/// Local playback observation used for rate feedback. No foreign memory access.
#[unsafe(no_mangle)]
pub extern "C" fn aether_note_video_output(timestamp_us: u64) {
    session::video_output(timestamp_us);
}
