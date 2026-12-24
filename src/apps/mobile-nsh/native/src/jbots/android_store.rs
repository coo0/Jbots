use super::{call, key_store, AndroidKeystore, SealedRecord, SecretStore};
use jni::objects::JValue;
use jni::JavaVM;
use std::sync::OnceLock;

const KEY_ALIAS: &str = "com.jbots.mobile.controller.record.v1";
pub(super) const RECORD_AAD: &[u8] = b"jbots-mobile-record-v1";

fn java_vm() -> Option<&'static JavaVM> {
    static VM: OnceLock<JavaVM> = OnceLock::new();
    if let Some(vm) = VM.get() {
        return Some(vm);
    }
    // NSH registers the process context before running native modules.
    let context = std::panic::catch_unwind(ndk_context::android_context).ok()?;
    // SAFETY: NSH retains this VM for the lifetime of the process.
    let vm = unsafe { JavaVM::from_raw(context.vm().cast()) }.ok()?;
    Some(VM.get_or_init(|| vm))
}

pub(crate) fn store(data_dir: &std::path::Path) -> Box<dyn SecretStore> {
    Box::new(nas_store(data_dir))
}

fn nas_store(data_dir: &std::path::Path) -> crate::keystore::NasStore<AndroidKeystore> {
    let path = data_dir.join("controller/jbots-identity.sealed");
    let alias = std::fs::read(&path)
        .ok()
        .and_then(|bytes| SealedRecord::parse(&bytes).ok())
        .map(|record| record.alias().to_owned())
        .filter(|alias| {
            alias
                .strip_prefix(KEY_ALIAS)
                .and_then(|tail| tail.strip_prefix('.'))
                .is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
        })
        .unwrap_or_else(|| KEY_ALIAS.to_owned());
    crate::keystore::NasStore {
        sealer: java_vm().map(|vm| AndroidKeystore { vm, alias }),
        path,
    }
}

pub(crate) fn recover(data_dir: &std::path::Path) -> Result<(), String> {
    let vm = java_vm().ok_or("unavailable: no JVM (nas_vm)")?;
    let alias = format!("{KEY_ALIAS}.{}", crate::crypto::new_device_id());
    let bytes = crate::controller::new_nas_identity()?;
    nas_store(data_dir).recover(AndroidKeystore { vm, alias }, &bytes)?;
    // Reopen through the startup path, including alias selection and a fresh key lookup.
    if nas_store(data_dir).load() != Ok(Some(bytes)) {
        return Err("unavailable: cannot reload new identity (nas_reload)".into());
    }
    Ok(())
}

impl crate::keystore::NasSealer for AndroidKeystore {
    fn alias(&self) -> &str {
        &self.alias
    }

    fn forget_key(&self) -> Result<(), String> {
        self.with_env(|env| {
            let store = key_store(env)?;
            let alias = env.new_string(&self.alias).map_err(|e| e.to_string())?;
            call(env, |env| {
                env.call_method(
                    &store,
                    "deleteEntry",
                    "(Ljava/lang/String;)V",
                    &[JValue::Object(&*alias)],
                )
            })?;
            Ok(())
        })
    }
}
