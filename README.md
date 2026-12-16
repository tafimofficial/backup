# TeleVault — Rust-Powered Telegram Media Vault, Dual-Bot Auto-Backup & LocalSend APK

**TeleVault** is a fast, lightweight Android application (`~8.8 MB`, `minSdk 24` / Android 7.0+, `arm64-v8a` & `armeabi-v7a`) built with a **Rust core engine** (`grammers-client` pure-Rust MTProto, embedded Axum HTTP Byte-Range streamer, LocalSend v2 client/server, and automated backup queue) paired with a minimal native Android host.

---

## Key Features

- **Telegram MTProto Login**: Phone number + OTP + 2FA cloud password with persistent pure-Rust session storage.
- **Channel & Group Media Vault**: Browse all channels, groups, and Saved Messages with live search (`Search / Switch`).
- **Document-as-Media Rendering**: Images and videos uploaded as uncompressed Telegram files/documents (`.jpg`, `.png`, `.webp`, `.heic`, `.mp4`, `.mkv`, `.mov`, etc.) render directly in the **All Media / Photos / Videos** gallery (`DOC IMG` / `DOC VID`) with thumbnails, byte-range `<video>` streaming, and **left/right touch swipe**.
- **Dual-Bot Auto-Backup for Private Channels**:
  - **Bot #1 (Local Bot API Server)**: Connects to your self-hosted/Docker Telegram Bot API server (e.g., `http://192.168.1.50:8081`) for fast LAN uploads up to **2 GB**.
  - **Bot #2 (Cloud Direct)**: Connects directly to `https://api.telegram.org` when away from home or when the local server is offline (files `> 49 MB` are safely deferred until your local server is back online).
- **24/7 Silent Background Auto-Upload**: Checks every **5 minutes** via Android `JobScheduler` + `BootReceiver` with **zero persistent notifications**, configurable **Upload Network** (`Wi-Fi + Mobile Data`, `Wi-Fi Only`, `Mobile Data Only`), automatic `429 Too Many Requests` (`retry_after`) backoff, live **Remaining** upload count, and per-device **Local Backup Record** (`backup_state.json`) preserved across app updates (with one-tap **Export** / **Restore** in **Settings**).
- **Large LRU Media Cache**: Default **2 GB (`2048 MB`)** local thumbnail & media cache (configurable in **Settings → Storage, Cache & Diagnostics**).
- **LocalSend v2 & Built-in Phone LAN API**: Send Telegram media directly to LocalSend receivers on Wi-Fi, or enable the phone's built-in LAN upload/LocalSend API server (`:8787`) protected by an API key.

---

## Setup Guide: Where to Enter What (`কোথায় কী দেওয়া লাগবে`)

