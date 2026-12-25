package com.jbots.mobile;

import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.PackageInfo;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageManager;
import android.content.pm.Signature;
import android.net.Uri;
import android.os.Build;
import android.provider.Settings;
import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.io.OutputStream;
import java.security.MessageDigest;
import java.util.Enumeration;
import java.util.UUID;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.zip.ZipEntry;
import java.util.zip.ZipFile;

/** Called only on a native blocking worker with the signed package guard held. */
public final class UpdateInstaller {
    private static final int READY = 0, PERMISSION = 1, SUBMITTED = 2;
    private static final int PACKAGE = -1, SIGNATURE = -2, CANCELLED = -3, STORAGE = -4, FAILED = -5;

    @SuppressWarnings("deprecation")
    public static int prepare(Context owner, String path, String version, long build,
                              String signer, String digest, boolean install) throws Exception {
        Context context = owner.getApplicationContext();
        PackageManager manager = context.getPackageManager();
        File apk = new File(path);
        boolean modern = Build.VERSION.SDK_INT >= 28;
        PackageInfo info = manager.getPackageArchiveInfo(path, modern
                ? PackageManager.GET_SIGNING_CERTIFICATES : PackageManager.GET_SIGNATURES);
        if (info == null || !context.getPackageName().equals(info.packageName)
                || !version.equals(info.versionName)
                || build != (modern ? info.getLongVersionCode() : info.versionCode)
                || !ApkChecks.arm64Only(apk)) return PACKAGE;
        if (modern && info.signingInfo == null) return SIGNATURE;
        Signature[] keys = modern ? info.signingInfo.getApkContentsSigners() : info.signatures;
        if (keys == null || keys.length != 1 || keys[0] == null || !ApkChecks.matches(signer,
                MessageDigest.getInstance("SHA-256").digest(keys[0].toByteArray()))) return SIGNATURE;
        if (!install) return READY;
        if (!manager.canRequestPackageInstalls()) {
            context.startActivity(new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                    Uri.parse("package:" + context.getPackageName())).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            // No automatic continuation from Settings: the next explicit attempt revalidates.
            return PERMISSION;
        }
        PackageInstaller installer = manager.getPackageInstaller();
        // Recover an interrupted copy or a confirmation whose process was killed.
        for (PackageInstaller.SessionInfo prior : installer.getMySessions()) {
            if (context.getPackageName().equals(prior.getAppPackageName())) {
                installer.abandonSession(prior.getSessionId());
            }
        }
        PackageInstaller.SessionParams params = new PackageInstaller.SessionParams(
                PackageInstaller.SessionParams.MODE_FULL_INSTALL);
        params.setAppPackageName(context.getPackageName());
        params.setSize(apk.length());
        if (Build.VERSION.SDK_INT >= 31) {
            params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_REQUIRED);
        }
        int id;
        try {
            id = installer.createSession(params);
        } catch (IOException e) {
            return STORAGE;
        }
        int result = FAILED;
        try (PackageInstaller.Session session = installer.openSession(id)) {
            MessageDigest copied = MessageDigest.getInstance("SHA-256");
            try (FileInputStream input = new FileInputStream(apk);
                 OutputStream output = session.openWrite("base.apk", 0, apk.length())) {
                byte[] buffer = new byte[128 * 1024];
                for (int n; (n = input.read(buffer)) != -1;) {
                    output.write(buffer, 0, n);
                    copied.update(buffer, 0, n);
                }
                session.fsync(output);
            }
            if (!ApkChecks.matches(digest, copied.digest())) return PACKAGE;
            result = confirm(context, session, id);
            return result;
        } catch (IOException e) {
            return STORAGE;
        } finally {
            if (result != SUBMITTED) {
                try { installer.abandonSession(id); }
                catch (SecurityException ignored) { /* Already discarded by the system. */ }
            }
        }
    }

    private static int confirm(Context context, PackageInstaller.Session session, int id)
            throws InterruptedException {
        String action = context.getPackageName() + ".INSTALL." + UUID.randomUUID();
        Result receiver = new Result(id);
        if (Build.VERSION.SDK_INT >= 33) {
            context.registerReceiver(receiver, new IntentFilter(action), Context.RECEIVER_NOT_EXPORTED);
        } else {
            // NSH declares this signature permission for the JBots application only.
            context.registerReceiver(receiver, new IntentFilter(action),
                    context.getPackageName() + ".DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION", null);
        }
        try {
            // Android must fill in status and the system-owned confirmation intent.
            PendingIntent callback = PendingIntent.getBroadcast(context, id,
                    new Intent(action).setPackage(context.getPackageName()),
                    Build.VERSION.SDK_INT >= 31 ? PendingIntent.FLAG_MUTABLE : 0);
            try {
                session.commit(callback.getIntentSender());
                return receiver.done.await(5, TimeUnit.MINUTES) ? receiver.result : CANCELLED;
            } finally {
                callback.cancel();
            }
        } finally {
            context.unregisterReceiver(receiver);
        }
    }

    private static final class Result extends BroadcastReceiver {
        final CountDownLatch done = new CountDownLatch(1);
        final int id;
        int result = FAILED;

        Result(int id) { this.id = id; }

        @Override public void onReceive(Context context, Intent data) {
            if (data.getIntExtra(PackageInstaller.EXTRA_SESSION_ID, -1) != id) return;
            switch (data.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
                case PackageInstaller.STATUS_PENDING_USER_ACTION:
                    Intent prompt = data.getParcelableExtra(Intent.EXTRA_INTENT);
                    if (prompt != null) {
                        try {
                            context.startActivity(prompt.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
                            return;
                        } catch (RuntimeException ignored) { /* Cannot show the system prompt. */ }
                    }
                    break;
                case PackageInstaller.STATUS_SUCCESS: result = SUBMITTED; break;
                case PackageInstaller.STATUS_FAILURE_ABORTED: result = CANCELLED; break;
                case PackageInstaller.STATUS_FAILURE_STORAGE: result = STORAGE; break;
            }
            done.countDown();
        }
    }
}

final class ApkChecks {
    static boolean arm64Only(File apk) throws IOException {
        try (ZipFile zip = new ZipFile(apk)) {
            boolean runner = false;
            for (Enumeration<? extends ZipEntry> entries = zip.entries(); entries.hasMoreElements();) {
                ZipEntry entry = entries.nextElement();
                String name = entry.getName();
                if (!name.startsWith("lib/") || entry.isDirectory()) continue;
                if (!name.startsWith("lib/arm64-v8a/")) return false;
                if (name.equals("lib/arm64-v8a/libnsh.so")) {
                    if (runner || entry.getSize() <= 0) return false;
                    runner = true;
                }
            }
            return runner;
        }
    }

    static boolean matches(String expected, byte[] digest) {
        if (digest.length != 32 || expected.length() != 64) return false;
        for (int i = 0; i < digest.length; i++) {
            if (Character.forDigit((digest[i] & 0xff) >>> 4, 16) != expected.charAt(i * 2)
                    || Character.forDigit(digest[i] & 15, 16) != expected.charAt(i * 2 + 1)) return false;
        }
        return true;
    }
}
