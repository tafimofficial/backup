package com.televault.app;

import android.Manifest;
import android.content.ContentResolver;
import android.content.ContentUris;
import android.content.ContentValues;
import android.content.Context;
import android.content.pm.PackageManager;
import android.database.Cursor;
import android.graphics.Bitmap;
import android.media.MediaMetadataRetriever;
import android.media.MediaScannerConnection;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.NetworkInfo;
import android.net.Uri;
import android.os.Build;
import android.os.Environment;
import android.provider.MediaStore;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.Inet4Address;
import java.net.InetAddress;
import java.net.NetworkInterface;
import java.util.Collections;
import java.util.HashMap;

public final class MediaHelper {

    private MediaHelper() {}

    public static boolean hasMediaPermission(Context ctx) {
        if (Build.VERSION.SDK_INT >= 33) {
            boolean img = ctx.checkSelfPermission(Manifest.permission.READ_MEDIA_IMAGES) == PackageManager.PERMISSION_GRANTED;
            boolean vid = ctx.checkSelfPermission(Manifest.permission.READ_MEDIA_VIDEO) == PackageManager.PERMISSION_GRANTED;
            boolean partial = Build.VERSION.SDK_INT >= 34 &&
                    ctx.checkSelfPermission("android.permission.READ_MEDIA_VISUAL_USER_SELECTED") == PackageManager.PERMISSION_GRANTED;
            return img || vid || partial;
        }
        return ctx.checkSelfPermission(Manifest.permission.READ_EXTERNAL_STORAGE) == PackageManager.PERMISSION_GRANTED;
    }

    public static boolean hasNotificationPermission(Context ctx) {
        if (Build.VERSION.SDK_INT >= 33) {
            return ctx.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED;
        }
        return true;
    }

