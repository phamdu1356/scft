# SCFT Rust Screen Mirror (`rust-mirror/`)

Phần mềm trình chiếu màn hình **Android → PC Windows** viết bằng Rust thuần (`eframe 0.31` + `egui 0.31` + `wgpu 24` + Windows Media Foundation H.264 MFT), tách biệt hoàn toàn khỏi ứng dụng JavaFX ở thư mục gốc.

---

## 1. Yêu cầu Môi trường

- **Desktop Windows**:
  - Rust toolchain (`rustc` / `cargo` >= 1.85 cho `edition = "2024"`, đã xác minh với `rustc 1.100.0`).
  - Visual Studio MSVC Build Tools + Windows SDK.
  - `adb` (`platform-tools` trên `PATH` hoặc biến môi trường `ADB_PATH`) nếu kết nối điện thoại thật.
- **Build Android Agent APK (tùy chọn, dùng cho chế độ chính thức `Android MediaProjection`)**:
  - JDK 17+, Android SDK (`compileSdk = 35`, `minSdk = 29` / Android 10–15), Gradle.

---

## 2. Build & Kiểm thử Rust Workspace

> **Thư viện & Build Target dùng chung (Ổ C)**: Để tiết kiệm dung lượng ổ `D:` và dùng chung thư viện giữa nhiều dự án, hãy chạy `..\setup-shared-libs.bat` ở thư mục gốc repo (cấu hình `CARGO_TARGET_DIR=C:\DevLibs\cargo-target`, `sccache`, Maven/JavaFX và Android SDK/Gradle).

Chạy tại `D:\project\scft\rust-mirror\`:

```powershell
cargo check --workspace --all-targets
cargo test --workspace
cargo build --workspace
```

---

## 3. Ba chế độ chạy Desktop (`mirror-app`)

Khởi chạy giao diện desktop:

```powershell
cargo run -p mirror-app
```

1. **Mock Loopback (Không cần điện thoại)**:
   - Chọn **Mock Loopback** → bấm **Bắt đầu chiếu**.
   - Khởi tạo server/client `SCMR v1` trên `127.0.0.1`, phát khung hình động `360×640` kèm `Ping`/`Pong` đo RTT và hiển thị lên GPU `wgpu`.
2. **ADB Screenrecord (Fallback, chưa cần cài APK)**:
   - Bật **USB Debugging** trên điện thoại và cắm USB (hoặc nhập `<ip>:<port>` vào ô **Kết nối TCP** nếu dùng Wireless/Tailscale ADB).
   - Bấm **Làm mới** → chọn thiết bị → chọn **ADB Screenrecord** → bấm **Bắt đầu chiếu**.
   - Dùng `adb exec-out screenrecord --output-format=h264`, tự tách NAL Annex-B và tự nối lại phiên mượt mà khi chạm giới hạn 180 giây.
3. **Android MediaProjection (Chính thức qua `android-agent/`)**:
   - Build và cài APK từ `rust-mirror/android-agent/` (xem mục 4).
   - Chọn thiết bị ADB → chọn **Android MediaProjection** → bấm **Mở Android Agent** → xác nhận hộp thoại chia sẻ màn hình trên điện thoại → bấm **Bắt đầu chiếu**.

---

## 4. Build & Cài đặt Android Agent (`rust-mirror/android-agent/`)

Khi máy đã cài JDK 17+ và Android SDK (`ANDROID_HOME`):

```powershell
cd D:\project\scft\rust-mirror\android-agent
# Nếu chưa có Gradle wrapper cục bộ, dùng bản gradle đã cài trên máy:
gradle assembleDebug
adb install -r app\build\outputs\apk\debug\app-debug.apk
```

---

## 5. Tài liệu Kiến trúc

Xem đặc tả giao thức nhị phân `SCMR v1`, phân luồng Capture → Windows Media Foundation Decoder → GPU Slot, và các ranh giới bảo mật tại [ARCHITECTURE.md](ARCHITECTURE.md).
