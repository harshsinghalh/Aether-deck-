#![forbid(unsafe_op_in_unsafe_fn)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Desktop JDK probe for the Android JNI bridge. No sockets or input injection.
use aether_android_core::{
    Java_dev_aetherdeck_engine_NativeBridge_submitTouchFrame as submit, MAX_TOUCH_PACKET, Session,
};
use aether_proto::{DOWN, MOVE, Packet, UP};
use jni_sys::{JNI_OK, JNI_VERSION_1_8, JNIEnv, JavaVM, JavaVMInitArgs};
use libloading::Library;
use std::{ffi::c_void, path::PathBuf, ptr::null_mut};

type Create = unsafe extern "system" fn(*mut *mut JavaVM, *mut *mut c_void, *mut c_void) -> i32;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let java = PathBuf::from(std::env::var("JAVA_HOME")?);
    let path = if cfg!(windows) {
        "bin/server/jvm.dll"
    } else if cfg!(target_os = "macos") {
        "lib/server/libjvm.dylib"
    } else {
        "lib/server/libjvm.so"
    };
    let mut args = JavaVMInitArgs {
        version: JNI_VERSION_1_8,
        nOptions: 0,
        options: null_mut(),
        ignoreUnrecognized: 0,
    };
    let mut vm = null_mut();
    let mut raw = null_mut();
    // SAFETY: JAVA_HOME points to the development JDK. The symbol has the
    // standard jni.h signature. The VM remains loaded until process exit.
    let java = unsafe { Library::new(java.join(path))? };
    // SAFETY: The symbol type and mutable pointers match JNI_CreateJavaVM.
    let status = unsafe {
        java.get::<Create>(c"JNI_CreateJavaVM")?(
            &mut vm,
            &mut raw,
            std::ptr::from_mut(&mut args).cast(),
        )
    };
    if status != JNI_OK || vm.is_null() || raw.is_null() {
        return Err("JVM unavailable".into());
    }
    std::mem::forget(java);
    let env = raw.cast::<JNIEnv>();
    let mut bytes = [0u8; 512];
    let ptr = bytes.as_mut_ptr();
    // SAFETY: A successful VM creation supplies the live thread-local
    // function tables. Both local references borrow an in-scope stack array.
    let (buffer, small, destroy) = unsafe {
        let new = (**env).NewDirectByteBuffer.ok_or("no direct buffer API")?;
        (
            new(env, ptr.cast(), 512),
            new(env, ptr.cast(), 80),
            (**vm).DestroyJavaVM.ok_or("no JVM teardown")?,
        )
    };
    if buffer.is_null() || small.is_null() {
        return Err("no direct buffer".into());
    }
    let session = Session::open(4096)?;
    // SAFETY: The ABI does not inspect the class argument. All references
    // are local, and no Java code accesses the backing array concurrently.
    unsafe {
        assert_eq!(submit(env, null_mut(), small, 10, 0), -1);
        assert_eq!(submit(env, null_mut(), buffer, 11, 0), -1);
        assert_eq!(submit(env, null_mut(), buffer, -1, 0), -1);
        assert_eq!(submit(env, null_mut(), buffer, 10, -1), -1);
    }
    let mut out = [0; MAX_TOUCH_PACKET];
    for (seq, action) in [DOWN, MOVE, UP].into_iter().enumerate() {
        for (id, c) in bytes[..80].chunks_exact_mut(8).enumerate() {
            c.copy_from_slice(&[id as u8, action, 1, 2, 3, 4, 128, 23]);
        }
        // SAFETY: As above. The direct buffer contains ten live contacts.
        let status = unsafe { submit(env, null_mut(), buffer, 10, 100 + seq as i64) };
        assert_eq!(status, 0);
        let n = session.pop_touch(&mut out)?;
        let p = Packet::parse(&out[..n])?;
        assert_eq!(p.reliable(), action != MOVE);
        assert_eq!(p.payload(), &bytes[..80]);
        let timestamp = p.header().timestamp_us;
        assert_eq!(timestamp, 100 + seq as u64);
    }
    drop(session);
    // SAFETY: The VM and both local references have remained live. No JNI
    // operations follow teardown, which runs on the VM creation thread.
    assert_eq!(unsafe { destroy(vm) }, JNI_OK);
    println!("Verified JNI direct buffers, ten contacts, reliable edges and datagram motion.");
    Ok(())
}
