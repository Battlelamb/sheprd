//! The JNI entry the Android app calls, `FleetLogNative.nativeCall` in
//! `android/core-fleet-log`: a JSON request as a `byte[]` in, the JSON
//! answer as a `byte[]` out, answered by [`crate::respond`] as the C
//! interface answers iOS.
//!
//! JNI is reached through the function table every `JNIEnv` points to, by
//! the fixed slots `jni.h` gives them, rather than through a binding crate:
//! the entry needs four functions.
#![allow(unsafe_code)]

use crate::abi::MAX_REQUEST;
use std::ffi::c_void;
use zeroize::Zeroizing;

type Env = *mut *const *const c_void;
type Array = *mut c_void;

// Slots in `JNINativeInterface` (jni.h), stable since JNI 1.1.
const GET_ARRAY_LENGTH: usize = 171;
const NEW_BYTE_ARRAY: usize = 176;
const GET_BYTE_ARRAY_REGION: usize = 200;
const SET_BYTE_ARRAY_REGION: usize = 208;

type GetArrayLength = unsafe extern "C" fn(Env, Array) -> i32;
type NewByteArray = unsafe extern "C" fn(Env, i32) -> Array;
type ByteArrayRegion = unsafe extern "C" fn(Env, Array, i32, i32, *mut i8);

/// `org.sheprd.fleetlog.FleetLogNative.nativeCall(byte[]): byte[]`. Answers
/// null only when the VM cannot make the answer's array, which leaves its
/// `OutOfMemoryError` pending for Kotlin to see.
///
/// # Safety
///
/// Called by the Java VM only: `env` is the calling thread's `JNIEnv` and
/// `request` a live `byte[]` local reference, or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_org_sheprd_fleetlog_FleetLogNative_nativeCall(
    env: Env,
    _this: *mut c_void,
    request: Array,
) -> Array {
    // SAFETY: `env` is the VM's, whose table holds these slots with these
    // signatures (jni.h); each is called with this thread's `env`.
    unsafe {
        let table = *env;
        let slot = |index: usize| *table.add(index);
        let length: GetArrayLength = std::mem::transmute(slot(GET_ARRAY_LENGTH));
        let new_array: NewByteArray = std::mem::transmute(slot(NEW_BYTE_ARRAY));
        let get: ByteArrayRegion = std::mem::transmute(slot(GET_BYTE_ARRAY_REGION));
        let set: ByteArrayRegion = std::mem::transmute(slot(SET_BYTE_ARRAY_REGION));

        let len = if request.is_null() {
            0
        } else {
            length(env, request)
        };
        let len = usize::try_from(len).unwrap_or(0);
        let answer = if len > MAX_REQUEST {
            crate::call::refusal(&crate::Error::Bounds)
        } else {
            let mut bytes = Zeroizing::new(vec![0_u8; len]);
            if len > 0 {
                // `len` came from the array, so it fits an `i32`.
                get(env, request, 0, len as i32, bytes.as_mut_ptr().cast());
            }
            crate::respond(&bytes)
        };
        let answer = Zeroizing::new(answer);
        let Ok(answer_len) = i32::try_from(answer.len()) else {
            return std::ptr::null_mut();
        };
        let out = new_array(env, answer_len);
        if !out.is_null() && answer_len > 0 {
            set(env, out, 0, answer_len, answer.as_ptr().cast_mut().cast());
        }
        out
    }
}
