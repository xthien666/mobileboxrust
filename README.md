# mobileboxrust

Biến điện thoại Android cũ (không cần Root, không cần Cloud) thành **màn hình phụ thông minh + thiết bị điều khiển PC & màn hình thứ 3** chạy siêu nhẹ bằng **Rust** (`~9 MB` RAM, 1 file `.exe` duy nhất) kết hợp ứng dụng **Android Dual-WebView Kiosk** (tối ưu 24/7 cho Samsung SM-G5700 pin chai).

## Tính năng chính

### 1. Backend PC bằng Rust (`pc-hub-rs/`)
- **Thông số PC realtime (HTTP + SSE `:8765`):** CPU (`GetSystemTimes`), RAM, GPU + VRAM (`PDH`, ưu tiên GPU rời có VRAM lớn nhất), tốc độ mạng, cùng bộ đọc an toàn có kiểm tra biên vùng nhớ (`VirtualQuery`) của **MSI Afterburner / RTSS** (`°C CPU/GPU`, `FPS` khi chơi game).
- **Âm thanh Windows tức thì (`src/audio.rs`):** Điều khiển âm lượng gốc qua Windows Core Audio COM (`IAudioEndpointVolume`) và chuyển nhanh loa / tai nghe qua `IPolicyConfig` (`< 1 ms`, timeout bảo vệ 2 giây).
- **TikTok PC Stream siêu nhẹ + Âm thanh tách biệt 100% (`src/tiktok_stream.rs`, `src/tiktok_ext.rs`, `src/tiktok_audio.rs`):**
  - Mở cửa sổ Brave/Chrome cô lập (`data/tiktok-pc-profile`) kích thước `460×640` full-bleed (ẩn sidebar trắng, tự đưa ra ngoài màn hình `(-2400, 40)` khi ẩn để không giật/cướp focus game).
  - Bắt âm thanh **48 kHz Stereo PCM** bằng `AudioWorkletNode` chạy tách khỏi luồng UI React, xuất **0.0 ra loa PC** (chơi CS2/nhạc trên PC hoàn toàn không lẫn tiếng TikTok) và truyền trực tiếp sang loa điện thoại qua WebSocket được bảo vệ bởi **token ngẫu nhiên 128-bit theo mỗi phiên chạy**.
- **Điều khiển điện thoại như màn hình thứ 3 (`src/kvm_bridge.rs`, `src/ime_hook.rs`):**
  - Bấm **`F9`** (tùy chỉnh sang `Insert`, `Pause`, `ScrollLock`, `Apps`) để chuyển chuột & bàn phím PC sang điều khiển trực tiếp điện thoại qua TCP USB (`:8766`); bấm **`F9`** hoặc **`Esc`** để quay lại đúng vị trí chuột trên PC (fast-path an toàn khi chơi game).
  - Hỗ trợ **Clipboard 2 chiều PC ↔ Điện thoại** (`Ctrl + V` dán thẳng UTF-8 sang điện thoại, chỉ lưu RAM tối đa `64 KB`).
- **Windows SMTC Now Playing & Media Controls (`src/sensors.rs`, `src/win_ctrl.rs`):** Hiển thị video/nhạc đang phát trên Brave, Chrome, Spotify, VLC và điều khiển trực tiếp `⏮` / `▶ ❚❚` / `⏭`.
- **System Tray & Tự làm tối theo Windows (`src/tray_session.rs`):** Icon khay hệ thống, tự hạ sáng nền đen điện thoại khi khóa máy (`Win+L`) / tắt màn hình PC / Sleep / Shutdown và tự đánh thức khi mở khóa.
- **Kết nối USB không polling (`src/phone.rs`):** Theo dõi cắm/rút USB qua socket `host:track-devices` (`127.0.0.1:5037`), tự đẩy `adb reverse tcp:8765` & `tcp:8766` ngay khi cắm máy, và nhận telemetry pin/nhiệt độ/âm lượng/độ sáng từ app Android.