### 1. Telegram Account Login (For Browsing Channels / MTProto Backup)
- **Where**: Launch Screen (`1. Phone` → **Telegram API Credentials**) or **Settings → Telegram MTProto API Credentials**.
- **API ID** & **API Hash**: Create an app at [my.telegram.org/apps](https://my.telegram.org/apps) and paste your `api_id` and `api_hash`.
- **Phone Number**: Enter with country code (e.g. `+8801XXXXXXXXX`) → tap **Send Verification Code** → enter **OTP** → enter **2FA Password** (if enabled).
- **SOCKS5 Proxy URL (optional)**: `socks5://user:pass@host:1080` in **Settings**.

> **Tip**: If you only want automated backup using **Bot Token + Channel ID** without logging into a Telegram account, tap **"Auto-Backup with Bot Token & Local Server (Skip Login)"** on the launch screen.

---

### 2. Auto-Backup with Dual-Bot Setup (Local Server + Cloud Fallback)
Add both of your bots as **Administrators** (with post messages permission) to the same private Telegram channel, then configure them in **Backup → Upload Method (`Bot Token + Channel ID`)** or **Settings → Upload API & Bot Credentials**:

| Field | Where | What to Enter |
| :--- | :--- | :--- |
| **Upload Method / Active Provider** | Backup / Settings | Select **`Bot Token + Channel ID (Local / Bot API)`** |
| **Private Channel ID** | Backup / Settings | Channel ID like `-1001234567890` or `@channelusername` |
| **Bot Routing Mode** | Backup / Settings | **`Auto`** (recommended), `Local Bot API Only`, or `Cloud Bot Only` |
| **Bot #1 Token** | Backup / Settings | Token for the bot connected to your **Local Bot API Server** (handles up to 2 GB) |
| **Local Bot API Server URL** | Backup / Settings | e.g. `http://192.168.1.50:8081` — tap **Auto-Detect** to scan LAN ports `8081, 8082, 8080, 8000` |
| **Bot #2 Token (Cloud Direct)** | Backup / Settings | Token for your second bot on `https://api.telegram.org` (works anywhere without local server, `<= 49 MB`) |

Use **Test Local #1** and **Test Cloud #2** to verify both bots can access your private channel before starting backup.

#### How `Auto` Routing Decides Which Bot Uploads:
1. At the start of each sync cycle, TeleVault probes your **Local Bot API Server URL** (`750ms` timeout).
2. **Local Server Online** → Uploads via **Bot #1** (supports large videos up to 2 GB over LAN).
3. **Local Server Offline / Outside Home** → Automatically switches to **Bot #2** (`https://api.telegram.org`). Files larger than `49 MB` are **deferred** (never lost or marked failed) and automatically upload once the Local Server is reachable again.
4. Built-in `2.4s` upload pacing + automatic Telegram `429 retry_after` sleep prevent flood-wait failures.

---

### 3. 24/7 Silent Background & Upload Network
- **Where**: **Settings → 24/7 Background Auto-Upload** (and **Backup → Backup Rules**).
- **Background Auto-Upload (24/7)**: Toggle ON/OFF anytime from Settings.
- **Upload Network**: Choose **`Wi-Fi + Mobile Data`**, **`Wi-Fi Only`**, or **`Mobile Data Only`**.
- **Check Every (Min)**: Default `5` minutes (persisted across reboots via `JobScheduler` + `BootReceiver`).
- **Silent Background (Zero Notification)**: Enabled by default — runs silently without posting status bar notifications.
- **Allow Unrestricted 24/7 Background (Battery)**: Recommended one-tap setting on ColorOS/MIUI/OneUI/Android devices so the OS does not sleep the 5-minute background scheduler.

---

### 4. Custom Upload API, LocalSend & Built-in Phone LAN API
- **Custom HTTP Upload API** (**Settings → Upload API & Bot Credentials**):
  - `Custom Upload Endpoint URL`: Any HTTP endpoint accepting `multipart/form-data` (`file`, `filename`).
  - `Custom Upload API Key / Bearer Token`: Sent in `Authorization: Bearer <key>` and `X-API-Key: <key>`.
- **LocalSend Target** (**Settings → LocalSend & Local Share API**):
  - Tap **Scan Wi-Fi Devices** or manually set `Target Host / IP`, `Port` (`53317`), `Protocol` (`HTTPS` / `HTTP`), and optional `PIN / API Token`.
- **Built-in Phone Local API Server** (**Settings → LocalSend & Local Share API**):
  - Enable to listen on `http://<phone-ip>:8787` for `GET /api/v1/health`, `POST /api/v1/upload` (authenticated via `X-API-Key` or `Authorization: Bearer`), and LocalSend v2 receiver endpoints (`/api/localsend/v2/...`).

---

## Project Architecture

```
├── Cargo.toml                  # Rust crate (grammers, axum, tokio, reqwest+rustls, image, jni)
├── src/
│   ├── lib.rs                  # JNI entrypoints & Tokio runtime bootstrap
│   ├── config.rs               # Atomic persistent settings, backup state & ring-buffer logs
│   ├── session.rs              # Pure-Rust grammers_session::Session backed by JSON
│   ├── telegram.rs             # MTProto login (phone/OTP/2FA), dialogs, media & document classifier
│   ├── thumb.rs                # Bounded LRU thumbnail cache + image resize + MediaMetadataRetriever hook
│   ├── localsend.rs            # Dual-Bot router, LAN Bot API scanner, LocalSend v2 & phone LAN API server
│   ├── backup.rs               # 5-min silent sync queue, deduplication, pacing & network enforcement
│   ├── server.rs               # Embedded 127.0.0.1 HTTP Range streaming & UI server
│   └── android_bridge.rs       # Safe JNI calls to Android MediaStore, networking & JobScheduler
├── ui/                         # Zero-dependency dark mobile WebUI (included into Rust binary)
│   ├── index.html
│   ├── styles.css
│   └── app.js
└── android/                    # Minimal Java 17 Android host (zero Kotlin/AndroidX bloat)
    └── app/src/main/java/com/televault/app/
        ├── MainActivity.java
        ├── BackupJobService.java
        ├── BackupService.java
        ├── BootReceiver.java
        ├── MediaHelper.java
        └── NativeBridge.java
```

---

## Building From Source

### Prerequisites
- Rust toolchain with targets: `aarch64-linux-android`, `armv7-linux-androideabi`
- `cargo-ndk` (`cargo install cargo-ndk`)
- Android SDK + NDK + JDK 17/21 + Gradle 8.x

### Build Steps
```powershell
$env:ANDROID_NDK_HOME = "$env:LOCALAPPDATA\Android\Sdk\ndk\<ndk-version>"
cargo ndk -t arm64-v8a -t armeabi-v7a -P 24 -o "android\app\src\main\jniLibs" build --release
gradle -p android assembleRelease
```

The release APK is generated at `android/app/build/outputs/apk/release/app-release.apk`.
