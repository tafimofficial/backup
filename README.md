# TeleVault — Rust-Powered Telegram Cloud Drive, Private Vault, Auto-Backup & LocalSend (Android + Windows)

> **100% Pure-Rust Core Engine • Zero Ads • Zero Paywall • Android APK (`minSdk 24+`) & Native Windows Setup Installer (`.exe` with Built-in Uninstaller)**

**TeleVault** turns your own Telegram account (or Telegram Bots + Local Bot API Server) into a fast, private, cross-platform Cloud Drive, Timeline Media Gallery, Password-Locked AES-256 Vault, Local File Manager, Storage Cleaner, and 24/7 Auto-Backup solution.

---

## English Guide

### Key Features (Android & Windows Desktop)
- **Phone-First Telegram MTProto Login & Instant Auto-Backup**: Sign in using **Phone Number + OTP + 2FA Cloud Password**. Pure-Rust session (`session.json` + `me.json`) persists cleanly across app closes and restarts without logging out, and **Auto-Backup begins immediately via MTProto** (defaulting to Saved Messages or your selected channel)—no Bot Token, Local Server, or extra credentials required unless you optionally add them later! Optional custom `api_id`/`api_hash` can be configured once on the device or baked in at compile time (`TELEVAULT_API_ID` / `TELEVAULT_API_HASH`).
- **Channel & Group Media Timeline (`Channels` & `Media`)**:
  - Browse all Channels, Groups, and Saved Messages with live search, **`Target ✓` / `Use Backup`** 1-tap target toggle, and **`+ Drive`** 1-tap folder linking.
  - **Document-as-Media Rendering**: Images & videos sent as uncompressed files/documents (`.jpg`, `.png`, `.webp`, `.heic`, `.mp4`, `.mkv`, `.mov`, etc.) render inside the gallery (`DOC IMG` / `DOC VID`) with thumbnails, byte-range streaming, built-in **Audio Player**, **HEIC preview**, **Left/Right Touch Swipe & Arrow Keys**, **★ Starred** favorites, and **Timeline (Month/Year) / Grid / List** views.
  - **On-Device People (Face Grouping)**: Runs **100% locally offline** on Android (`android.media.FaceDetector`) and Windows to group portrait faces cleanly without sending any photo or biometric data to external servers.
- **Cloud Folders & Drag-and-Drop Drive (`Drive → Cloud Folders`)**:
  - Unlimited color-coded folders and nested subfolders, solo **Private Telegram Group** creation, or linking existing channels/groups.
  - **Recursive Folder & Multi-File Drag & Drop** on **Windows Desktop (`TeleVault.exe`)** and Browser: drop single files, multiple files, or nested folders directly onto the window to automatically recreate the folder tree in Cloud Drive.
- **Client-Side Encrypted Private Vault (`Drive → Private Vault`)**:
  - Password-protected Vault encrypting files locally in streaming **AES-256-GCM** (`PBKDF2-HMAC-SHA256`, 1 MB AEAD chunks) *before* uploading to Telegram (`*.tvenc`).
- **Large File Auto-Split & Zero-Disk >2 GB Video Streaming**:
  - Oversized files exceeding your split threshold (default `1900 MB` for Telegram `2 GB` limit, or e.g. `45 MB` for direct Cloud Bot) automatically split into `.part001`, `.part002`… + `.tvmanifest.json`.
  - **Live Virtual Multi-Part HTTP Range Streaming**: Stream and seek (`206 Partial Content`) **>2 GB / 4 GB / 10 GB** single or split videos directly in **Channels → Media** and **Cloud Drive** without downloading or filling your `2 GB` cache first.
- **Local File Manager, ZIP Tools & Storage Cleaner (`Drive → Phone Files / Cleaner`)**:
  - Full file browser (**Phone** `/sdcard` & `MediaStore` + optional All-Files Access; **Windows** `This PC` drives & libraries), rename, copy, move, delete, share / reveal in Explorer.
  - **Pure-Rust ZIP Support**: Inspect archive contents, extract safely, or ZIP selected files/folders.
  - **Storage Analyzer & Cleaner**: Category size breakdown bar, Large Files (`>20 MB`), Exact Duplicate Files finder, and **Free Up Space (Already Backed Up)** to safely reclaim local storage for verified uploaded items. Works offline without Telegram login.
