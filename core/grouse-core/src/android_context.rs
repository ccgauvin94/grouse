// SPDX-License-Identifier: AGPL-3.0-or-later

//! The Android JVM and application Context, handed to the Rust side once.
//!
//! Some crates under the core read Android system state through JNI and find
//! the JVM in `ndk_context`: iroh's DNS resolver (the active network's name
//! servers, via hickory) and netdev (the interface list). Nothing set that
//! context up, because the app talks to this library through JNA, which never
//! passes a `JNIEnv`. Found 2026-12-09 in a phone's turn log:
//!
//!   PANIC  panicked at ndk-context-0.1.1/src/lib.rs:72:30:
//!   android context was not initialized
//!
//! iroh catches that panic and falls back to public name servers, so roam
//! resolved its relay and discovery names through 8.8.8.8 whatever network or
//! VPN the phone was on.
//!
//! The app calls `id.gauvin.grouse.AndroidContext.install(context)` from
//! `Application.onCreate`, before the core exists. This is the library's only
//! JNI entry point; everything else stays on the uniffi surface.

use jni::objects::{JClass, JObject};
use jni::JNIEnv;
use std::sync::atomic::{AtomicBool, Ordering};

/// `ndk_context` may be initialized exactly once per process.
static INSTALLED: AtomicBool = AtomicBool::new(false);

/// JNI: `static native boolean install(Context context)` on
/// `id.gauvin.grouse.AndroidContext`. Returns whether the context is installed.
#[no_mangle]
pub extern "system" fn Java_id_gauvin_grouse_AndroidContext_install<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    context: JObject<'local>,
) -> jni::sys::jboolean {
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return jni::sys::JNI_TRUE;
    }
    let Ok(vm) = env.get_java_vm() else {
        INSTALLED.store(false, Ordering::SeqCst);
        return jni::sys::JNI_FALSE;
    };
    let Ok(global) = env.new_global_ref(&context) else {
        INSTALLED.store(false, Ordering::SeqCst);
        return jni::sys::JNI_FALSE;
    };
    let context_ptr = global.as_obj().as_raw();
    // Both pointers must stay valid until the process exits: the global
    // reference is never released, and the JVM outlives every thread in it.
    std::mem::forget(global);
    // SAFETY: called once (guarded above), before the core starts any thread
    // that reads the context, with a live JVM and a global reference.
    unsafe {
        ndk_context::initialize_android_context(
            vm.get_java_vm_pointer().cast(),
            context_ptr.cast(),
        );
    }
    jni::sys::JNI_TRUE
}
