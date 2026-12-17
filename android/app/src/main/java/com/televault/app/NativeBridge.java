package com.televault.app;

import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.os.Build;
import android.os.PowerManager;
import android.provider.Settings;

import org.json.JSONObject;

import java.lang.ref.WeakReference;

public final class NativeBridge {
    static {
        System.loadLibrary("televault_core");
    }

    private static NativeBridge instance;
    private static int serverPort = -1;
    private final Context appContext;
    private WeakReference<MainActivity> activityRef = new WeakReference<>(null);

    private NativeBridge(Context appContext) {
        this.appContext = appContext.getApplicationContext();
    }

    public static synchronized int ensureInitialized(Context ctx) {
        if (instance == null) {
            instance = new NativeBridge(ctx);
        }
        if (serverPort <= 0) {
            serverPort = nativeInit(
                    instance,
                    ctx.getFilesDir().getAbsolutePath(),
                    ctx.getCacheDir().getAbsolutePath(),
                    Build.MODEL != null ? Build.MODEL : "Android",
                    Build.VERSION.SDK_INT
            );
        }
        return serverPort;
    }

    public static void attachActivity(MainActivity act) {
        if (instance != null) {
            instance.activityRef = new WeakReference<>(act);
        }
    }

    public static native int nativeInit(
            NativeBridge bridge,
            String dataDir,
            String cacheDir,
            String deviceModel,
            int sdkInt
    );

    public static native String nativeGetAuthToken();
    public static native void nativeNotifyNewMedia();
    public static native void nativeTriggerBackupScan();
    public static native void nativeRunBackupSyncBlocking();
    public static native void nativeFlush();

    // ---- Called from Rust via JNI ----
    public String scanDeviceMedia(boolean includePhotos, boolean includeVideos) {
        return MediaHelper.scanDeviceMedia(appContext, includePhotos, includeVideos);
    }

    public String scanDeviceMediaExtended(
            boolean includePhotos,
            boolean includeVideos,
            boolean includeAudio,
            boolean includeDocs
    ) {
        return MediaHelper.scanDeviceMediaExtended(
                appContext, includePhotos, includeVideos, includeAudio, includeDocs);
    }

    public String getNetworkType() {
        return MediaHelper.getNetworkType(appContext);
    }

    public boolean isWifiConnected() {
        return MediaHelper.isWifiConnected(appContext);
    }

    public String getLocalIpAddress() {
        return MediaHelper.getLocalIpAddress();
    }

    public String getDeviceStatusJson() {
        try {
            JSONObject obj = new JSONObject();
            obj.put("has_media", MediaHelper.hasMediaPermission(appContext));
            obj.put("has_notifications", MediaHelper.hasNotificationPermission(appContext));
            obj.put("has_all_files", MediaHelper.hasAllFilesAccess(appContext));
            obj.put("sdk_int", Build.VERSION.SDK_INT);
            obj.put("wifi_connected", MediaHelper.isWifiConnected(appContext));
            obj.put("local_ip", MediaHelper.getLocalIpAddress());
            return obj.toString();
        } catch (Throwable t) {
            return "{}";
        }
    }

    public void requestPermissions() {
        MainActivity act = activityRef.get();
        if (act != null) {
            act.runOnUiThread(act::requestAppPermissions);
        }
    }

    public void requestAllFilesAccess() {
        MainActivity act = activityRef.get();
        if (act != null) {
            act.runOnUiThread(act::openAllFilesAccessSettings);
        }
    }

    public void requestBatteryUnrestricted() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M) return;
        try {
            PowerManager pm = (PowerManager) appContext.getSystemService(Context.POWER_SERVICE);
            if (pm != null && pm.isIgnoringBatteryOptimizations(appContext.getPackageName())) {
                return;
            }
            Intent intent = new Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS);
            intent.setData(Uri.parse("package:" + appContext.getPackageName()));
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            appContext.startActivity(intent);
        } catch (Throwable ignored) {}
    }

    public void setBackupServiceState(
            boolean enabled,
            String statusText,
            int intervalMins,
            String uploadNetwork,
            boolean silent
    ) {
        try {
            Intent svcIntent = new Intent(appContext, BackupService.class);
            if (enabled) {
                BackupJobService.schedule(appContext, intervalMins, uploadNetwork);
                if (silent) {
                    // Silent 24/7 mode: zero notification! Stop foreground service if previously running.
                    appContext.stopService(svcIntent);
                } else {
                    svcIntent.setAction(BackupService.ACTION_START);
                    svcIntent.putExtra(BackupService.EXTRA_STATUS, statusText);
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                        appContext.startForegroundService(svcIntent);
                    } else {
                        appContext.startService(svcIntent);
                    }
                }
            } else {
                BackupJobService.cancel(appContext);
                svcIntent.setAction(BackupService.ACTION_STOP);
                appContext.stopService(svcIntent);
            }
        } catch (Throwable ignored) {}
    }

    public byte[] extractVideoThumbnail(String url, String token) {
        return MediaHelper.extractVideoThumbnail(url, token);
    }

    public String saveToPublicStorage(String localPath, String fileName, String mimeType, String kind) {
        return MediaHelper.saveToPublicStorage(appContext, localPath, fileName, mimeType, kind);
    }

    public String listLocalFiles(String dirPath, String query) {
        return MediaHelper.listLocalFiles(appContext, dirPath, query);
    }

    public String localFileAction(String action, String srcPath, String targetArg) {
        return MediaHelper.localFileAction(appContext, action, srcPath, targetArg);
    }

    public String analyzeStorage() {
        return MediaHelper.analyzeStorage(appContext);
    }

    public byte[] decodeLocalImageJpeg(String path, int maxDim) {
        return MediaHelper.decodeLocalImageJpeg(path, maxDim);
    }

    public String scanLocalFaces(String scannedJson, int maxNewPhotos) {
        return MediaHelper.scanLocalFaces(appContext, scannedJson, maxNewPhotos);
    }
}
