//! One active player owns the profile mailbox. The UI copies only changed
//! revisions and acknowledges after it successfully applies the new layout.
use super::{JNIEnv, Result, SeqCst, jclass, jint, jlong, jobject};
use aether_proto::{
    Packet,
    profile::{MAX_BYTES, Profile},
};
use std::sync::{Mutex, atomic::AtomicI64};

static SNAPSHOT: Mutex<Option<Profile>> = Mutex::new(None);
pub(super) static REVISION: AtomicI64 = AtomicI64::new(0);
static CONFIRMED: AtomicI64 = AtomicI64::new(0);

pub(super) struct Lifetime;
impl Drop for Lifetime {
    fn drop(&mut self) {
        if let Ok(mut snapshot) = SNAPSHOT.lock() {
            *snapshot = None;
        }
        REVISION.store(0, SeqCst);
        CONFIRMED.store(0, SeqCst);
    }
}

pub(super) fn receive(packet: Packet<'_>) -> Result<()> {
    let mut snapshot = SNAPSHOT.lock().map_err(|_| "profile lock failed")?;
    let profile = Profile::receive(packet, snapshot.as_ref())?;
    let revision = i64::from(profile.revision);
    *snapshot = Some(profile);
    REVISION.store(revision, SeqCst);
    Ok(())
}

pub(super) fn applied() -> u32 {
    CONFIRMED.load(SeqCst) as u32
}
pub(super) fn copy(out: &mut [u8]) -> Result<usize> {
    let snapshot = SNAPSHOT.lock().map_err(|_| "profile lock failed")?;
    let Some(profile) = snapshot.as_ref() else {
        return Ok(0);
    };
    let bytes = profile.encode()?;
    out.get_mut(..bytes.len())
        .ok_or("short profile buffer")?
        .copy_from_slice(&bytes);
    Ok(bytes.len())
}

/// # Safety
/// NativeLink supplies a dedicated writable direct ByteBuffer and holds it
/// exclusively until this synchronous call returns. No JNI handles escape.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_dev_aetherdeck_NativeLink_copyProfile(
    env: *mut JNIEnv,
    _: jclass,
    buffer: jobject,
) -> jint {
    if env.is_null() || buffer.is_null() {
        return -1;
    }
    // SAFETY: The JVM passed the current thread's valid JNI function table.
    let Some(table) = (unsafe { (*env).as_ref() }) else {
        return -1;
    };
    let (Some(capacity), Some(address)) =
        (table.GetDirectBufferCapacity, table.GetDirectBufferAddress)
    else {
        return -1;
    };
    // SAFETY: The Kotlin signature supplies a live ByteBuffer reference.
    if unsafe { capacity(env, buffer) } != MAX_BYTES as i64 {
        return -1;
    }
    // SAFETY: Same local reference. Never retain its address.
    let data = unsafe { address(env, buffer) }.cast::<u8>();
    if data.is_null() {
        return -1;
    }
    // SAFETY: Exact capacity checked, exclusive direct memory for this call.
    let out = unsafe { std::slice::from_raw_parts_mut(data, MAX_BYTES) };
    copy(out).map_or(-1, |n| n as jint)
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_aetherdeck_NativeLink_profileApplied(
    _: *mut JNIEnv,
    _: jclass,
    revision: jlong,
) {
    if revision > 0 && REVISION.load(SeqCst) == revision {
        CONFIRMED.store(revision, SeqCst);
    }
}