### 2. Kiến trúc bảo mật mặc định (`src/security.rs`, `src/routes.rs`)
- **Mặc định chỉ nghe trên Loopback (`127.0.0.1:8765` & `127.0.0.1:8766`)** dành cho kết nối USB `adb reverse` và trình duyệt trên chính PC — không mở cổng ra mạng Wi-Fi/LAN trừ khi người dùng bật tùy chọn LAN **và** đặt mã PIN tối thiểu 4 ký tự.
- **Axum Auth Middleware tập trung cho toàn bộ `/api/*`:**
  - Chống CSRF trên localhost/LAN bằng kiểm tra header `Origin`.
  - So sánh mã PIN hằng thời gian (`ct_eq`) + giới hạn chống dò brute-force (khóa 30s sau 5 lần sai).
  - WebSocket `/api/tiktok/audio_in` chỉ nhận kết nối loopback kèm token 128-bit sinh bằng Windows CSPRNG (`RtlGenRandom`) mỗi lần khởi động.
  - KVM `:8766` yêu cầu handshake `AUTH <pin>` cho kết nối LAN và chặn tiêm ký tự xuống dòng `\r`/`\n` trong giao thức.
- **Chống Command Injection qua ADB (`src/phone.rs`):** Chuẩn hóa & bọc trích dẫn POSIX (`posix_shell_quote`), kiểm tra URL `http(s)` và tên gói Android nghiêm ngặt trước khi gọi `adb shell`.
- **CSP & Security Headers:** Gắn `Content-Security-Policy`, `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer`.

### 3. Ứng dụng Android Dual-WebView Kiosk (`pc-hub/android-kiosk/`)
- **Nửa trái (`56%`):** Giao diện PC Hub Vũ Trụ (Ô 1 Thông số PC + Ô 2 Âm lượng PC, Âm lượng & Độ sáng điện thoại, Đổi loa/tai nghe).
- **Nửa phải (`44%` — Ô 3 khóa kín 100%, vuốt trái/phải 3 trang):**
  - **Trang 1 (Web / YT):** WebView độc lập có chặn quảng cáo (`AdBlocker.java`), con trỏ chuột ảo 60fps (`CursorOverlayView.java`), cuộn gốc, khóa video toàn màn hình trong khung, kiểm soát quyền origin chặt chẽ.
  - **Trang 2 (TikTok PC Stream):** Giải mã JPEG full-bleed kèm thanh điều khiển mảnh `32dp` (`▲ ▼ ⏯ ♥ ♪ ✕`) và bộ phát âm thanh 2 luồng Ring Buffer 64 KB chống rè (`TikTokAudioEngine.java`).
  - **Trang 3 (Media & Cam + Đa nhiệm):** Bảng **Video / Nhạc đang phát trên PC**, **Camera nhúng ngay trong Ô 3** (không văng app), **Trình quản lý tác vụ ngầm / RAM**, và **Khóa PC**.
- **Khiên chống sập nguồn 24/7 & Tự khởi động (`BootReceiver.java`):** Tự động giám sát điện áp pin/nhiệt độ để hạ sáng/tạm ngắt stream trước ngưỡng sập nguồn của pin chai, tự mở lại Kiosk khi điện thoại khởi động lại.

### 4. Tiện ích tối ưu máy Android cũ (không Root)
- `phone_power_helper.ps1`: Kiểm tra điện áp thực tế, tối ưu giảm dòng cho pin chai (`-Mode optimize`) và khôi phục đầy đủ (`-Mode restore`).
- `phone_debloat_and_test.ps1`: Vô hiệu hóa app rác an toàn qua ADB (`pm disable-user`), giữ nguyên Camera gốc.
- `pc-hub/install_autostart.ps1`: Cài/gỡ tự khởi động `pc-hub.exe` cùng Windows.

## Cấu trúc thư mục

