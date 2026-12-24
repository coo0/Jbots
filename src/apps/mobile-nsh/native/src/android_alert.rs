//! JBots local alerts via Android notification channels (API 26+).

use jni::errors::{Error, Result};
use jni::objects::{JObject, JValue};
use jni::{JNIEnv, JavaVM};

const EXTRA: &str = "com.longbridge.nsh.NOTIFICATION";
const NOTIFICATION_ID: i32 = 1; // NSH Notifications.close(id) cancels (id, 1).
const FOREGROUND_TIMEOUT_MS: i64 = 2_000;
const IMPORTANCE_LOW: i32 = 2;
const IMPORTANCE_DEFAULT: i32 = 3;
const VISIBILITY_PRIVATE: i32 = 0;
const FLAG_ACTIVITY_SINGLE_TOP: i32 = 0x2000_0000;
const FLAG_UPDATE_CURRENT: i32 = 0x0800_0000;
const FLAG_IMMUTABLE: i32 = 0x0400_0000;

pub(crate) fn show(
    id: &str,
    title: &str,
    body: &str,
    sound: bool,
    vibration: bool,
    foreground: bool,
    channel_name: &str,
) -> bool {
    if id.is_empty() || (foreground && !sound && !vibration) {
        return false;
    }
    let Ok(android) = std::panic::catch_unwind(ndk_context::android_context) else {
        return false;
    };
    if android.context().is_null() {
        return false;
    }
    // SAFETY: NSH registers the process JVM and a process-lifetime global Context.
    let Ok(vm) = (unsafe { JavaVM::from_raw(android.vm().cast()) }) else {
        return false;
    };
    // Runs on a controller blocking worker, not the NSH engine or Android UI thread.
    let Ok(mut env) = vm.attach_current_thread() else {
        return false;
    };
    let result = env.with_local_frame(64, |env| {
        // SAFETY: copy NSH's live global reference to a local owned by this frame.
        let raw = unsafe {
            let jni = env.get_native_interface();
            ((**jni).NewLocalRef.expect("JNI NewLocalRef"))(jni, android.context().cast())
        };
        if raw.is_null() {
            return Ok(false);
        }
        // SAFETY: NewLocalRef returned a fresh reference on this thread.
        let context = unsafe { JObject::from_raw(raw) };
        if !env.is_instance_of(&context, "android/content/Context")? {
            return Ok(false);
        }
        post(
            env,
            &context,
            id,
            title,
            body,
            sound,
            vibration,
            foreground,
            channel_name,
        )
    });
    // Check even if a JNI call appeared to succeed or PushLocalFrame failed.
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
        log::warn!("Android phone alert: Java exception");
        return false;
    }
    match result {
        Ok(shown) => shown,
        Err(err) => {
            log::warn!("Android phone alert: {err}");
            false
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn post<'local>(
    env: &mut JNIEnv<'local>,
    context: &JObject<'local>,
    id: &str,
    title: &str,
    body: &str,
    sound: bool,
    vibration: bool,
    foreground: bool,
    channel_name: &str,
) -> Result<bool> {
    let sdk = env
        .get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?
        .i()?;
    if sdk < 26 {
        return Ok(false);
    }
    let service = env.new_string("notification")?;
    let manager = env
        .call_method(
            context,
            "getSystemService",
            "(Ljava/lang/String;)Ljava/lang/Object;",
            &[JValue::Object(&service)],
        )?
        .l()?;
    if manager.is_null()
        || !env
            .call_method(&manager, "areNotificationsEnabled", "()Z", &[])?
            .z()?
    {
        return Ok(false);
    }
    let key = match (sound, vibration) {
        (false, false) => "jbots.alerts.silent",
        (true, false) => "jbots.alerts.sound",
        (false, true) => "jbots.alerts.vibration",
        (true, true) => "jbots.alerts.sound_vibration",
    };
    let channel_id = env.new_string(key)?;
    let channel = |env: &mut JNIEnv<'local>| -> Result<JObject<'local>> {
        env.call_method(
            &manager,
            "getNotificationChannel",
            "(Ljava/lang/String;)Landroid/app/NotificationChannel;",
            &[JValue::Object(&channel_id)],
        )?
        .l()
    };
    let mut current = channel(env)?;
    if current.is_null() {
        // DEFAULT allows sound/vibration without requesting a heads-up banner.
        // LOW is silent on Android. Do not reconfigure existing channels.
        let importance = if sound || vibration {
            IMPORTANCE_DEFAULT
        } else {
            IMPORTANCE_LOW
        };
        let name = env.new_string(channel_name)?;
        let new_channel = env.new_object(
            "android/app/NotificationChannel",
            "(Ljava/lang/String;Ljava/lang/CharSequence;I)V",
            &[
                JValue::Object(&channel_id),
                JValue::Object(&name),
                JValue::Int(importance),
            ],
        )?;
        if !sound {
            env.call_method(
                &new_channel,
                "setSound",
                "(Landroid/net/Uri;Landroid/media/AudioAttributes;)V",
                &[
                    JValue::Object(&JObject::null()),
                    JValue::Object(&JObject::null()),
                ],
            )?;
        }
        env.call_method(
            &new_channel,
            "enableVibration",
            "(Z)V",
            &[JValue::Bool(vibration.into())],
        )?;
        env.call_method(
            &manager,
            "createNotificationChannel",
            "(Landroid/app/NotificationChannel;)V",
            &[JValue::Object(&new_channel)],
        )?;
        current = channel(env)?;
    }
    if current.is_null()
        || env
            .call_method(&current, "getImportance", "()I", &[])?
            .i()?
            <= 0
    {
        return Ok(false);
    }

    let app_info = env
        .call_method(
            context,
            "getApplicationInfo",
            "()Landroid/content/pm/ApplicationInfo;",
            &[],
        )?
        .l()?;
    let icon = env.get_field(&app_info, "icon", "I")?.i()?;
    if icon == 0 {
        return Ok(false);
    }
    let id = env.new_string(id)?;
    let Some(intent) = content_intent(env, context, &id, sdk)? else {
        return Ok(false);
    };
    let title = env.new_string(title)?;
    let body = env.new_string(body)?;
    let builder = env.new_object(
        "android/app/Notification$Builder",
        "(Landroid/content/Context;Ljava/lang/String;)V",
        &[JValue::Object(context), JValue::Object(&channel_id)],
    )?;
    for (method, signature, arg) in [
        (
            "setSmallIcon",
            "(I)Landroid/app/Notification$Builder;",
            JValue::Int(icon),
        ),
        (
            "setContentTitle",
            "(Ljava/lang/CharSequence;)Landroid/app/Notification$Builder;",
            JValue::Object(&title),
        ),
        (
            "setContentText",
            "(Ljava/lang/CharSequence;)Landroid/app/Notification$Builder;",
            JValue::Object(&body),
        ),
        (
            "setVisibility",
            "(I)Landroid/app/Notification$Builder;",
            JValue::Int(VISIBILITY_PRIVATE),
        ),
        (
            "setAutoCancel",
            "(Z)Landroid/app/Notification$Builder;",
            JValue::Bool(1),
        ),
        (
            "setContentIntent",
            "(Landroid/app/PendingIntent;)Landroid/app/Notification$Builder;",
            JValue::Object(&intent),
        ),
    ] {
        env.call_method(&builder, method, signature, &[arg])?;
    }
    if foreground {
        env.call_method(
            &builder,
            "setTimeoutAfter",
            "(J)Landroid/app/Notification$Builder;",
            &[JValue::Long(FOREGROUND_TIMEOUT_MS)],
        )?;
    }
    let notification = env
        .call_method(&builder, "build", "()Landroid/app/Notification;", &[])?
        .l()?;
    env.call_method(
        &manager,
        "notify",
        "(Ljava/lang/String;ILandroid/app/Notification;)V",
        &[
            JValue::Object(&id),
            JValue::Int(NOTIFICATION_ID),
            JValue::Object(&notification),
        ],
    )?;
    Ok(true)
}

fn content_intent<'local>(
    env: &mut JNIEnv<'local>,
    context: &JObject<'local>,
    id: &JObject<'local>,
    sdk: i32,
) -> Result<Option<JObject<'local>>> {
    let package = env
        .call_method(context, "getPackageName", "()Ljava/lang/String;", &[])?
        .l()?;
    let pm = env
        .call_method(
            context,
            "getPackageManager",
            "()Landroid/content/pm/PackageManager;",
            &[],
        )?
        .l()?;
    let launch = env
        .call_method(
            &pm,
            "getLaunchIntentForPackage",
            "(Ljava/lang/String;)Landroid/content/Intent;",
            &[JValue::Object(&package)],
        )?
        .l()?;
    if launch.is_null() {
        return Ok(None);
    }
    env.call_method(
        &launch,
        "addFlags",
        "(I)Landroid/content/Intent;",
        &[JValue::Int(FLAG_ACTIVITY_SINGLE_TOP)],
    )?;
    let extra = env.new_string(EXTRA)?;
    env.call_method(
        &launch,
        "putExtra",
        "(Ljava/lang/String;Ljava/lang/String;)Landroid/content/Intent;",
        &[JValue::Object(&extra), JValue::Object(id)],
    )?;
    // Extras do not participate in Intent.filterEquals. Use the full opaque ID,
    // not a hash. Before API 29 the explicit launch intent can use a category.
    let (method, identity) = if sdk >= 29 {
        ("setIdentifier", None)
    } else {
        // Prefix prevents collision with a category already on the launch intent.
        let prefix = env.new_string("com.jbots.mobile.alert.")?;
        let category = env
            .call_method(
                &prefix,
                "concat",
                "(Ljava/lang/String;)Ljava/lang/String;",
                &[JValue::Object(id)],
            )?
            .l()?;
        ("addCategory", Some(category))
    };
    env.call_method(
        &launch,
        method,
        "(Ljava/lang/String;)Landroid/content/Intent;",
        &[JValue::Object(identity.as_ref().unwrap_or(id))],
    )?;
    let pending = env
        .call_static_method(
            "android/app/PendingIntent",
            "getActivity",
            "(Landroid/content/Context;ILandroid/content/Intent;I)Landroid/app/PendingIntent;",
            &[
                JValue::Object(context),
                JValue::Int(0),
                JValue::Object(&launch),
                JValue::Int(FLAG_IMMUTABLE | FLAG_UPDATE_CURRENT),
            ],
        )?
        .l()?;
    if pending.is_null() {
        return Err(Error::NullPtr("PendingIntent.getActivity"));
    }
    Ok(Some(pending))
}
