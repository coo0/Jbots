use super::android_context::with_context;
use jni::errors::{Error, Result as JniResult};
use jni::objects::{JByteArray, JObject, JObjectArray, JString, JValue};
use jni::JNIEnv;
use openbitfun_services_core::jbots_updates::{
    check, configured, InstalledVersion, Report, Target,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use tokio::sync::{Mutex, OnceCell};

static INSTALLED_APP: OnceCell<InstalledApp> = OnceCell::const_new();
static UPDATE_DIR: OnceCell<PathBuf> = OnceCell::const_new();
static AUTO_CHECK: Mutex<Option<bool>> = Mutex::const_new(None);

const PACKAGE_NAME: &str = "com.jbots.mobile";
const ARM64_ABI: &str = "arm64-v8a";
const GET_SIGNATURES: i32 = 0x40;
const GET_SIGNING_CERTIFICATES: i32 = 0x0800_0000;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InstalledApp {
    package_name: String,
    version_name: Option<String>,
    build: u64,
    abi: &'static str,
    signer_sha256: Vec<String>,
}

impl InstalledApp {
    fn update_build(&self) -> Option<u64> {
        (self.package_name == PACKAGE_NAME && self.abi == ARM64_ABI).then_some(self.build)
    }
}

pub(super) async fn installed_app() -> Result<String, String> {
    serde_json::to_string(installed().await?).map_err(|error| error.to_string())
}

pub(super) async fn installed_version() -> (Option<&'static str>, Option<u64>) {
    match installed().await {
        Ok(app) => (
            app.version_name
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty()),
            Some(app.build).filter(|build| *build > 0),
        ),
        Err(_) => (None, None),
    }
}

async fn installed() -> Result<&'static InstalledApp, String> {
    INSTALLED_APP
        .get_or_try_init(|| android_blocking(|| with_context(read_installed_app)))
        .await
}

pub(super) async fn check_update(force: bool) -> Result<String, String> {
    let report = if !configured() {
        Report::disabled()
    } else {
        discover(force).await.unwrap_or_else(Report::failed)
    };
    serde_json::to_string(&report).map_err(|error| error.to_string())
}

async fn discover(force: bool) -> Result<Report, &'static str> {
    if !force && !auto_check().await.map_err(|_| "storage")? {
        return Ok(Report::disabled());
    }
    let Some(build) = installed().await.map_err(|_| "installed")?.update_build() else {
        return Ok(Report::disabled());
    };
    if build == 0 {
        return Err("installed");
    }
    let dir = UPDATE_DIR
        .get_or_try_init(|| android_blocking(update_dir))
        .await
        .map_err(|_| "storage")?;
    Ok(check(
        dir,
        Target::AndroidArm64,
        InstalledVersion::AndroidBuild(build),
        force,
    )
    .await)
}

pub(super) async fn prepare_update(url: String, install: bool) -> Result<String, String> {
    let report = if configured() {
        prepare_local(&url, install)
            .await
            .unwrap_or_else(Report::failed)
    } else {
        Report::disabled()
    };
    serde_json::to_string(&report).map_err(|error| error.to_string())
}

