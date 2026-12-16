package com.televault.app;

import android.app.job.JobInfo;
import android.app.job.JobParameters;
import android.app.job.JobScheduler;
import android.app.job.JobService;
import android.content.ComponentName;
import android.content.Context;
import android.content.SharedPreferences;
import android.os.PowerManager;

public class BackupJobService extends JobService {
    private static final int JOB_ID = 4201;
    private static final String PREF_NAME = "televault_bg";

    public static void schedule(Context ctx, int intervalMins, String uploadNetwork) {
        int mins = Math.max(1, Math.min(intervalMins, 1440));
        String net = uploadNetwork != null ? uploadNetwork : "wifi_and_mobile";

        SharedPreferences prefs = ctx.getSharedPreferences(PREF_NAME, MODE_PRIVATE);
        prefs.edit()
                .putBoolean("enabled", true)
                .putInt("interval_mins", mins)
                .putString("upload_network", net)
                .apply();

        JobScheduler js = (JobScheduler) ctx.getSystemService(Context.JOB_SCHEDULER_SERVICE);
        if (js == null) return;

        long delayMs = mins * 60_000L;
        long deadlineMs = (mins + 2L) * 60_000L;
        int reqNet = "wifi_only".equals(net)
                ? JobInfo.NETWORK_TYPE_UNMETERED
                : JobInfo.NETWORK_TYPE_ANY;

        JobInfo job = new JobInfo.Builder(JOB_ID, new ComponentName(ctx, BackupJobService.class))
                .setMinimumLatency(delayMs)
                .setOverrideDeadline(deadlineMs)
                .setRequiredNetworkType(reqNet)
                .setPersisted(true)
                .build();
        try {
            js.schedule(job);
        } catch (Throwable ignored) {}
    }

    public static void cancel(Context ctx) {
        SharedPreferences prefs = ctx.getSharedPreferences(PREF_NAME, MODE_PRIVATE);
        prefs.edit().putBoolean("enabled", false).apply();
        JobScheduler js = (JobScheduler) ctx.getSystemService(Context.JOB_SCHEDULER_SERVICE);
        if (js != null) {
            try {
                js.cancel(JOB_ID);
            } catch (Throwable ignored) {}
        }
    }

    public static void rescheduleFromPrefsIfEnabled(Context ctx) {
        SharedPreferences prefs = ctx.getSharedPreferences(PREF_NAME, MODE_PRIVATE);
        if (prefs.getBoolean("enabled", false)) {
            int mins = prefs.getInt("interval_mins", 5);
            String net = prefs.getString("upload_network", "wifi_and_mobile");
            schedule(ctx, mins, net);
        }
    }

    @Override
    public boolean onStartJob(JobParameters params) {
        new Thread(() -> {
            PowerManager.WakeLock wl = null;
            try {
                PowerManager pm = (PowerManager) getSystemService(Context.POWER_SERVICE);
                if (pm != null) {
                    wl = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "TeleVault:SilentSync");
                    wl.acquire(10 * 60_000L);
                }
                NativeBridge.ensureInitialized(getApplicationContext());
                NativeBridge.nativeRunBackupSyncBlocking();
            } catch (Throwable ignored) {
            } finally {
                rescheduleFromPrefsIfEnabled(getApplicationContext());
                if (wl != null && wl.isHeld()) {
                    try {
                        wl.release();
                    } catch (Throwable ignored) {}
                }
                jobFinished(params, false);
            }
        }).start();
        return true;
    }

    @Override
    public boolean onStopJob(JobParameters params) {
        return true;
    }
}
