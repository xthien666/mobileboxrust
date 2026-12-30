# mobileboxrust

Biến điện thoại Android cũ (không cần Root, không cần Cloud) thành **màn hình phụ thông minh + thiết bị điều khiển PC & màn hình thứ 3** chạy siêu nhẹ bằng **Rust** (`~9 MB` RAM, 1 file `.exe` duy nhất) kết hợp ứng dụng **Android Dual-WebView Kiosk**.

## Tính năng chính

### 1. Backend PC bằng Rust (`pc-hub-rs/`)
- **Thông số PC realtime (HTTP + SSE `:8765`):** CPU (`GetSystemTimes`), RAM, GPU + VRAM (`PDH`), tốc độ mạng, cùng hỗ trợ đọc vùng nhớ dùng chung của **MSI Afterburner / RTSS** (`°C CPU/GPU`, `FPS` khi chơi game).
- **Âm thanh Windows tức thì (`src/audio.rs`):** Điều khiển âm lượng gốc qua Windows Core Audio COM (`IAudioEndpointVolume`) và chuyển nhanh loa / tai nghe qua `IPolicyConfig` (`< 1 ms`).
- **Điều khiển điện thoại như màn hình thứ 3 (`src/kvm_bridge.rs`, `src/ime_hook.rs`):**
  - Bấm **`F9`** (tùy chỉnh được sang `Insert`, `Pause`, `ScrollLock`, `Apps`) để chuyển chuột & bàn phím PC sang điều khiển trực tiếp điện thoại qua TCP USB (`:8766`); bấm **`F9`** hoặc **`Esc`** để quay lại đúng vị trí chuột trên PC (an toàn VAC, fast-path khi chơi CS2).
  - Hỗ trợ **Clipboard 2 chiều PC ↔ Điện thoại** (`Ctrl + V` dán thẳng UTF-8 sang điện thoại, chỉ lưu RAM tối đa `64 KB`).
- **Hiển thị ngôn ngữ EVKey (`VI` / `EN`):** Đọc trực tiếp biểu tượng khay hệ thống qua Windows UI Automation + fallback bắt phím tắt `Ctrl+Shift` / `Alt+Z`.
- **Windows SMTC Now Playing & Media Controls (`src/sensors.rs`, `src/win_ctrl.rs`):** Hiển thị video/nhạc đang phát trên Brave, Chrome, Spotify, VLC và điều khiển trực tiếp `⏮` / `▶ ❚❚` / `⏭`.
- **System Tray & Tự làm tối theo Windows (`src/tray_session.rs`):** Icon khay hệ thống, tự hạ sáng nền đen điện thoại khi khóa máy (`Win+L`) / tắt màn hình PC / Sleep và tự đánh thức khi mở khóa.
- **Kết nối USB không polling (`src/phone.rs`):** Theo dõi cắm/rút USB qua socket `host:track-devices` (`127.0.0.1:5037`) và nhận dữ liệu pin/nhiệt độ/âm lượng/độ sáng do app Android tự đẩy lên.

### 2. Ứng dụng Android Dual-WebView Kiosk (`pc-hub/android-kiosk/`)
- **Nửa trái (`56%`):** Giao diện PC Hub Vũ Trụ (Ô 1 Thông số PC + Ô 2 Âm lượng PC, Âm lượng & Độ sáng điện thoại, Đổi loa/tai nghe).
- **Nửa phải (`44%` — Ô 3 khóa kín 100%):**
  - **Trang 1:** WebView Chromium độc lập (YouTube, Google, Messenger) kèm con trỏ chuột ảo 60fps, cuộn con lăn chuột gốc (`ACTION_SCROLL`), gõ phím không bật bàn phím ảo che giao diện, chặn nhảy app ngoài và khóa video toàn màn hình trong khung.
  - **Lướt sang phải (Trang 2):** Bảng **Video / Nhạc đang phát trên PC**, 3 nút điều khiển lớn, nút **Mở Camera gốc** và **Khóa PC**.

### 3. Tiện ích tối ưu máy Android cũ (không Root)
- `phone_power_helper.ps1`: Tối ưu điện áp & nguồn khi cắm USB PC lâu dài.
- `phone_debloat_and_test.ps1`: Gỡ/vô hiệu hóa app rác an toàn qua ADB (`pm disable-user`), giữ nguyên Camera gốc.
- `pc-hub/install_autostart.ps1`: Cài tự khởi động `pc-hub.exe` cùng Windows.

## Cấu trúc thư mục

```text
├── pc-hub-rs/                     # Backend Rust + Giao diện Web nhúng
│   ├── Cargo.toml
│   ├── src/
│   │   ├── main.rs                # HTTP/SSE server (Axum) & vòng lặp telemetry
│   │   ├── audio.rs               # Windows Core Audio COM & đổi thiết bị đầu ra
│   │   ├── gpu.rs                 # Đọc tải GPU & VRAM qua PDH/Registry
│   │   ├── kvm_bridge.rs          # Cầu TCP :8766 & WH_MOUSE_LL điều khiển điện thoại
│   │   ├── ime_hook.rs            # Theo dõi EVKey VI/EN & chuyển phím PC -> ĐT
│   │   ├── clipboard.rs           # Đồng bộ Clipboard 2 chiều PC <-> ĐT
│   │   ├── sensors.rs             # WinRT SMTC Now Playing + RTSS/Afterburner FPS/Temp
│   │   ├── tray_session.rs        # System Tray icon + đồng bộ khóa/tắt màn hình Windows
│   │   ├── phone.rs               # Cầu ADB track-devices, nhận push telemetry & lệnh ĐT
│   │   └── win_ctrl.rs            # Media controls, Lock PC, chụp màn hình
│   └── web/                       # Giao diện Cosmic v4 (nhúng trực tiếp vào binary)
├── pc-hub/
│   ├── android-kiosk/             # Mã nguồn Java Android Kiosk + script build APK
│   └── install_autostart.ps1      # Tạo shortcut khởi động cùng Windows
├── phone_debloat_and_test.ps1     # Script dọn app rác qua ADB
└── phone_power_helper.ps1         # Script tối ưu nguồn pin cắm USB
```

## Hướng dẫn biên dịch & chạy

### 1. Build backend PC (Windows + Rust)
```powershell
cd pc-hub-rs
cargo build --release
Copy-Item target\release\pc-hub.exe ..\pc-hub\pc-hub.exe -Force
```
Chạy trực tiếp `pc-hub\pc-hub.exe` trên Windows (tự tạo icon ở System Tray và mở cổng `http://127.0.0.1:8765`).

### 2. Build & cài đặt Android Kiosk APK (Android SDK + JDK)
Cắm điện thoại bật **USB Debugging**, sau đó chạy:
```powershell
cd pc-hub\android-kiosk
.\build_and_install.ps1
```
