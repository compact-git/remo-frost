//! Android アプリ(Kotlin)と Remo Frost(Host)の本体をつなぐ JNI の関数
#![cfg(target_os = "android")]
use jni::objects::{JByteArray, JByteBuffer, JClass, JString};
use jni::sys::{jboolean, jint, jlong, jstring};
use jni::JNIEnv;
use remo_host::android as a;

fn text(env: &mut JNIEnv, s: &JString) -> String {
    env.get_string(s).map(|s| s.into()).unwrap_or_default()
}

fn out(env: &mut JNIEnv, s: &str) -> jstring {
    env.new_string(s).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_tokyo_rider_remofrost_Native_init(mut env: JNIEnv, _c: JClass, home: JString, name: JString) {
    let (h, n) = (text(&mut env, &home), text(&mut env, &name));
    a::init(&h, &n);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_tokyo_rider_remofrost_Native_start(mut env: JNIEnv, _c: JClass, downloads: JString) -> jstring {
    let d = text(&mut env, &downloads);
    let r = match a::start(&d) {
        Ok(()) => String::new(),
        Err(e) => format!("{e:#}"),
    };
    out(&mut env, &r)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_tokyo_rider_remofrost_Native_stop(_env: JNIEnv, _c: JClass) {
    a::stop();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_tokyo_rider_remofrost_Native_status(mut env: JNIEnv, _c: JClass) -> jstring {
    let s = a::status();
    out(&mut env, &s)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_tokyo_rider_remofrost_Native_setPassword(mut env: JNIEnv, _c: JClass, pass: JString) -> jstring {
    let p = text(&mut env, &pass);
    let r = match a::set_password(&p) {
        Ok(()) => String::new(),
        Err(e) => format!("{e:#}"),
    };
    out(&mut env, &r)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_tokyo_rider_remofrost_Native_pushFrame(env: JNIEnv, _c: JClass, buf: JByteBuffer, w: jint, h: jint, stride: jint) {
    let (Ok(ptr), Ok(cap)) = (env.get_direct_buffer_address(&buf), env.get_direct_buffer_capacity(&buf)) else { return };
    if ptr.is_null() || w <= 0 || h <= 0 || stride <= 0 {
        return;
    }
    // SAFETY: Kotlin 側の直接バッファ(ImageReader の画像)を、この呼び出しの間だけ読む
    let data = unsafe { std::slice::from_raw_parts(ptr, cap) };
    a::push_frame(data, w as u32, h as u32, stride as usize);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_tokyo_rider_remofrost_Native_nextEvent(mut env: JNIEnv, _c: JClass, timeout_ms: jlong) -> jstring {
    match a::next_event(timeout_ms.max(0) as u64) {
        Some(e) => out(&mut env, &e),
        None => std::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_tokyo_rider_remofrost_Native_setClipboard(mut env: JNIEnv, _c: JClass, t: JString) {
    let s = text(&mut env, &t);
    a::set_device_clipboard(&s);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_tokyo_rider_remofrost_Native_setAudioAvailable(_env: JNIEnv, _c: JClass, ok: jboolean) {
    a::set_audio_available(ok != 0);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_tokyo_rider_remofrost_Native_pushAudio(env: JNIEnv, _c: JClass, buf: JByteArray, len: jint) {
    let Ok(v) = env.convert_byte_array(&buf) else { return };
    let n = (len.max(0) as usize).min(v.len());
    a::push_audio(&v[..n]);
}
