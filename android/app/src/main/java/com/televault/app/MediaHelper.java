package com.televault.app;

import android.Manifest;
import android.content.ContentResolver;
import android.content.ContentUris;
import android.content.ContentValues;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.database.Cursor;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.PointF;
import android.media.FaceDetector;
import android.media.MediaMetadataRetriever;
import android.media.MediaScannerConnection;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.NetworkInfo;
import android.net.Uri;
import android.os.Build;
import android.os.Environment;
import android.os.StatFs;
import android.provider.MediaStore;
import android.webkit.MimeTypeMap;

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
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.Comparator;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;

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

    public static boolean hasAllFilesAccess(Context ctx) {
        if (Build.VERSION.SDK_INT >= 30) {
            return Environment.isExternalStorageManager();
        }
        return hasMediaPermission(ctx);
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
        return scanDeviceMediaExtended(ctx, includePhotos, includeVideos, false, false);
    }

    public static String scanDeviceMediaExtended(
            Context ctx,
            boolean includePhotos,
            boolean includeVideos,
            boolean includeAudio,
            boolean includeDocs
    ) {
        return scanDeviceMediaInternal(ctx, includePhotos, includeVideos, includeAudio, includeDocs, false);
    }

    private static String scanDeviceMediaInternal(
            Context ctx,
            boolean includePhotos,
            boolean includeVideos,
            boolean includeAudio,
            boolean includeDocs,
            boolean metadataOnly
    ) {
        JSONArray arr = new JSONArray();
        if (!hasMediaPermission(ctx) && !hasAllFilesAccess(ctx)) {
            return arr.toString();
        }
        ContentResolver cr = ctx.getContentResolver();
        if (includePhotos) {
            queryMediaCollection(ctx, cr, MediaStore.Images.Media.EXTERNAL_CONTENT_URI, "photo", arr, 5000, metadataOnly);
        }
        if (includeVideos) {
            queryMediaCollection(ctx, cr, MediaStore.Video.Media.EXTERNAL_CONTENT_URI, "video", arr, 2000, metadataOnly);
        }
        if (includeAudio) {
            queryMediaCollection(ctx, cr, MediaStore.Audio.Media.EXTERNAL_CONTENT_URI, "audio", arr, 2000, metadataOnly);
        }
        if (includeDocs) {
            scanDocumentFiles(ctx, arr, 1500);
        }
        return arr.toString();
    }

    private static void scanDocumentFiles(Context ctx, JSONArray out, int maxItems) {
        File extRoot = Environment.getExternalStorageDirectory();
        File[] roots = new File[]{
                new File(extRoot, "Documents"),
                new File(extRoot, "Download"),
                new File(extRoot, "Downloads")
        };
        HashSet<String> seen = new HashSet<>();
        int count = 0;
        for (File r : roots) {
            if (!r.exists() || !r.isDirectory()) continue;
            File[] list = r.listFiles();
            if (list == null) continue;
            for (File f : list) {
                if (count >= maxItems) break;
                if (!f.isFile() || !f.canRead() || f.length() <= 0) continue;
                String abs = f.getAbsolutePath();
                if (seen.contains(abs)) continue;
                seen.add(abs);
                String mime = guessMime(f.getName());
                if (mime.startsWith("image/") || mime.startsWith("video/") || mime.startsWith("audio/")) continue;
                try {
                    JSONObject obj = new JSONObject();
                    obj.put("id", Math.abs((long) abs.hashCode()));
                    obj.put("path", abs);
                    obj.put("name", f.getName());
                    obj.put("mime", mime);
                    obj.put("size", f.length());
                    obj.put("date_modified", f.lastModified() / 1000L);
                    obj.put("kind", "file");
                    obj.put("bucket", r.getName());
                    obj.put("width", 0);
                    obj.put("height", 0);
                    obj.put("duration_ms", 0);
                    out.put(obj);
                    count++;
                } catch (Throwable ignored) {}
            }
        }
    }

    private static String guessMime(String name) {
        int dot = name.lastIndexOf('.');
        if (dot >= 0 && dot + 1 < name.length()) {
            String ext = name.substring(dot + 1).toLowerCase();
            String m = MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext);
            if (m != null && !m.isEmpty()) return m;
            if ("heic".equals(ext) || "heif".equals(ext)) return "image/heic";
            if ("apk".equals(ext)) return "application/vnd.android.package-archive";
            if ("7z".equals(ext)) return "application/x-7z-compressed";
            if ("mkv".equals(ext)) return "video/x-matroska";
        }
        return "application/octet-stream";
    }

    private static void queryMediaCollection(
            Context ctx,
            ContentResolver cr,
            Uri collectionUri,
            String kind,
            JSONArray out,
            int maxItems,
            boolean metadataOnly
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
                    if (!f.canRead() && !metadataOnly) {
                        usablePath = materializeContentUri(ctx, cr, ContentUris.withAppendedId(collectionUri, id), id, name);
                    }
                } else if (!metadataOnly) {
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

    // ---------- LOCAL FILE MANAGER, CLEANER, SHARE, HEIC PREVIEW & FACE DETECTOR ----------

    public static String listLocalFiles(Context ctx, String dirPath, String query) {
        try {
            File extRoot = Environment.getExternalStorageDirectory();
            String rootStr = extRoot.getAbsolutePath();
            File target = (dirPath == null || dirPath.trim().isEmpty()) ? extRoot : new File(dirPath);
            if (!target.exists() || !target.isDirectory()) {
                target = extRoot;
            }
            String curPath = target.getAbsolutePath();
            File parent = target.getParentFile();
            String parentPath = (parent != null && curPath.length() > rootStr.length()) ? parent.getAbsolutePath() : "";

            boolean allAccess = hasAllFilesAccess(ctx);
            JSONArray entries = new JSONArray();
            String q = query == null ? "" : query.trim().toLowerCase();

            File[] rawList = target.listFiles();
            if (rawList != null && rawList.length > 0) {
                List<File> items = new ArrayList<>(Arrays.asList(rawList));
                Collections.sort(items, (a, b) -> {
                    if (a.isDirectory() != b.isDirectory()) return a.isDirectory() ? -1 : 1;
                    return a.getName().compareToIgnoreCase(b.getName());
                });
                int limit = 450;
                for (File f : items) {
                    String name = f.getName();
                    if (name.startsWith(".")) continue;
                    if (!q.isEmpty() && !name.toLowerCase().contains(q)) continue;
                    if (entries.length() >= limit) break;
                    JSONObject o = new JSONObject();
                    o.put("name", name);
                    o.put("path", f.getAbsolutePath());
                    o.put("is_dir", f.isDirectory());
                    o.put("size", f.isDirectory() ? 0L : f.length());
                    o.put("modified", f.lastModified() / 1000L);
                    String mime = f.isDirectory() ? "inode/directory" : guessMime(name);
                    o.put("mime", mime);
                    o.put("kind", f.isDirectory() ? "dir" : classifyLocalKind(name, mime));
                    entries.put(o);
                }
            } else if (curPath.equals(rootStr)) {
                // Scoped storage fallback folders so user can browse even without All-Files permission
                String[] defaults = new String[]{"DCIM", "Pictures", "Movies", "Download", "Documents", "Music"};
                for (String sub : defaults) {
                    File d = new File(extRoot, sub);
                    if (!d.exists()) continue;
                    if (!q.isEmpty() && !sub.toLowerCase().contains(q)) continue;
                    JSONObject o = new JSONObject();
                    o.put("name", sub);
                    o.put("path", d.getAbsolutePath());
                    o.put("is_dir", true);
                    o.put("size", 0L);
                    o.put("modified", d.lastModified() / 1000L);
                    o.put("mime", "inode/directory");
                    o.put("kind", "dir");
                    entries.put(o);
                }
            } else if (entries.length() == 0 && hasMediaPermission(ctx)) {
                // Populate from MediaStore if directory wasn't directly listable under Scoped Storage
                String folderName = target.getName().toLowerCase();
                JSONArray mediaArr = new JSONArray();
                ContentResolver cr = ctx.getContentResolver();
                if ("dcim".equals(folderName) || "pictures".equals(folderName)) {
                    queryMediaCollection(ctx, cr, MediaStore.Images.Media.EXTERNAL_CONTENT_URI, "image", mediaArr, 400, true);
                } else if ("movies".equals(folderName)) {
                    queryMediaCollection(ctx, cr, MediaStore.Video.Media.EXTERNAL_CONTENT_URI, "video", mediaArr, 300, true);
                } else if ("music".equals(folderName)) {
                    queryMediaCollection(ctx, cr, MediaStore.Audio.Media.EXTERNAL_CONTENT_URI, "audio", mediaArr, 300, true);
                }
                for (int i = 0; i < mediaArr.length(); i++) {
                    JSONObject m = mediaArr.getJSONObject(i);
                    String name = m.optString("name");
                    if (!q.isEmpty() && !name.toLowerCase().contains(q)) continue;
                    JSONObject o = new JSONObject();
                    o.put("name", name);
                    o.put("path", m.optString("path"));
                    o.put("is_dir", false);
                    o.put("size", m.optLong("size"));
                    o.put("modified", m.optLong("date_modified"));
                    String mime = m.optString("mime", guessMime(name));
                    o.put("mime", mime);
                    o.put("kind", classifyLocalKind(name, mime));
                    entries.put(o);
                }
            }

            JSONObject res = new JSONObject();
            res.put("ok", true);
            res.put("current_path", curPath);
            res.put("parent_path", parentPath);
            res.put("root_path", rootStr);
            res.put("has_all_files", allAccess);
            res.put("entries", entries);
            return res.toString();
        } catch (Throwable t) {
            return "{\"ok\":false,\"error\":" + JSONObject.quote(String.valueOf(t.getMessage())) + "}";
        }
    }

    private static String classifyLocalKind(String name, String mime) {
        String low = name.toLowerCase();
        if (mime.startsWith("image/") || low.endsWith(".jpg") || low.endsWith(".jpeg") || low.endsWith(".png") || low.endsWith(".webp") || low.endsWith(".gif") || low.endsWith(".heic") || low.endsWith(".heif")) {
            return "image";
        }
        if (mime.startsWith("video/") || low.endsWith(".mp4") || low.endsWith(".mkv") || low.endsWith(".mov") || low.endsWith(".webm")) {
            return "video";
        }
        if (mime.startsWith("audio/") || low.endsWith(".mp3") || low.endsWith(".m4a") || low.endsWith(".ogg") || low.endsWith(".flac") || low.endsWith(".wav")) {
            return "audio";
        }
        if (low.endsWith(".zip") || low.endsWith(".tar") || low.endsWith(".7z") || low.endsWith(".rar") || low.endsWith(".gz")) {
            return "archive";
        }
        if (low.endsWith(".apk")) return "apk";
        return "file";
    }

    public static String localFileAction(Context ctx, String action, String srcPath, String targetArg) {
        try {
            File src = new File(srcPath);
            if ("mkdir".equals(action)) {
                File dir = (targetArg != null && !targetArg.trim().isEmpty())
                        ? new File(src, targetArg.trim())
                        : src;
                if (dir.exists() || dir.mkdirs()) return "OK:" + dir.getAbsolutePath();
                return "ERR:Cannot create folder (check All Files permission)";
            }
            if (!src.exists()) return "ERR:File not found";

            if ("rename".equals(action)) {
                if (targetArg == null || targetArg.trim().isEmpty()) return "ERR:Missing new name";
                File dst = new File(src.getParentFile(), targetArg.trim());
                if (src.renameTo(dst)) return "OK:" + dst.getAbsolutePath();
                return "ERR:Rename failed (enable All Files access for storage edits)";
            }
            if ("copy".equals(action) || "move".equals(action)) {
                if (targetArg == null || targetArg.trim().isEmpty()) return "ERR:Missing destination";
                File dstDir = new File(targetArg);
                File dst = dstDir.isDirectory() ? new File(dstDir, src.getName()) : dstDir;
                if ("move".equals(action) && src.renameTo(dst)) {
                    return "OK:" + dst.getAbsolutePath();
                }
                if (src.isDirectory()) return "ERR:Folder copy not supported; select files";
                try (InputStream in = new FileInputStream(src);
                     OutputStream out = new FileOutputStream(dst)) {
                    byte[] buf = new byte[65536];
                    int n;
                    while ((n = in.read(buf)) > 0) out.write(buf, 0, n);
                }
                if ("move".equals(action)) {
                    deleteFileOrMedia(ctx, src);
                }
                return "OK:" + dst.getAbsolutePath();
            }
            if ("delete".equals(action)) {
                if (deleteFileOrMedia(ctx, src)) {
                    return "OK:deleted";
                }
                return "ERR:Delete denied by Android Scoped Storage (grant All Files Access in Phone Files tab)";
            }
            if ("share".equals(action)) {
                final Uri[] holder = new Uri[1];
                final java.util.concurrent.CountDownLatch latch = new java.util.concurrent.CountDownLatch(1);
                String mime = guessMime(src.getName());
                MediaScannerConnection.scanFile(
                        ctx,
                        new String[]{src.getAbsolutePath()},
                        new String[]{mime},
                        (p, u) -> {
                            holder[0] = u;
                            latch.countDown();
                        }
                );
                try {
                    latch.await(3, java.util.concurrent.TimeUnit.SECONDS);
                } catch (InterruptedException ignored) {}
                Uri uri = holder[0];
                if (uri == null) return "ERR:Cannot create share URI for this file type";
                Intent share = new Intent(Intent.ACTION_SEND);
                share.setType(mime);
                share.putExtra(Intent.EXTRA_STREAM, uri);
                share.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_ACTIVITY_NEW_TASK);
                Intent chooser = Intent.createChooser(share, "Share " + src.getName());
                chooser.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
                ctx.startActivity(chooser);
                return "OK:shared";
            }
            return "ERR:Unknown action";
        } catch (Throwable t) {
            return "ERR:" + t.getMessage();
        }
    }

    private static boolean deleteFileOrMedia(Context ctx, File file) {
        if (file.isDirectory()) {
            File[] kids = file.listFiles();
            if (kids != null) {
                for (File k : kids) deleteFileOrMedia(ctx, k);
            }
            return file.delete();
        }
        if (file.delete()) {
            try {
                MediaScannerConnection.scanFile(ctx, new String[]{file.getAbsolutePath()}, null, null);
            } catch (Throwable ignored) {}
            return true;
        }
        // Fallback via MediaStore delete for photos/videos on Android 10+
        try {
            ContentResolver cr = ctx.getContentResolver();
            Uri[] cols = new Uri[]{
                    MediaStore.Images.Media.EXTERNAL_CONTENT_URI,
                    MediaStore.Video.Media.EXTERNAL_CONTENT_URI,
                    MediaStore.Audio.Media.EXTERNAL_CONTENT_URI,
                    MediaStore.Files.getContentUri("external")
            };
            for (Uri u : cols) {
                int rows = cr.delete(u, MediaStore.MediaColumns.DATA + "=?", new String[]{file.getAbsolutePath()});
                if (rows > 0) return true;
            }
        } catch (Throwable ignored) {}
        return false;
    }

    public static String analyzeStorage(Context ctx) {
        try {
            StatFs stat = new StatFs(Environment.getExternalStorageDirectory().getPath());
            long totalBytes = stat.getTotalBytes();
            long freeBytes = stat.getAvailableBytes();

            long imgBytes = 0, vidBytes = 0, audBytes = 0, docBytes = 0, archBytes = 0, apkBytes = 0;
            int imgCount = 0, vidCount = 0, audCount = 0, docCount = 0, archCount = 0, apkCount = 0;
            List<JSONObject> largeList = new ArrayList<>();
            JSONArray dupCandidates = new JSONArray();

            JSONArray mediaArr = new JSONArray(scanDeviceMediaInternal(ctx, true, true, true, true, true));
            for (int i = 0; i < mediaArr.length(); i++) {
                JSONObject o = mediaArr.getJSONObject(i);
                long sz = o.optLong("size", 0);
                String name = o.optString("name", "");
                String kind = o.optString("kind", "");
                String lkind = classifyLocalKind(name, o.optString("mime", ""));
                if ("photo".equals(kind)) { imgBytes += sz; imgCount++; }
                else if ("video".equals(kind)) { vidBytes += sz; vidCount++; }
                else if ("audio".equals(kind)) { audBytes += sz; audCount++; }
                else if ("archive".equals(lkind)) { archBytes += sz; archCount++; }
                else if ("apk".equals(lkind)) { apkBytes += sz; apkCount++; }
                else { docBytes += sz; docCount++; }

                if (sz >= 20L * 1024L * 1024L) {
                    largeList.add(o);
                }
                if (dupCandidates.length() < 1500 && sz > 4096) {
                    dupCandidates.put(o);
                }
            }
            Collections.sort(largeList, (a, b) -> Long.compare(b.optLong("size"), a.optLong("size")));
            JSONArray largeArr = new JSONArray();
            for (int i = 0; i < Math.min(40, largeList.size()); i++) largeArr.put(largeList.get(i));

            JSONObject out = new JSONObject();
            out.put("ok", true);
            out.put("total_bytes", totalBytes);
            out.put("free_bytes", freeBytes);
            out.put("has_all_files", hasAllFilesAccess(ctx));
            out.put("images_bytes", imgBytes); out.put("images_count", imgCount);
            out.put("videos_bytes", vidBytes); out.put("videos_count", vidCount);
            out.put("audio_bytes", audBytes); out.put("audio_count", audCount);
            out.put("docs_bytes", docBytes); out.put("docs_count", docCount);
            out.put("archives_bytes", archBytes); out.put("archives_count", archCount);
            out.put("apk_bytes", apkBytes); out.put("apk_count", apkCount);
            out.put("large_files", largeArr);
            out.put("candidates", dupCandidates);
            return out.toString();
        } catch (Throwable t) {
            return "{\"ok\":false,\"error\":" + JSONObject.quote(String.valueOf(t.getMessage())) + "}";
        }
    }

    public static byte[] decodeLocalImageJpeg(String path, int maxDim) {
        try {
            BitmapFactory.Options opts = new BitmapFactory.Options();
            opts.inJustDecodeBounds = true;
            BitmapFactory.decodeFile(path, opts);
            if (opts.outWidth <= 0 || opts.outHeight <= 0) return null;
            int sample = 1;
            int largest = Math.max(opts.outWidth, opts.outHeight);
            while (largest / sample > maxDim * 2) sample *= 2;
            BitmapFactory.Options dec = new BitmapFactory.Options();
            dec.inSampleSize = sample;
            Bitmap bmp = BitmapFactory.decodeFile(path, dec);
            if (bmp == null) return null;
            Bitmap outBmp = bmp;
            if (Math.max(bmp.getWidth(), bmp.getHeight()) > maxDim) {
                float r = Math.min((float) maxDim / bmp.getWidth(), (float) maxDim / bmp.getHeight());
                outBmp = Bitmap.createScaledBitmap(bmp, Math.max(1, Math.round(bmp.getWidth() * r)), Math.max(1, Math.round(bmp.getHeight() * r)), true);
            }
            ByteArrayOutputStream baos = new ByteArrayOutputStream();
            outBmp.compress(Bitmap.CompressFormat.JPEG, 82, baos);
            if (outBmp != bmp) outBmp.recycle();
            bmp.recycle();
            return baos.toByteArray();
        } catch (Throwable t) {
            return null;
        }
    }

    public static String scanLocalFaces(Context ctx, String scannedPathsJson, int maxNewPhotos) {
        JSONArray out = new JSONArray();
        if (!hasMediaPermission(ctx)) return out.toString();
        try {
            HashSet<String> skip = new HashSet<>();
            if (scannedPathsJson != null && !scannedPathsJson.isEmpty()) {
                JSONArray arr = new JSONArray(scannedPathsJson);
                for (int i = 0; i < arr.length(); i++) skip.add(arr.optString(i));
            }
            JSONArray photos = new JSONArray();
            queryMediaCollection(ctx, ctx.getContentResolver(), MediaStore.Images.Media.EXTERNAL_CONTENT_URI, "photo", photos, 1500, true);

            int checked = 0;
            for (int i = 0; i < photos.length() && checked < maxNewPhotos; i++) {
                String path = photos.getJSONObject(i).optString("path");
                if (path.isEmpty() || skip.contains(path)) continue;
                checked++;

                BitmapFactory.Options opts = new BitmapFactory.Options();
                opts.inJustDecodeBounds = true;
                BitmapFactory.decodeFile(path, opts);
                if (opts.outWidth <= 0 || opts.outHeight <= 0) continue;
                int sample = 1;
                int maxSide = Math.max(opts.outWidth, opts.outHeight);
                while (maxSide / sample > 260) sample *= 2;
                BitmapFactory.Options dec = new BitmapFactory.Options();
                dec.inSampleSize = sample;
                dec.inPreferredConfig = Bitmap.Config.RGB_565;
                Bitmap bmp = BitmapFactory.decodeFile(path, dec);
                if (bmp == null) continue;
                if (bmp.getWidth() < 40 || bmp.getHeight() < 40) { bmp.recycle(); continue; }
                // FaceDetector requires even width
                Bitmap evenBmp = (bmp.getWidth() % 2 == 1)
                        ? Bitmap.createBitmap(bmp, 0, 0, bmp.getWidth() - 1, bmp.getHeight())
                        : bmp;
                if (evenBmp != bmp) bmp.recycle();

                FaceDetector detector = new FaceDetector(evenBmp.getWidth(), evenBmp.getHeight(), 3);
                FaceDetector.Face[] faces = new FaceDetector.Face[3];
                int found = detector.findFaces(evenBmp, faces);
                for (int fi = 0; fi < found; fi++) {
                    FaceDetector.Face f = faces[fi];
                    if (f == null || f.confidence() < 0.45f) continue;
                    PointF mid = new PointF();
                    f.getMidPoint(mid);
                    float eye = Math.max(8f, f.eyesDistance());
                    int left = Math.max(0, Math.round(mid.x - eye * 1.0f));
                    int top = Math.max(0, Math.round(mid.y - eye * 0.7f));
                    int right = Math.min(evenBmp.getWidth(), Math.round(mid.x + eye * 1.0f));
                    int bottom = Math.min(evenBmp.getHeight(), Math.round(mid.y + eye * 1.4f));
                    if (right - left < 12 || bottom - top < 12) continue;

                    Bitmap crop = Bitmap.createBitmap(evenBmp, left, top, right - left, bottom - top);
                    Bitmap small = Bitmap.createScaledBitmap(crop, 8, 8, true);
                    crop.recycle();
                    JSONArray vec = new JSONArray();
                    double mean = 0;
                    double[] lums = new double[64];
                    for (int y = 0; y < 8; y++) {
                        for (int x = 0; x < 8; x++) {
                            int px = small.getPixel(x, y);
                            double lum = (0.299 * ((px >> 16) & 0xff) + 0.587 * ((px >> 8) & 0xff) + 0.114 * (px & 0xff));
                            lums[y * 8 + x] = lum;
                            mean += lum;
                        }
                    }
                    mean /= 64.0;
                    for (int k = 0; k < 64; k++) vec.put(lums[k] - mean);
                    small.recycle();

                    JSONObject rec = new JSONObject();
                    rec.put("path", path);
                    rec.put("vec", vec);
                    out.put(rec);
                }
                evenBmp.recycle();
            }
        } catch (Throwable ignored) {}
        return out.toString();
    }
}
