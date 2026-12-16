package com.televault.app;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.database.ContentObserver;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.provider.MediaStore;

public class BackupService extends Service {
    public static final String ACTION_START = "com.televault.app.START_BACKUP";
    public static final String ACTION_STOP = "com.televault.app.STOP_BACKUP";
    public static final String EXTRA_STATUS = "status";
    private static final String CHANNEL_ID = "televault_backup";
    private static final int NOTIF_ID = 1042;

    private Handler handler;
    private ContentObserver mediaObserver;
    private final Runnable notifyRustRunnable = NativeBridge::nativeNotifyNewMedia;
    private final Runnable periodicScanRunnable = new Runnable() {
        @Override
        public void run() {
            NativeBridge.nativeTriggerBackupScan();
            if (handler != null) {
                handler.postDelayed(this, 90_000L);
            }
        }
    };

    @Override
    public void onCreate() {
        super.onCreate();
        NativeBridge.ensureInitialized(getApplicationContext());
        createChannel();
        handler = new Handler(Looper.getMainLooper());

        mediaObserver = new ContentObserver(handler) {
            @Override
            public void onChange(boolean selfChange) {
                handler.removeCallbacks(notifyRustRunnable);
                handler.postDelayed(notifyRustRunnable, 2000L);
            }
        };

        try {
            getContentResolver().registerContentObserver(
                    MediaStore.Images.Media.EXTERNAL_CONTENT_URI, true, mediaObserver);
            getContentResolver().registerContentObserver(
                    MediaStore.Video.Media.EXTERNAL_CONTENT_URI, true, mediaObserver);
        } catch (Throwable ignored) {}

        handler.postDelayed(periodicScanRunnable, 30_000L);
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent != null && ACTION_STOP.equals(intent.getAction())) {
            stopForeground(true);
            stopSelf();
            return START_NOT_STICKY;
        }
        String status = intent != null ? intent.getStringExtra(EXTRA_STATUS) : null;
        if (status == null || status.isEmpty()) {
            status = "Auto-Backup monitoring photos & videos";
        }
        Notification notif = buildNotification(status);
        if (Build.VERSION.SDK_INT >= 29) {
            startForeground(NOTIF_ID, notif, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC);
        } else {
            startForeground(NOTIF_ID, notif);
        }
        return START_STICKY;
    }

    @Override
    public void onDestroy() {
        if (handler != null) {
            handler.removeCallbacksAndMessages(null);
        }
        if (mediaObserver != null) {
            try {
                getContentResolver().unregisterContentObserver(mediaObserver);
            } catch (Throwable ignored) {}
        }
        NativeBridge.nativeFlush();
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    private void createChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            NotificationChannel ch = new NotificationChannel(
                    CHANNEL_ID,
                    "TeleVault Auto-Backup",
                    NotificationManager.IMPORTANCE_LOW
            );
            ch.setDescription("Background photo and video backup to Telegram");
            ch.setShowBadge(false);
            NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
            if (nm != null) {
                nm.createNotificationChannel(ch);
            }
        }
    }

    private Notification buildNotification(String statusText) {
        Intent openIntent = new Intent(this, MainActivity.class);
        int piFlags = PendingIntent.FLAG_UPDATE_CURRENT;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            piFlags |= PendingIntent.FLAG_IMMUTABLE;
        }
        PendingIntent pi = PendingIntent.getActivity(this, 0, openIntent, piFlags);

        Notification.Builder b = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O
                ? new Notification.Builder(this, CHANNEL_ID)
                : new Notification.Builder(this);

        return b.setContentTitle("TeleVault Auto-Backup")
                .setContentText(statusText)
                .setSmallIcon(R.drawable.ic_launcher)
                .setOngoing(true)
                .setContentIntent(pi)
                .build();
    }
}
