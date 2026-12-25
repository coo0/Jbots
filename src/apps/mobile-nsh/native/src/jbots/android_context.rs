use jni::errors::Error;
use jni::objects::JObject;
use jni::{JNIEnv, JavaVM};

/// Runs on an attached blocking worker with a local reference to NSH's Context.
pub(super) fn with_context<T>(
    work: impl for<'local> FnOnce(&mut JNIEnv<'local>, &JObject<'local>) -> jni::errors::Result<T>,
) -> jni::errors::Result<T> {
    let android = std::panic::catch_unwind(ndk_context::android_context)
        .map_err(|_| Error::NullPtr("NSH Android Context"))?;
    if android.context().is_null() {
        return Err(Error::NullPtr("NSH Android Context"));
    }
    // SAFETY: NSH registers the process JVM and a process-lifetime global Context.
    let vm = unsafe { JavaVM::from_raw(android.vm().cast()) }?;
    let mut env = vm.attach_current_thread()?;
    let result = env.with_local_frame(64, |env| {
        // SAFETY: copy NSH's live global reference to a local owned by this frame.
        let raw = unsafe {
            let jni = env.get_native_interface();
            ((**jni).NewLocalRef.expect("JNI NewLocalRef"))(jni, android.context().cast())
        };
        if raw.is_null() {
            return Err(Error::NullPtr("NSH Android Context local reference"));
        }
        // SAFETY: NewLocalRef returned a fresh reference on this thread.
        let context = unsafe { JObject::from_raw(raw) };
        if !env.is_instance_of(&context, "android/content/Context")? {
            return Err(Error::NullPtr("NSH Android Context type"));
        }
        work(env, &context)
    });
    // Clear a pending exception before this JNI worker can be used again.
    if env.exception_check()? {
        env.exception_clear()?;
        return Err(Error::JavaException);
    }
    result
}