async fn prepare_local(url: &str, install: bool) -> Result<Report, &'static str> {
    use openbitfun_services_core::jbots_updates::prepare;

    let app = installed().await.map_err(|_| "installed")?;
    let build = app.update_build().filter(|n| *n > 0).ok_or("installed")?;
    let [signer] = app.signer_sha256.as_slice() else {
        return Err("signature");
    };
    let dir = UPDATE_DIR
        .get_or_try_init(|| android_blocking(update_dir))
        .await
        .map_err(|_| "storage")?;
    let prepared = prepare(
        dir,
        Target::AndroidArm64,
        InstalledVersion::AndroidBuild(build),
        url,
        install,
    )
    .await?;
    if !prepared.interactive {
        // The release may have switched to manual since the user opened About.
        // Preserve its verified URL, but never pass it to the platform installer.
        let mut report = prepared.report;
        report.status = "manual";
        report.interactive = false;
        return Ok(report);
    }
    let version = prepared.report.version.as_ref().ok_or("package")?.clone();
    let next = prepared
        .report
        .build
        .filter(|n| *n > build)
        .ok_or("package")?;
    // Keep the shared lock inside the blocking task until Android consumes the file.
    let (mut report, status) = android_blocking(move || {
        let prepared = prepared; // Move the guard too, not just individual public fields.
        let status = with_context(|env, context| {
            // An attached worker does not inherit the application's class loader.
            let loader = env.call_method(context, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])?.l()?;
            let name = env.new_string("com.jbots.mobile.UpdateInstaller")?;
            let class = env.call_method(loader, "loadClass", "(Ljava/lang/String;)Ljava/lang/Class;", &[JValue::Object(&name)])?.l()?;
            let path = env.new_string(prepared.path.to_str().ok_or(Error::NullPtr("APK path"))?)?;
            let version = env.new_string(version)?;
            let signer = env.new_string(signer)?;
            let digest = env.new_string(&prepared.sha256)?;
            env.call_static_method(jni::objects::JClass::from(class), "prepare",
                "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;JLjava/lang/String;Ljava/lang/String;Z)I",
                &[JValue::Object(context), JValue::Object(&path), JValue::Object(&version),
                    JValue::Long(next as i64), JValue::Object(&signer), JValue::Object(&digest),
                    JValue::Bool(u8::from(install))])?.i()
        })?;
        Ok((prepared.report, status))
    }).await.map_err(|_| "installer")?;
    report.status = super::android_update_status(install, status)?;
    Ok(report)
}

async fn android_blocking<T: Send + 'static>(
    work: impl FnOnce() -> JniResult<T> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| "Android update lookup stopped".to_string())?
        .map_err(|error| format!("Android update lookup failed: {error}"))
}

fn update_dir() -> JniResult<PathBuf> {
    with_context(|env, context| {
        let directory = env
            .call_method(context, "getNoBackupFilesDir", "()Ljava/io/File;", &[])?
            .l()?;
        let path = env
            .call_method(directory, "getAbsolutePath", "()Ljava/lang/String;", &[])?
            .l()?;
        let path = PathBuf::from(string(env, path)?);
        if !path.is_absolute() {
            return Err(Error::NullPtr("Android private update directory"));
        }
        Ok(path.join("jbots-updates"))
    })
}

pub(super) async fn auto_check() -> Result<bool, String> {
    let mut cached = AUTO_CHECK.lock().await;
    if let Some(enabled) = *cached {
        return Ok(enabled);
    }
    let enabled = android_blocking(|| auto_check_preference(None)).await?;
    *cached = Some(enabled);
    Ok(enabled)
}

pub(super) async fn set_auto_check(enabled: bool) -> Result<(), String> {
    let mut cached = AUTO_CHECK.lock().await;
    *cached = Some(android_blocking(move || auto_check_preference(Some(enabled))).await?);
    Ok(())
}

fn auto_check_preference(change: Option<bool>) -> JniResult<bool> {
    with_context(|env, context| {
        let name = env.new_string("jbots_updates")?;
        let key = env.new_string("auto_check")?;
        let prefs = env
            .call_method(
                context,
                "getSharedPreferences",
                "(Ljava/lang/String;I)Landroid/content/SharedPreferences;",
                &[JValue::Object(&name), JValue::Int(0)],
            )?
            .l()?;
        if let Some(enabled) = change {
            let editor = env
                .call_method(
                    prefs,
                    "edit",
                    "()Landroid/content/SharedPreferences$Editor;",
                    &[],
                )?
                .l()?;
            let editor = env
                .call_method(
                    editor,
                    "putBoolean",
                    "(Ljava/lang/String;Z)Landroid/content/SharedPreferences$Editor;",
                    &[JValue::Object(&key), JValue::Bool(u8::from(enabled))],
                )?
                .l()?;
            if !env.call_method(editor, "commit", "()Z", &[])?.z()? {
                return Err(Error::NullPtr("Android auto-check preference commit"));
            }
            Ok(enabled)
        } else {
            env.call_method(
                prefs,
                "getBoolean",
                "(Ljava/lang/String;Z)Z",
                &[JValue::Object(&key), JValue::Bool(1)],
            )?
            .z()
        }
    })
}