```text
├── pc-hub-rs/                        # Backend Rust + Giao diện Web nhúng
│   ├── Cargo.toml
│   ├── src/
│   │   ├── main.rs                   # Khởi tạo hệ thống, telemetry loop & graceful shutdown
│   │   ├── routes.rs                 # Router Axum, auth middleware tập trung & API handlers
│   │   ├── security.rs               # CSPRNG token, constant-time PIN, rate limit, ADB/URL sanitizer + unit tests
│   │   ├── audio.rs                  # Windows Core Audio COM & đổi thiết bị đầu ra
│   │   ├── gpu.rs                    # Đọc tải GPU & VRAM qua PDH (8-byte aligned) / Registry
│   │   ├── kvm_bridge.rs             # Cầu TCP :8766 (bounded queue) & WH_MOUSE_LL điều khiển ĐT
│   │   ├── ime_hook.rs               # Phím tắt KVM (F9) & chuyển phím PC -> ĐT
│   │   ├── clipboard.rs              # Đồng bộ Clipboard 2 chiều PC <-> ĐT
│   │   ├── sensors.rs                # WinRT SMTC Now Playing + RTSS/Afterburner (VirtualQuery bounded)
│   │   ├── tray_session.rs           # System Tray icon + đồng bộ khóa/tắt màn hình/tắt máy Windows
│   │   ├── phone.rs                  # Cầu ADB track-devices, nhận push telemetry & lệnh ĐT an toàn
│   │   ├── tiktok_stream.rs          # Bắt khung hình 460x640 PrintWindow & auto-rescue khi ẩn tab
│   │   ├── tiktok_ext.rs             # Tiện ích MV3 cô lập (AudioWorklet + full-bleed stage + WS token)
│   │   ├── tiktok_audio.rs           # Bộ phát sóng PCM 48kHz đơn nguồn & kênh điều khiển WebSocket
│   │   └── win_ctrl.rs               # Media controls, Lock PC, chụp màn hình
│   └── web/                          # Giao diện Cosmic v4 (nhúng trực tiếp vào binary)
├── pc-hub/
│   ├── android-kiosk/
│   │   ├── AndroidManifest.xml       # allowBackup=false, BootReceiver có bảo vệ quyền
│   │   ├── build_and_install.ps1     # Tự động tìm Android SDK / build-tools, biên dịch & cài APK
│   │   └── src/com/pchub/kiosk/
│   │       ├── MainActivity.java     # Giao diện 2 nửa, KVM client, Camera nhúng, Đa nhiệm, Khiên pin
│   │       ├── TikTokAudioEngine.java# Bộ phát PCM 2 luồng Ring Buffer 64KB + soft fade
│   │       ├── AdBlocker.java        # Chặn tên miền quảng cáo & tự bỏ qua quảng cáo YouTube
│   │       ├── CursorOverlayView.java# Lớp con trỏ chuột ảo 60fps
│   │       └── BootReceiver.java     # Tự mở PC Hub Kiosk khi điện thoại khởi động lại
│   └── install_autostart.ps1         # Tạo shortcut khởi động cùng Windows
├── phone_debloat_and_test.ps1        # Script dọn app rác qua ADB
└── phone_power_helper.ps1            # Script tối ưu & khôi phục nguồn pin cắm USB
```

## Hướng dẫn biên dịch, kiểm thử & chạy

### 1. Chạy unit test & build backend PC (Windows + Rust)
```powershell
cd pc-hub-rs
cargo test
cargo build --release
Copy-Item target\release\pc-hub.exe ..\pc-hub\pc-hub.exe -Force
```
Chạy trực tiếp `pc-hub\pc-hub.exe` trên Windows (tạo icon ở System Tray, lắng nghe mặc định tại `http://127.0.0.1:8765`).

### 2. Build & cài đặt Android Kiosk APK (Android SDK + JDK)
Cắm điện thoại bật **USB Debugging**, sau đó chạy:
```powershell
cd pc-hub\android-kiosk
.\build_and_install.ps1
```