- **24/7 Auto-Backup + Per-File JSON Cloud Receipts + Folder Selection (`Backup`)**:
  - **Per-File Cloud JSON Receipts (`*.tvbackup.json`) & 1-Click Channel Backfill**: Every uploaded file creates a companion `.tvbackup.json` receipt (`dedup_key` + `quick_hash`). Need to index files uploaded *before* TeleVault? Tap **Scan Channel Media & Upload 1 JSON** once to catalog every photo, video, audio, and file in that channel into `TeleVault_Channel_Manifest_<chat_id>.tvbackup.json` so logging in on any device resumes ONLY missing files.
  - **Distinct Windows Desktop Workstation UI (`TeleVault-Setup-v1.3.3.exe`)**: Dedicated PC 2-column Auth Hero, 2-Pane **Channels + Peer Inspector**, 2-Column **Mission Control Backup Dashboard**, **2-Column Settings Bento Grid**, and Wide Desktop Gallery—visually tailored for Windows rather than a stretched phone UI.
  - **Folder-Level Backup Control (`Include / Exclude`)**: Switch between **All Folders except Excluded** (auto-backup new folders while skipping toggled-off ones) and **Only Selected Folders**, with live folder item counts & sizes, search, quick **Exclude Screenshots** / **Include All** presets, and custom folder paths (`D:\MyPhotos\*` on Windows) or keyword rules.
  - **MTProto**, **Bot Token + Channel ID (Dual-Bot: Local Bot API Server up to 2 GB + Direct Cloud Bot #2 fallback)**, or **Custom HTTP API**.
  - **Live Remaining Count** (`Uploaded`, `Remaining`, `Total Data`, `Failed`), Whole-Phone Preset (Photos, Videos, Audio, Documents/APKs), Auto-Split option, Network filter (`Wi-Fi + Mobile Data`, `Wi-Fi Only`, `Mobile Data Only`), silent 5-minute Android `JobScheduler` + `BootReceiver` (zero notifications).
  - **Per-Device Local Record**: Uploaded history (`backup_state.json`) stays locally on each phone/PC across new app builds so already uploaded files never re-upload, plus one-tap **Export** (`Download/TeleVault/TeleVault_Backup_Record.json`) and **Restore**.
- **Themes, LocalSend v2 & Cross-Device LAN Web Portal (`Settings`)**:
  - 3 Themes (**Dark Midnight**, **Clean Light**, **Silver Glass**) + **2 GB (`2048 MB`)** default LRU cache budget.
  - Send to **LocalSend** devices on Wi-Fi or turn on **Cross-Device Web Portal** (`http://<device-ip>:8787/?key=...`) to browse, drag-drop folders/files, and download from any browser on your LAN.

---

### Setup Guide (`Where to Enter What`)

| Setting / Feature | Where in App | What to Enter / Do |
| :--- | :--- | :--- |
| **Telegram Login** | Launch Screen | Enter **Phone Number** (e.g. `+8801XXXXXXXXX`) → OTP → 2FA (if enabled). Expand **Optional: Custom API ID / Hash** once if not baked into build (`my.telegram.org`). |
| **1-Tap Backup Channel** | **Channels** Tab | Tap **`Use Backup`** on any channel/group/Saved Messages (changes to **`Target ✓`**). |
| **Dual-Bot (2 Bots in Private Channel)** | **Backup** or **Settings** | Select **`Bot Token + Channel ID`**, enter Private Channel ID (`-100...`), **Bot #1 Token** (Local Server up to `2 GB`), tap **Auto-Detect** for Docker/LAN Server URL, and add **Bot #2 Token** (Cloud direct `<=49 MB`). Set Routing to **`Auto`**. |
| **Cross-Device Cloud JSON Sync** | **Backup** Tab | Enabled by default (`Upload JSON Receipt per File`). Tap **Scan Channel Media & Upload 1 JSON** once for already-uploaded channel history, or **Sync Cloud JSONs** on a new device. |
| **Folder Include / Exclude** | **Backup → Backup Rules** | Choose **All Folders except Excluded** or **Only Selected Folders**, toggle individual folders (`Camera`, `Screenshots`, `WhatsApp Images`, etc.), or add custom PC/Phone folder paths, then tap **Apply Backup Settings**. |
| **Local Upload History Backup** | **Settings → Storage** | Tap **Export** to save `TeleVault_Backup_Record.json` in Downloads; tap **Restore** on a fresh install/device to avoid re-uploading. |
| **Cross-Device Browser Portal** | **Settings → LocalSend & LAN** | Toggle **Cross-Device Web Portal** ON → open the shown `http://<ip>:8787/?key=...` URL on any PC/tablet on the same Wi-Fi. |

---

## বাংলায় বিস্তারিত গাইড (`Bangla Guide`)

### নতুন ও মূল ফিচারসমূহ (Android + Windows PC)
- **সহজ লগইন, স্থায়ী সেশন ও লগইন করলেই অটো-ব্যাকআপ শুরু**: শুধু **Phone Number + OTP + 2FA** দিয়ে লগইন করলেই আলাদা কোনো বট টোকেন বা Local Server ছাড়াই সরাসরি **MTProto** দিয়ে ব্যাকআপ শুরু হয়ে যাবে (ডিফল্ট Saved Messages বা আপনার নির্বাচিত চ্যানেলে); বাকি ক্রেডেনশিয়াল চাইলে পরে যোগ করবেন, না চাইলে দরকার নেই। একবার API ID/Hash সেভ করলে (বা বিল্ডের সময় `TELEVAULT_API_ID` সেট করা থাকলে) পরবর্তীতে শুধু ফোন নম্বর দিয়েই লগইন হবে এবং অ্যাপ বন্ধ করলেও লগআউট হবে না (`session.json` ও `me.json` সংরক্ষিত থাকে)।
- **১-ট্যাপ চ্যানেল সিলেক্ট ও Drive লিংক (`Channels`)**:
  - **`Use Backup` (`Target ✓`)**: চাপলেই চ্যানেলটি অটো-ব্যাকআপের টার্গেট হিসেবে সেট হয়ে যাবে।
  - **`+ Drive`**: চাপলে ওই চ্যানেল/গ্রুপটি **Cloud Drive**-এ ফোল্ডার হিসেবে লিংক হবে।
  - **`Media`**: চ্যানেলের সব ছবি, ভিডিও, অডিও ও ডকুমেন্ট হিসেবে পাঠানো মিডিয়া (`DOC IMG` / `DOC VID`) টাইমলাইন/গ্রিড/লিস্ট আকারে দেখাবে।
- **Windows Desktop Native Workstation + Drag & Drop (`TeleVault-Setup-v1.3.3.exe`)**:
  - সম্পূর্ণ Rust-এ তৈরি উইন্ডোজ ডেস্কটপ অ্যাপ ও **নেটিভ ইনস্টলার** (বিল্ট-ইন **`Uninstall.exe`** সহ; পোর্টেবল নয়)। ফোনের কপি নয়—পিসির জন্য আলাদা **২-কলাম ডেস্কটপ ওয়ার্কস্টেশন UI** (২-প্যান Channel Inspector, ২-কলাম Backup Mission Control, ২-কলাম Settings Bento Grid ও ওয়াইড গ্যালারি)।
  - উইন্ডোজ অ্যাপের যেকোনো জায়গায় **একসাথে একাধিক ফাইল, পুরো ফোল্ডার বা নেস্টেড সাব-ফোল্ডার** ড্র্যাগ করে ছেড়ে দিলে অরিজিনাল ফোল্ডার স্ট্রাকচার সহ সরাসরি ক্লাউডে আপলোড হয়ে যাবে।
- **Cloud Folders ও Private Encrypted Vault (`Drive`)**:
  - কালার-কোডেড ফোল্ডার, সাব-ফোল্ডার ও সোলো **Private Telegram Group** তৈরি করা যাবে।
  - **AES-256 Private Vault**: ভল্ট পাসওয়ার্ড দিয়ে ফাইল আপলোড করার আগে ফোনে/পিসিতেই **AES-256-GCM** দিয়ে এনক্রিপ্ট হয়ে টেলিগ্রামে যাবে।
- **বড় ফাইল Auto-Split ও ২ GB+ লাইভ ভিডিও স্ট্রিমিং**:
  - টেলিগ্রামের `2 GB` (বা Cloud Bot-এর `~45 MB`) লিমিটের চেয়ে বড় ফাইল অটোমেটিক `.part001`, `.part002`… আকারে ভাগ হয়ে আপলোড হবে।
  - **জিরো-ডিস্ক Virtual HTTP Range স্ট্রিমিং**: ২ GB, ৪ GB বা আরও বড় **সিঙ্গেল অথবা স্প্লিট (.part001/.part002...) ভিডিও** ডাউনলোড ছাড়াই **Channels → Media** এবং **Cloud Drive** থেকে সরাসরি লাইভ প্লে ও সামনে-পেছনে টেনে (seek) দেখা যাবে।
- **Timeline Gallery, Audio Player, HEIC, Starred & People (`Media`)**:
  - **Timeline (মাস অনুযায়ী)** / **Grid** / **List** ভিউ, সার্চ, সর্ট, **Audio Player**, **HEIC প্রিভিউ**, ডানে/বামে সুইপ, **★ Starred**, এবং সম্পূর্ণ অফলাইনে ফোনের ফটো থেকে **👤 People (Face Grouping)**।
- **Phone/PC File Manager, ZIP & Storage Cleaner (`Drive → Phone Files / Cleaner`)**:
  - অফলাইনেও ফাইল ব্রাউজ, রিনেম, কপি, ডিলিট, **ZIP দেখা/এক্সট্র্যাক্ট/তৈরি**, **Duplicate Finder**, **Large Files**, এবং আগে ব্যাকআপ হওয়া ছবি/ভিডিও নিরাপদে ডিলিট করে ফোনের জায়গা খালি করা (**Free Up Space**)।
- **প্রতি ফাইলের বিপরীতে JSON ও পুরোনো চ্যানেলের ১টি মাস্টার JSON (`*.tvbackup.json`)**:
  - প্রতিটি ফাইল আপলোড হওয়ার পর তার বিপরীতে একটি `<filename>.tvbackup.json` রিসিপ্ট তৈরি হয়ে টেলিগ্রামে আপলোড থাকে।
  - আগে থেকে চ্যানেলে থাকা সব ফাইল (ছবি, ভিডিও, অডিও, ডকুমেন্ট) একবারে ইনডেক্স করতে **Scan Channel Media & Upload 1 JSON** চাপলেই ১টি `TeleVault_Channel_Manifest_<chat_id>.tvbackup.json` তৈরি হয়ে ওই চ্যানেলে আপলোড হবে। ফলে নতুন ফোন/পিসিতে লগইন করলেও পুরোনো ফাইল আর ডুপ্লিকেট আপলোড হবে না।
- **২৪/৭ সাইলেন্ট ব্যাকআপ, ফোল্ডার সিলেকশন, বাকি কাউন্টার ও ২ GB ক্যাশ**:
  - **ফোল্ডার Include / Exclude সিলেকশন**: কোন কোন ফোল্ডার ব্যাকআপ হবে আর কোনগুলো হবে না তা সরাসরি টগল সুইচ দিয়ে বেছে নিন (**All Folders except Excluded** বা **Only Selected Folders** মোড, সার্চ, **Exclude Screenshots** কুইক বাটন, এবং পিসি/ফোনের কাস্টম ফোল্ডার পাথ যোগ করার সুবিধা)।
  - কোনো নোটিফিকেশন ছাড়াই প্রতি ৫ মিনিটে চেক করে, কতটি ফাইল আপলোড হয়েছে (`Uploaded`) ও **কতটি আপলোড বাকি আছে (`Remaining`)** তা লাইভ দেখায়।
  - আপলোড রেকর্ড প্রতিটি ফোনে লোকাল থাকে (নতুন ভার্সন ইনস্টল করলেও পুরোনো ফাইল আর ডুপ্লিকেট আপলোড হবে না), সাথে আছে **Export / Restore** বাটন ও **2 GB (`2048 MB`)** ডিফল্ট ক্যাশ।
  - **৩টি থিম**: `Dark Midnight`, `Clean Light`, এবং `Silver Glass`।

### কোথায় কী দেবেন (Setup Reference)
1. **লগইন (MTProto)**: প্রথম স্ক্রিনে দেশ কোডসহ ফোন নম্বর (`+8801...`) → OTP → 2FA দিন। যদি আগে API না দেওয়া থাকে, নিচে `Optional: Custom API ID / Hash` খুলে `my.telegram.org` থেকে পাওয়া `API ID` ও `API Hash` একবার দিন (অথবা নিচের **Bot Token Skip Login** বা **Offline File Manager** ব্যবহার করুন)।
2. **Dual-Bot ব্যাকআপ (Local Server + Cloud Bot #2)**: আপনার প্রাইভেট চ্যানেলে ২টি বট অ্যাডমিন করুন → **Backup / Settings**-এ **Bot Token + Channel ID** বেছে **Private Channel ID (`-100...`)**, **Bot #1 Token** (লোকাল Docker সার্ভার, **Auto-Detect** চাপলে নিজেই খুঁজবে), এবং **Bot #2 Token** (লোকাল সার্ভার বন্ধ থাকলে অটো আপলোড করবে) দিয়ে **`Auto`** মোড সেভ করুন।
3. **ফোল্ডার বাছাই (Backup Folders)**: **Backup → Backup Rules → Backup Folders Selection** থেকে মোড বেছে নিন, যেসব ফোল্ডার ব্যাকআপ করতে চান সেগুলো **Backup (ON)** এবং বাদ দিতে চাইলে **Skip (OFF)** করে **Apply Backup Settings** চাপুন।
4. **Wi-Fi / Mobile Data**: **Settings → 24/7 Background Auto-Upload** বা **Backup Rules** থেকে `Wi-Fi + Mobile Data` / `Wi-Fi Only` / `Mobile Data Only` এবং **Whole-Phone Preset** চালু করতে পারবেন।
5. **Windows ইনস্টল ও আনইনস্টল**: [Releases](https://github.com/tafimofficial/backup/releases) থেকে **`TeleVault-Setup-v1.3.3.exe`** ডাউনলোড করে ইনস্টল করুন (Android-এর জন্য **`TeleVault-v1.3.3.apk`**)। পরে আনইনস্টল করতে **Windows Settings → Installed apps** বা **Start Menu → Uninstall TeleVault** ব্যবহার করুন।

---

## Project Architecture

```text
├── Cargo.toml                        # Unified Rust crate (Android cdylib + Windows Desktop & Setup bins)
├── src/
│   ├── lib.rs                        # JNI Android entrypoints & Desktop Tokio/Axum bootstrap
│   ├── config.rs                     # Persistent settings, backup state, themes, optional TELEVAULT_API_ID
│   ├── session.rs                    # Pure-Rust grammers_session::Session backed by atomic JSON
│   ├── telegram.rs                   # MTProto login, dialogs, solo group creation, media & audio classifier
│   ├── drive.rs                      # Cloud Folders, AES-256-GCM Vault, Split/Join, ZIP tools, Stars & Faces
│   ├── backup.rs                     # 5-min background sync, Dual-Bot, network enforcement, Remaining tracker
│   ├── localsend.rs                  # LAN Bot API scanner, LocalSend v2 client/server & Web Portal
│   ├── server.rs                     # Embedded 127.0.0.1 HTTP Range streaming & full Drive/Cleaner/Media API
│   ├── thumb.rs                      # Bounded LRU thumbnail & media cache (2 GB default)
│   ├── android_bridge.rs             # Android JNI MediaStore, File Manager, Cleaner & FaceDetector bridge
│   ├── win_bridge.rs                 # Windows Libraries, Explorer, Storage Analyzer & Face grouping bridge
│   └── bin/
│       ├── televault_desktop.rs      # Native Windows Edge WebView2 app + recursive Folder/File Drag & Drop
│       └── televault_setup.rs        # Pure-Rust Win32 Native Installer & Built-in Uninstaller
├── ui/                               # Responsive Desktop Sidebar + Mobile Tab WebUI (Dark / Light / Silver Glass)
└── android/                          # Minimal Java 17 Android host (minSdk 24, arm64-v8a & armeabi-v7a)
```

---

## Building From Source

### Optional Build-Time Default Telegram API Credentials
To bake your own Telegram app credentials into private builds (so users only enter their Phone Number without setting `API ID` / `API Hash`), set before compiling:
```powershell
$env:TELEVAULT_API_ID = "12345678"
$env:TELEVAULT_API_HASH = "your_32_char_api_hash"
```

### Android APK (`minSdk 24+`)
```powershell
$env:ANDROID_NDK_HOME = "$env:LOCALAPPDATA\Android\Sdk\ndk\<ndk-version>"
cargo ndk -t arm64-v8a -t armeabi-v7a -P 24 -o "android\app\src\main\jniLibs" build --release
gradle -p android assembleRelease
```
Output: `android/app/build/outputs/apk/release/app-release.apk`

### Windows Desktop Native Installer (`TeleVault-Setup.exe`)
```powershell
cargo build --release --features desktop --bin televault_desktop
# Compress target/release/televault_desktop.exe -> target/release/televault_desktop.deflate & generate target/release/televault.ico
cargo build --release --features installer --bin televault_setup
```
Output: `target/release/televault_setup.exe` (single native Windows Setup + built-in Uninstaller).