    public static String getNetworkType(Context ctx) {
        try {
            ConnectivityManager cm = (ConnectivityManager) ctx.getSystemService(Context.CONNECTIVITY_SERVICE);
            if (cm == null) return "none";
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                Network net = cm.getActiveNetwork();
                if (net == null) return "none";
                NetworkCapabilities caps = cm.getNetworkCapabilities(net);
                if (caps == null) return "none";
                if (caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) return "wifi";
                if (caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)) return "mobile";
                if (caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)) return "other";
                return "none";
            } else {
                NetworkInfo info = cm.getActiveNetworkInfo();
                if (info == null || !info.isConnected()) return "none";
                if (info.getType() == ConnectivityManager.TYPE_WIFI) return "wifi";
                if (info.getType() == ConnectivityManager.TYPE_MOBILE) return "mobile";
                return "other";
            }
        } catch (Throwable t) {
            return "none";
        }
    }

    public static boolean isWifiConnected(Context ctx) {
        return "wifi".equals(getNetworkType(ctx));
    }

    public static String getLocalIpAddress() {
        try {
            for (NetworkInterface nif : Collections.list(NetworkInterface.getNetworkInterfaces())) {
                if (!nif.isUp() || nif.isLoopback()) continue;
                for (InetAddress addr : Collections.list(nif.getInetAddresses())) {
                    if (addr instanceof Inet4Address && !addr.isLoopbackAddress() && addr.isSiteLocalAddress()) {
                        return addr.getHostAddress();
                    }
                }
            }
        } catch (Throwable ignored) {}
        return "127.0.0.1";
    }

    public static String scanDeviceMedia(Context ctx, boolean includePhotos, boolean includeVideos) {
        JSONArray arr = new JSONArray();
        if (!hasMediaPermission(ctx)) {
            return arr.toString();
        }
        ContentResolver cr = ctx.getContentResolver();
        if (includePhotos) {
            queryMediaCollection(ctx, cr, MediaStore.Images.Media.EXTERNAL_CONTENT_URI, "photo", arr, 5000);
        }
        if (includeVideos) {
            queryMediaCollection(ctx, cr, MediaStore.Video.Media.EXTERNAL_CONTENT_URI, "video", arr, 2000);
        }
        return arr.toString();
    }

    private static void queryMediaCollection(
            Context ctx,
            ContentResolver cr,
            Uri collectionUri,
            String kind,
            JSONArray out,
            int maxItems
    ) {
        String[] projection;
        if ("video".equals(kind)) {
            projection = new String[]{
                    MediaStore.MediaColumns._ID,
                    MediaStore.MediaColumns.DISPLAY_NAME,
                    MediaStore.MediaColumns.MIME_TYPE,
                    MediaStore.MediaColumns.SIZE,
                    MediaStore.MediaColumns.DATE_MODIFIED,
                    MediaStore.MediaColumns.DATA,
                    MediaStore.MediaColumns.WIDTH,
                    MediaStore.MediaColumns.HEIGHT,
                    MediaStore.Video.VideoColumns.DURATION
            };
        } else {
            projection = new String[]{
                    MediaStore.MediaColumns._ID,
                    MediaStore.MediaColumns.DISPLAY_NAME,
                    MediaStore.MediaColumns.MIME_TYPE,
                    MediaStore.MediaColumns.SIZE,
                    MediaStore.MediaColumns.DATE_MODIFIED,
                    MediaStore.MediaColumns.DATA,
                    MediaStore.MediaColumns.WIDTH,
                    MediaStore.MediaColumns.HEIGHT
            };
        }

        String sortOrder = MediaStore.MediaColumns.DATE_MODIFIED + " DESC";
        try (Cursor c = cr.query(collectionUri, projection, null, null, sortOrder)) {
            if (c == null) return;
            int idIdx = c.getColumnIndexOrThrow(MediaStore.MediaColumns._ID);
            int nameIdx = c.getColumnIndex(MediaStore.MediaColumns.DISPLAY_NAME);
            int mimeIdx = c.getColumnIndex(MediaStore.MediaColumns.MIME_TYPE);
            int sizeIdx = c.getColumnIndex(MediaStore.MediaColumns.SIZE);
            int dateIdx = c.getColumnIndex(MediaStore.MediaColumns.DATE_MODIFIED);
            int dataIdx = c.getColumnIndex(MediaStore.MediaColumns.DATA);
            int wIdx = c.getColumnIndex(MediaStore.MediaColumns.WIDTH);
            int hIdx = c.getColumnIndex(MediaStore.MediaColumns.HEIGHT);
            int durIdx = "video".equals(kind) ? c.getColumnIndex(MediaStore.Video.VideoColumns.DURATION) : -1;

            int count = 0;
            while (c.moveToNext() && count < maxItems) {
                long id = c.getLong(idIdx);
                String name = nameIdx >= 0 ? c.getString(nameIdx) : ("media_" + id);
                if (name == null || name.isEmpty()) name = "media_" + id;
                String mime = mimeIdx >= 0 ? c.getString(mimeIdx) : "";
                if (mime == null) mime = "";
                long size = sizeIdx >= 0 ? c.getLong(sizeIdx) : 0L;
                long dateMod = dateIdx >= 0 ? c.getLong(dateIdx) : 0L;
                String rawPath = dataIdx >= 0 ? c.getString(dataIdx) : null;
                int width = wIdx >= 0 ? c.getInt(wIdx) : 0;
                int height = hIdx >= 0 ? c.getInt(hIdx) : 0;
                long dur = durIdx >= 0 ? c.getLong(durIdx) : 0L;

                if (size <= 0) continue;

                String bucket = "";
                String usablePath = rawPath;
                if (rawPath != null && !rawPath.isEmpty()) {
                    File f = new File(rawPath);
                    File parent = f.getParentFile();
                    if (parent != null) bucket = parent.getName();
                    if (!f.canRead()) {
                        usablePath = materializeContentUri(ctx, cr, ContentUris.withAppendedId(collectionUri, id), id, name);
                    }
                } else {
                    usablePath = materializeContentUri(ctx, cr, ContentUris.withAppendedId(collectionUri, id), id, name);
                }

                if (usablePath == null || usablePath.isEmpty()) continue;

                JSONObject obj = new JSONObject();
                obj.put("id", id);
                obj.put("path", usablePath);
                obj.put("name", name);
                obj.put("mime", mime);
                obj.put("size", size);
                obj.put("date_modified", dateMod);
                obj.put("kind", kind);
                obj.put("bucket", bucket);
                obj.put("width", width);
                obj.put("height", height);
                obj.put("duration_ms", dur);
                out.put(obj);
                count++;
            }
        } catch (Throwable ignored) {}
    }

    private static String materializeContentUri(Context ctx, ContentResolver cr, Uri uri, long id, String name) {
        try {
            File tmp = new File(ctx.getCacheDir(), "upload_uri_" + id + "_" + name.replaceAll("[^a-zA-Z0-9._-]", "_"));
            if (tmp.exists() && tmp.length() > 0) {
                return tmp.getAbsolutePath();
            }
            try (InputStream in = cr.openInputStream(uri);
                 OutputStream out = new FileOutputStream(tmp)) {
                if (in == null) return null;
                byte[] buf = new byte[65536];
                int n;
                while ((n = in.read(buf)) > 0) {
                    out.write(buf, 0, n);
                }
            }
            return tmp.getAbsolutePath();
        } catch (Throwable t) {
            return null;
        }
    }

    public static byte[] extractVideoThumbnail(String url, String token) {
        MediaMetadataRetriever mmr = new MediaMetadataRetriever();
        Bitmap bmp = null;
        Bitmap scaled = null;
        try {
            HashMap<String, String> headers = new HashMap<>();
            if (token != null && !token.isEmpty()) {
                headers.put("X-Vault-Token", token);
            }
            mmr.setDataSource(url, headers);
            bmp = mmr.getFrameAtTime(1_000_000L, MediaMetadataRetriever.OPTION_CLOSEST_SYNC);
            if (bmp == null) {
                bmp = mmr.getFrameAtTime(0L);
            }
            if (bmp == null) return null;

            int w = bmp.getWidth();
            int h = bmp.getHeight();
            int maxDim = 360;
            if (w > maxDim || h > maxDim) {
                float ratio = Math.min((float) maxDim / w, (float) maxDim / h);
                int nw = Math.max(1, Math.round(w * ratio));
                int nh = Math.max(1, Math.round(h * ratio));
                scaled = Bitmap.createScaledBitmap(bmp, nw, nh, true);
            } else {
                scaled = bmp;
            }
            ByteArrayOutputStream baos = new ByteArrayOutputStream();
            scaled.compress(Bitmap.CompressFormat.JPEG, 76, baos);
            return baos.toByteArray();
        } catch (Throwable t) {
            return null;
        } finally {
            if (scaled != null && scaled != bmp) {
                scaled.recycle();
            }
            if (bmp != null) {
                bmp.recycle();
            }
            try {
                mmr.release();
            } catch (Throwable ignored) {}
        }
    }

    public static String saveToPublicStorage(Context ctx, String localPath, String fileName, String mimeType, String kind) {
        File src = new File(localPath);
        if (!src.exists()) {
            return "ERR:Source file missing";
        }
        String safeMime = (mimeType == null || mimeType.isEmpty()) ? "application/octet-stream" : mimeType;

        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                ContentResolver cr = ctx.getContentResolver();
                ContentValues cv = new ContentValues();
                cv.put(MediaStore.MediaColumns.DISPLAY_NAME, fileName);
                cv.put(MediaStore.MediaColumns.MIME_TYPE, safeMime);
                cv.put(MediaStore.MediaColumns.IS_PENDING, 1);

                Uri collection;
                String relPath;
                if ("image".equals(kind)) {
                    collection = MediaStore.Images.Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY);
                    relPath = Environment.DIRECTORY_PICTURES + "/TeleVault";
                } else if ("video".equals(kind)) {
                    collection = MediaStore.Video.Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY);
                    relPath = Environment.DIRECTORY_MOVIES + "/TeleVault";
                } else {
                    collection = MediaStore.Downloads.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY);
                    relPath = Environment.DIRECTORY_DOWNLOADS + "/TeleVault";
                }
                cv.put(MediaStore.MediaColumns.RELATIVE_PATH, relPath);

                Uri itemUri = cr.insert(collection, cv);
                if (itemUri == null) {
                    return "ERR:MediaStore insert returned null";
                }
                try (InputStream in = new FileInputStream(src);
                     OutputStream out = cr.openOutputStream(itemUri)) {
                    if (out == null) return "ERR:Cannot open MediaStore output";
                    byte[] buf = new byte[65536];
                    int n;
                    while ((n = in.read(buf)) > 0) {
                        out.write(buf, 0, n);
                    }
                }
                cv.clear();
                cv.put(MediaStore.MediaColumns.IS_PENDING, 0);
                cr.update(itemUri, cv, null, null);
                return relPath + "/" + fileName;
            } else {
                String baseType = Environment.DIRECTORY_DOWNLOADS;
                if ("image".equals(kind)) baseType = Environment.DIRECTORY_PICTURES;
                else if ("video".equals(kind)) baseType = Environment.DIRECTORY_MOVIES;

                File dir = new File(Environment.getExternalStoragePublicDirectory(baseType), "TeleVault");
                if (!dir.exists()) dir.mkdirs();
                File dst = new File(dir, fileName);
                try (InputStream in = new FileInputStream(src);
                     OutputStream out = new FileOutputStream(dst)) {
                    byte[] buf = new byte[65536];
                    int n;
                    while ((n = in.read(buf)) > 0) {
                        out.write(buf, 0, n);
                    }
                }
                MediaScannerConnection.scanFile(ctx, new String[]{dst.getAbsolutePath()}, new String[]{safeMime}, null);
                return dst.getAbsolutePath();
            }
        } catch (Throwable t) {
            return "ERR:" + t.getMessage();
        }
    }
}