fn read_installed_app<'local>(
    env: &mut JNIEnv<'local>,
    context: &JObject<'local>,
) -> JniResult<InstalledApp> {
    let sdk = env
        .get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?
        .i()?;
    let has_long_version_code = sdk >= 28;
    let flags = if has_long_version_code {
        GET_SIGNING_CERTIFICATES
    } else {
        GET_SIGNATURES
    };
    let package = env
        .call_method(context, "getPackageName", "()Ljava/lang/String;", &[])?
        .l()?;
    let manager = env
        .call_method(
            context,
            "getPackageManager",
            "()Landroid/content/pm/PackageManager;",
            &[],
        )?
        .l()?;
    let info = env
        .call_method(
            manager,
            "getPackageInfo",
            "(Ljava/lang/String;I)Landroid/content/pm/PackageInfo;",
            &[JValue::Object(&package), JValue::Int(flags)],
        )?
        .l()?;
    let build = if has_long_version_code {
        env.call_method(&info, "getLongVersionCode", "()J", &[])?
            .j()?
    } else {
        i64::from(env.get_field(&info, "versionCode", "I")?.i()?)
    };
    let version = env
        .get_field(&info, "versionName", "Ljava/lang/String;")?
        .l()?;
    let version_name = if version.is_null() {
        None
    } else {
        Some(string(env, version)?)
    };
    let signers = if has_long_version_code {
        let signing_info = env
            .get_field(&info, "signingInfo", "Landroid/content/pm/SigningInfo;")?
            .l()?;
        env.call_method(
            signing_info,
            "getApkContentsSigners",
            "()[Landroid/content/pm/Signature;",
            &[],
        )?
        .l()?
    } else {
        env.get_field(&info, "signatures", "[Landroid/content/pm/Signature;")?
            .l()?
    };
    let signers = JObjectArray::from(signers);
    let mut signer_sha256 = Vec::new();
    for index in 0..env.get_array_length(&signers)? {
        let signer = env.get_object_array_element(&signers, index)?;
        let der = env.call_method(signer, "toByteArray", "()[B", &[])?.l()?;
        let der = env.convert_byte_array(JByteArray::from(der))?;
        signer_sha256.push(format!("{:x}", Sha256::digest(der)));
    }
    Ok(InstalledApp {
        package_name: string(env, package)?,
        version_name,
        build: u64::try_from(build).unwrap_or_default(),
        // This is the ABI of the loaded native library, not the device's preferred ABI.
        abi: match std::env::consts::ARCH {
            "aarch64" => ARM64_ABI,
            "arm" => "armeabi-v7a",
            "x86" => "x86",
            "x86_64" => "x86_64",
            arch => arch,
        },
        signer_sha256,
    })
}

fn string(env: &mut JNIEnv<'_>, object: JObject<'_>) -> JniResult<String> {
    let value = JString::from(object);
    let value = env.get_string(&value)?;
    Ok(value.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_installed_jbots_arm64_build_is_eligible() {
        let mut app = InstalledApp {
            package_name: PACKAGE_NAME.into(),
            version_name: Some("2.0.0".into()),
            build: (1 << 32) + 17,
            abi: ARM64_ABI,
            signer_sha256: vec![],
        };
        assert_eq!(app.update_build(), Some((1 << 32) + 17));
        app.abi = "x86_64";
        assert_eq!(app.update_build(), None);
        app.abi = ARM64_ABI;
        app.package_name = "com.example.mobile".into();
        assert_eq!(app.update_build(), None);
    }
}
