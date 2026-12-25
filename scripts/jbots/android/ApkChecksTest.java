package com.jbots.mobile;

import java.io.File;
import java.io.FileOutputStream;
import java.util.zip.ZipEntry;
import java.util.zip.ZipOutputStream;

/** Host-side checks; Android's PackageManager and installation UI require a device. */
final class ApkChecksTest {
    private static boolean eligible(String... paths) throws Exception {
        File file = new File("fixture.zip");
        try (ZipOutputStream zip = new ZipOutputStream(new FileOutputStream(file))) {
            for (String name : paths) {
                zip.putNextEntry(new ZipEntry(name));
                zip.write(1);
                zip.closeEntry();
            }
        }
        return ApkChecks.arm64Only(file);
    }

    public static void main(String[] args) throws Exception {
        String runner = "lib/arm64-v8a/libnsh.so";
        assert eligible("classes.dex", runner);
        assert !eligible("classes.dex");
        assert !eligible("lib/x86_64/libnsh.so");
        assert !eligible(runner, "lib/armeabi-v7a/libother.so");
        assert !eligible("lib/arm64-v8a/libother.so");
        byte[] digest = new byte[32];
        String zero = "00".repeat(32);
        assert ApkChecks.matches(zero, digest);
        digest[31] = (byte) 0xef;
        assert !ApkChecks.matches(zero, digest);
        assert ApkChecks.matches("00".repeat(31) + "ef", digest);
        assert !ApkChecks.matches("ef", digest);
    }
}
