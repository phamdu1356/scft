# Kế hoạch Kiến trúc & Triển khai Phần mềm Trình chiếu Màn hình Android → PC bằng Rust (`rust-mirror/`)

## 1. Mục tiêu & Hiện trạng Môi trường

Xây dựng một **thư mục mã nguồn Rust độc lập** tại `D:\project\scft\rust-mirror\`, tách biệt hoàn toàn khỏi ứng dụng JavaFX hiện có ở thư mục gốc (`pom.xml`, `src/`), nhằm triển khai phần mềm trình chiếu màn hình điện thoại Android lên máy tính Windows với các trụ cột sau:

1. **ADB làm đường hầm truyền tải (ADB Tunnel)**:
   - Dùng `adb forward tcp:0 localabstract:scft_mirror_v1` (cổng ephemeral cục bộ trên `127.0.0.1`) cho kết nối trực tiếp tới Android Agent qua USB hoặc Wireless/Tailscale ADB.
   - Quản lý vòng đời tunnel bằng RAII (`AdbTunnelGuard`), tự động gỡ forward (`adb -s <serial> forward --remove tcp:<port>`) khi dừng hoặc đóng app.
   - **Tuyệt đối không gọi `adb kill-server` / reset ADB daemon** và không bao giờ thực thi lệnh thông qua shell (`cmd /c`).
2. **Thu thập màn hình Android theo kiến trúc Hybrid**:
   - **Chính thức (Primary)**: Ứng dụng Android Agent (`rust-mirror/android-agent/`, Kotlin/Gradle, Android 10–15 / API 29–35) dùng **Android `MediaProjection` API** (`MediaProjectionManager` + `ForegroundService` loại `mediaProjection` + `VirtualDisplay` + `MediaCodec` H.264 Annex-B + `LocalServerSocket`).
   - **Dự phòng chạy ngay (Fallback)**: Backend `adb exec-out screenrecord --output-format=h264 ...` tích hợp bộ tách NAL Annex-B và tự nối lại phiên khi chạm giới hạn 180 giây, giúp test trình chiếu điện thoại thật ngay lập tức dù máy chưa cài Android SDK/JDK.
   - **Giả lập kiểm thử (Mock Loopback)**: Server TCP loopback nội bộ nói đúng giao thức nhị phân `SCMR v1`, cho phép kiểm thử toàn bộ đường truyền, giải mã và giao diện GPU khi chưa cắm điện thoại.
3. **Giải mã H.264 phần cứng & hiển thị trên Windows thuần Rust**:
   - Dùng **Windows Media Foundation H.264 MFT** (`CLSID_MSH264DecoderMFT` + `CODECAPI_AVLowLatencyMode` qua crate `windows 0.62`) → không cần cài FFmpeg hay Clang.
   - Dùng **GUI Rust `eframe 0.31` + `egui 0.31` + `wgpu 24`** để tải khung hình lên GPU, hiển thị giữ đúng tỉ lệ (portrait/landscape tự động), kèm bảng điều khiển thiết bị ADB và thanh thông số thời gian thực.

> [!NOTE]
> **Hiện trạng môi trường máy Windows đã xác minh**:
> - **Có sẵn**: `rustc 1.100.0`, `cargo 1.100.0` (`x86_64-pc-windows-msvc`), Visual Studio MSVC Build Tools, Windows SDK (`10.0.26100.0`), `adb 1.0.41` (`platform-tools`).
> - **Cargo cache cục bộ đã có sẵn các crate cốt lõi**: `eframe 0.31.1`, `egui 0.31.1`, `wgpu 24.0.5`, `windows 0.62.2`, `bytes`, `crossbeam-channel`, `thiserror`, `tracing`, `parking_lot`.
> - **Chưa có trên PATH**: `java`, `gradle`, `ANDROID_HOME` (Android SDK). Do đó toàn bộ Cargo workspace Rust sẽ được biên dịch & kiểm thử tự động 100% bằng `cargo`, còn `rust-mirror/android-agent/` sẽ được tạo đầy đủ, chuẩn API Android 14/15 và sẵn sàng build (`./gradlew assembleDebug`) khi bạn cấu hình JDK 17 + Android SDK.

> [!IMPORTANT]
> **Ranh giới thiết kế & bảo mật đã chốt**:
> - **Cô lập hoàn toàn**: Toàn bộ mã nguồn mới nằm trong `D:\project\scft\rust-mirror\`, không chỉnh sửa `pom.xml` hay `src/` của JavaFX.
> - **Quyền riêng tư & xác nhận người dùng**: Android `MediaProjection` luôn gọi `createScreenCaptureIntent()` để người dùng xác nhận trên điện thoại, tuân thủ token dùng 1 lần và tự dọn dẹp trong `MediaProjection.Callback.onStop()`.
> - **An toàn bộ nhớ & input**: Mọi frame đọc từ socket đều kiểm tra trần kích thước (`MAX_FRAME_PAYLOAD = 8 MiB`) trước khi cấp phát; mọi `serial` và tên socket ADB đều qua allowlist nghiêm ngặt.
> - **Chưa bật điều khiển ngược PC → điện thoại (chạm/phím)** trong bản v1 (chỉ đặt chỗ opcode `0x30..0x3F` và từ chối nếu nhận được, chờ ADR riêng về xác thực và cơ chế xác nhận).
> - **ADR**: Lưu quyết định kiến trúc tại `.agents/knowledge/decisions/ADR-0001-rust-screen-mirroring-architecture.md` (giữ untracked theo `.gitignore`).

---

## 2. Kiến trúc Tổng thể (System Architecture)

### 2.1. Sơ đồ phân tầng & luồng dữ liệu

```mermaid
flowchart LR
    subgraph Android["Điện thoại Android"]
        MP["Android Agent (APK)\nMediaProjection + VirtualDisplay\n+ MediaCodec H.264"]
        SR["adb screenrecord\n(Fallback không cần APK)"]
        LSS["LocalServerSocket\nlocalabstract:scft_mirror_v1"]
        MP --> LSS
    end

    subgraph Tunnel["ADB Tunnel (USB / Wireless TCP)"]
        FWD["adb forward tcp:PORT\nlocalabstract:scft_mirror_v1"]
        EXEC["adb exec-out screenrecord"]
    end

    subgraph PC["PC Windows - Cargo Workspace (rust-mirror/)"]
        CAP["Capture Thread\n(mirror-capture)\nTCP Reader / AnnexBSplitter"]
        Q1["Bounded Channel\n(cap = 8 packets)"]
        DEC["Decoder Thread (COM MTA)\n(mirror-decoder)\nWindows MF H.264 MFT + NV12->RGBA"]
        SLOT["LatestFrameSlot\n(Mutex + request_repaint)"]
        UI["UI Thread (mirror-app)\neframe 0.31 + egui + wgpu\nGPU Texture & Telemetry HUD"]
    end

    LSS --> FWD --> CAP
    SR --> EXEC --> CAP
    CAP --> Q1 --> DEC --> SLOT --> UI
```

### 2.2. Luồng bắt tay & truyền khung hình qua ADB Tunnel (`SCMR v1`)

```mermaid
sequenceDiagram
    participant UI as mirror-app (UI)
    participant ADB as mirror-adb
    participant CAP as mirror-capture
    participant AG as Android ScreenCaptureService

    UI->>ADB: list_devices() / forward_abstract(serial, "scft_mirror_v1")
    ADB-->>UI: AdbTunnelGuard (127.0.0.1:ephemeral_port)
    Note over AG: Người dùng xác nhận hộp thoại MediaProjection trên điện thoại
    CAP->>AG: TCP Connect -> ClientHello (magic="SCMR", v=1, w, h, fps, bitrate)
    AG-->>CAP: ServerHello (status=OK, codec=H264_ANNEX_B, w, h, rotation, name)
    AG-->>CAP: Frame 0x01 VideoConfig (SPS + PPS Annex-B)
    loop Streaming thời gian thực
        AG-->>CAP: Frame 0x02 VideoKeyframe (IDR) / 0x03 VideoDelta (P-frame)
        CAP->>UI: Decoder Thread -> LatestFrameSlot -> Render GPU
        CAP->>AG: Frame 0x10 Ping (mỗi 2 giây)
        AG-->>CAP: Frame 0x11 Pong (tính RTT ms)
    end
    opt Xoay màn hình
        AG-->>CAP: Frame 0x12 StreamMeta (new w, h, rotation) + 0x01 VideoConfig mới
    end
    UI->>CAP: Stop -> gửi Frame 0x21 StopStream & drop(AdbTunnelGuard)
    ADB->>ADB: adb -s <serial> forward --remove tcp:<port>
```

---

## 3. Cấu trúc Thư mục Đề xuất

```text
D:\project\scft\
├── (giữ nguyên toàn bộ JavaFX app ở thư mục gốc: pom.xml, src/, ...)
└── rust-mirror/
    ├── .gitignore                      # Ignore target/ và Gradle build/local.properties/*.apk
    ├── Cargo.toml                      # Cargo Workspace (edition = "2024", resolver = "2")
    ├── PLAN.md                         # Bản kế hoạch kiến trúc này
    ├── README.md                       # Hướng dẫn build, chạy 3 chế độ & build APK
    ├── ARCHITECTURE.md                 # Đặc tả kiến trúc, wire protocol SCMR v1, threading & bảo mật
    ├── crates/
    │   ├── mirror-protocol/            # Giao thức nhị phân SCMR v1 + Annex-B NAL splitter
    │   │   ├── Cargo.toml
    │   │   └── src/
    │   │       ├── lib.rs              # Error types, constants, exports
    │   │       ├── wire.rs             # ClientHello, ServerHello, FrameHeader, Frame, read/write
    │   │       └── annexb.rs           # AnnexBSplitter, NAL classifier, SPS/PPS cache, AU grouping
    │   ├── mirror-adb/                 # ADB CLI wrapper an toàn, device list, RAII forward tunnel
    │   │   ├── Cargo.toml
    │   │   └── src/
    │   │       ├── lib.rs              # AdbClient, AdbError, serial/socket validator
    │   │       ├── device.rs           # AdbDevice, DeviceState, parser `adb devices -l`, `wm size`
    │   │       └── tunnel.rs           # AdbTunnelGuard RAII cho `adb forward`, `spawn_screenrecord`
    │   ├── mirror-capture/             # Capture backends: MediaProjection, Screenrecord, MockLoopback
    │   │   ├── Cargo.toml
    │   │   └── src/
    │   │       ├── lib.rs              # StreamConfig, EncodedPacket, BackendKind, CaptureHandle
    │   │       ├── media_projection.rs # Client SCMR v1 qua AdbTunnelGuard + Ping/RTT
    │   │       ├── screenrecord.rs     # Fallback `adb exec-out screenrecord` + auto-restart 180s
    │   │       └── mock_loopback.rs    # Server TCP SCMR v1 nội bộ phát khung kiểm thử động
    │   ├── mirror-decoder/             # VideoDecoder trait + Windows Media Foundation H.264 + NV12->RGBA
    │   │   ├── Cargo.toml
    │   │   └── src/
    │   │       ├── lib.rs              # VideoDecoder trait, DecodedFrame, DecoderError, factory
    │   │       ├── color.rs            # NV12 -> RGBA8 hỗ trợ stride + crop aperture (BT.601/709)
    │   │       └── windows_mf.rs       # Windows Media Foundation CLSID_MSH264DecoderMFT
    │   └── mirror-app/                 # Ứng dụng GUI Desktop (eframe 0.31 + egui + wgpu)
    │       ├── Cargo.toml
    │       └── src/
    │           ├── main.rs             # Khởi tạo logger, cấu hình eframe/wgpu NativeOptions
    │           ├── pipeline.rs         # Điều phối Capture Thread -> Decoder Thread -> LatestFrameSlot
    │           ├── metrics.rs          # Bộ đếm FPS, latency decode, RTT, bitrate, dropped frames
    │           └── ui.rs               # MirrorApp: toolbar ADB, chọn backend, viewport video, HUD
    └── android-agent/                  # Project Kotlin/Gradle (API 29–35) dùng MediaProjection API
        ├── settings.gradle.kts
        ├── build.gradle.kts
        ├── gradle.properties
        └── app/
            ├── build.gradle.kts
            └── src/main/
                ├── AndroidManifest.xml         # FOREGROUND_SERVICE_MEDIA_PROJECTION, API 34/35
                ├── res/values/strings.xml
                └── java/com/scft/mirroragent/
                    ├── MainActivity.kt         # Xin quyền MediaProjection tường minh từ người dùng
                    ├── MirrorProtocol.kt       # Codec nhị phân SCMR v1 khớp 100% với Rust
                    ├── ScreenEncoder.kt        # MediaCodec H.264 Surface + VirtualDisplay + SPS/PPS
                    ├── SocketServer.kt         # LocalServerSocket("scft_mirror_v1") + Ping/Control
                    └── ScreenCaptureService.kt # ForegroundService (mediaProjection) + onStop cleanup
```

---

## 4. Chi tiết Thiết kế Từng Lớp

### 4.1. Cargo Workspace & Cấu hình chung
- **`rust-mirror/Cargo.toml`**: `edition = "2024"`, `resolver = "2"`, pin workspace dependencies khớp sẵn cache cục bộ (`bytes = "1"`, `crossbeam-channel = "0.5"`, `thiserror = "2"`, `tracing = "0.1"`, `parking_lot = "0.12"`, `eframe = "0.31"`, `egui = "0.31"`, `windows = "0.62"`). Không kéo thêm `tokio` để giữ pipeline thời gian thực gọn nhẹ, không phát sinh chi phí runtime async và khớp mô hình COM thread của Media Foundation.
- **`rust-mirror/.gitignore`**: ignore `/target/`, `android-agent/.gradle/`, `android-agent/build/`, `android-agent/app/build/`, `android-agent/local.properties`, `*.apk`.

### 4.2. `mirror-protocol` (Wire Protocol `SCMR v1` & Annex-B Parser)
- **Hằng số an toàn**:
  - `MAGIC: [u8; 4] = *b"SCMR";`
  - `PROTOCOL_VERSION: u16 = 1;`
  - `DEFAULT_SOCKET_NAME: &str = "scft_mirror_v1";`
  - `MAX_FRAME_PAYLOAD: usize = 8 * 1024 * 1024;` (8 MiB)
  - `MAX_DEVICE_NAME_LEN: usize = 128;`
- **Handshake (Big-Endian)**:
  - `ClientHello { version, session_token, requested_width, requested_height, requested_fps, requested_bitrate, flags }`.
  - `ServerHello { version, status: HandshakeStatus, codec: VideoCodec, width, height, rotation_deg, device_name }` (`HandshakeStatus`: `Ok | ConsentRequired | Busy | UnsupportedVersion | EncoderError`; `VideoCodec`: `H264AnnexB | RawRgba`; `device_name` đọc có giới hạn `<= 128` bytes và kiểm tra UTF-8).
- **Framing (`FrameHeader` cố định 16 bytes + payload)**:
  - Bố cục: `[frame_type: u8][flags: u8][reserved: u16][pts_us: u64][payload_len: u32]`
  - Frame types:
    - `0x01` `VideoConfig` (SPS/PPS Annex-B)
    - `0x02` `VideoKeyframe` (IDR)
    - `0x03` `VideoDelta` (P-frame)
    - `0x04` `RawRgbaFrame` (`[width: u32][height: u32][rgba bytes]` dùng cho mock/loopback)
    - `0x10` `Ping` (`u64` timestamp)
    - `0x11` `Pong` (`u64` timestamp)
    - `0x12` `StreamMeta` (`width: u32, height: u32, rotation_deg: u16`)
    - `0x20` `RequestKeyframe`
    - `0x21` `StopStream`
  - **Bảo mật ranh giới tin cậy**: kiểm tra `payload_len <= MAX_FRAME_PAYLOAD` và `reserved == 0` **trước khi cấp phát vector**; mọi byte lạ (bao gồm dải dự phòng `0x30..0x3F`) trả về `ProtocolError::UnsupportedFrameType`.
- **`AnnexBSplitter`**:
  - Tách NAL unit streaming cho cả start code 3-byte (`00 00 01`) và 4-byte (`00 00 00 01`), chịu được dữ liệu bị cắt lẻ qua nhiều lần đọc `stdout` của `adb exec-out screenrecord`.
  - Lưu cache `last_sps` (`nal_type = 7`) và `last_pps` (`nal_type = 8`); tự động ghép `[SPS][PPS][IDR]` thành một Access Unit hoàn chỉnh khi gặp `IdrSlice` (`nal_type = 5`) để bộ giải mã phục hồi ngay khi nối phiên.
  - Giới hạn bộ đệm tích lũy `<= MAX_FRAME_PAYLOAD` để chống cạn bộ nhớ khi gặp luồng lỗi.

### 4.3. `mirror-adb` (ADB Tunnel & Quản lý Thiết bị An toàn)
- Gọi trực tiếp binary `adb` qua `std::process::Command::new(&self.adb_path).args(...)` — **không bao giờ dùng `cmd /c`** và **tuyệt đối không gọi `adb kill-server` / reset ADB**.
- Validate chặt `serial` (`[A-Za-z0-9._:-]{1,128}`) và tên abstract socket (`[A-Za-z0-9_.-]{1,64}`).
- **`AdbTunnelGuard` (RAII)**:
  - Chạy `adb -s <serial> forward tcp:0 localabstract:<abstract_name>`, đọc cổng ephemeral cục bộ trên `127.0.0.1` từ stdout.
  - `impl Drop for AdbTunnelGuard` tự chạy `adb -s <serial> forward --remove tcp:<local_port>` (log cảnh báo nếu lỗi, không panic trong `Drop`).
- Các API hỗ trợ:
  - `AdbClient::detect()` (tìm qua biến môi trường `ADB_PATH` hoặc `PATH`).
  - `list_devices()` parse `adb devices -l` (hỗ trợ CRLF Windows, USB, TCP Tailscale, nhận diện `device` / `offline` / `unauthorized`).
  - `connect_tcp(addr)` kiểm tra định dạng `<host>:<port>` rồi chạy `adb connect <addr>`.
  - `query_display_size(serial)` parse `adb -s <serial> shell wm size` (ưu tiên `Override size`, fallback `Physical size`).
  - `launch_android_agent(serial, cfg)` chạy `am start -n com.scft.mirroragent/.MainActivity` kèm extras cấu hình.
  - `spawn_screenrecord(serial, width, height, bitrate, time_limit_secs)` chạy `adb -s <serial> exec-out screenrecord --output-format=h264 ... -`.

### 4.4. `mirror-capture` (3 Backend Thu thập Màn hình)
- Kiểu dữ liệu thống nhất:
  - `BackendKind`: `MediaProjection`, `AdbScreenrecord`, `MockLoopback`.
  - `StreamConfig`: `max_size: u32` (mặc định `1280`), `bitrate_bps: u32` (mặc định `4_000_000`), `fps: u16` (mặc định `30`), `socket_name: String` (mặc định `"scft_mirror_v1"`).
  - `EncodedPacket`: `StreamConfigured { width, height, codec, device_name }`, `H264AccessUnit { pts_us, is_keyframe, is_config, data: Bytes }`, `RawRgba { pts_us, width, height, rgba: Bytes }`, `RttUpdate { rtt_ms: f32 }`, `Status(String)`.
- **3 Backends**:
  1. **`MediaProjectionSource` (Chính thức)**: mở `AdbTunnelGuard` → kết nối `127.0.0.1:<local_port>` (có vòng thử lại mỗi 300ms trong lúc chờ người dùng bấm xác nhận trên điện thoại, thoát ngay khi nhận cờ stop) → bắt tay `SCMR v1` → đọc stream + gửi `Ping` mỗi 2 giây tính RTT.
  2. **`ScreenrecordFallbackSource` (Dự phòng chạy ngay không cần APK)**: truy vấn `wm size`, tính kích thước chẵn bội số 16 không vượt quá `max_size`, stream `adb exec-out screenrecord --output-format=h264 --time-limit 180 -` qua `AnnexBSplitter`, và tự nối lại đoạn kế tiếp mượt mà khi chạm giới hạn 180 giây.
  3. **`MockLoopbackSource` (Kiểm thử không cần điện thoại)**: dựng TCP Server + Client `SCMR v1` nội bộ trên `127.0.0.1:0`, phát khung hình động `RawRgbaFrame` 360×640 ở 30 FPS kèm `Ping`/`Pong` để kiểm chứng trọn vẹn giao thức, pipeline và giao diện GPU.

### 4.5. `mirror-decoder` (Windows Media Foundation H.264 MFT + NV12→RGBA)
- **Trait `VideoDecoder`** dễ mở rộng sau này (`decode_h264`, `flush`, `backend_name`).
- **`MfH264Decoder` (`#[cfg(target_os = "windows")]`, dùng `windows 0.62`)**:
  - Chạy cố định trên **Decoder Thread** riêng với COM MTA (`CoInitializeEx(None, COINIT_MULTITHREADED)` + `MFStartup(MF_VERSION, MFSTARTUP_LITE)` bọc trong RAII `Drop`).
  - Khởi tạo `IMFTransform` từ `CLSID_MSH264DecoderMFT` (`CoCreateInstance`).
  - Bật chế độ độ trễ thấp `CODECAPI_AVLowLatencyMode = 1u32` qua `ICodecAPI` (tắt buffer sắp xếp B-frame; fallback nhẹ nhàng nếu driver không hỗ trợ).
  - Thiết lập input `MFVideoFormat_H264` và output `MFVideoFormat_NV12`.
  - Xử lý đầy đủ 3 tình huống đặc thù của Media Foundation:
    1. Đệm `SPS`/`PPS` và chỉ nạp vào MFT khi đã có config + `IDR` đầu tiên.
    2. `MF_E_NOTACCEPTING`: rút hết frame output bằng `ProcessOutput` trước khi gọi lại `ProcessInput`.
    3. `MF_E_TRANSFORM_STREAM_CHANGE`: dò lại `GetOutputAvailableType` chọn `MFVideoFormat_NV12`, gọi `SetOutputType`, đọc `MF_MT_FRAME_SIZE`, `MF_MT_MINIMUM_DISPLAY_APERTURE` (xử lý crop 1088→1080), và `MF_MT_DEFAULT_STRIDE` / `IMF2DBuffer::Lock2D`.
    4. Xử lý `MFT_OUTPUT_STREAM_PROVIDES_SAMPLES` qua `GetOutputStreamInfo(0)` và luôn giải phóng `ManuallyDrop::into_inner` cho `pSample` & `pEvents` tránh rò rỉ COM refcount.
- **`color.rs`**: chuyển đổi `nv12_to_rgba` bằng số nguyên cố định (fixed-point, hỗ trợ stride padding & crop aperture).

### 4.6. `mirror-app` (Ứng dụng Desktop `eframe 0.31` + `wgpu`)
- **Kiến trúc luồng & Backpressure (`pipeline.rs`)**:
  - `Capture Thread` → `crossbeam_channel::bounded(8)` (bỏ frame delta cũ khi đầy nhưng luôn giữ `VideoConfig` / `VideoKeyframe` để không làm vỡ luồng H.264) → `Decoder Thread` (khởi tạo COM + `MfH264Decoder` cố định trên duy nhất thread này) → `Arc<Mutex<LatestFrameSlot>>` + `egui_ctx.request_repaint()` → `UI Thread` upload texture GPU (`wgpu`).
  - Tín hiệu dừng qua `Arc<AtomicBool>` đảm bảo tắt gọn và `AdbTunnelGuard` luôn gỡ `adb forward` kể cả khi đóng cửa sổ trực tiếp (`on_exit`).
- **Giao diện (`ui.rs`)**:
  - Bảng điều khiển bên trái: danh sách thiết bị ADB + Refresh, ô kết nối ADB TCP (`ip:port`), chọn Backend (`Android MediaProjection`, `ADB Screenrecord`, `Mock Loopback`), chọn Độ phân giải tối đa (`720p` / `1080p` / `Gốc`), Bitrate (`2` / `4` / `8` Mbps), FPS (`30` / `60`), nút **Bắt đầu / Dừng chiếu** và nút **Mở Android Agent**.
  - Viewport trung tâm hiển thị video qua `egui::TextureHandle`, giữ đúng tỉ lệ khi resize hoặc xoay dọc/ngang, kèm trạng thái hướng dẫn rõ ràng.
  - Thanh Telemetry HUD: Trạng thái, Backend, Decoder (`Windows MF H.264` / `Raw RGBA`), Độ phân giải, FPS, thời gian decode (ms), RTT (ms), số frame đã giải mã / bị bỏ qua.

### 4.7. `rust-mirror/android-agent/` (Android `MediaProjection` API — Kotlin/Gradle, API 29–35)
- `AndroidManifest.xml`: khai báo `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_MEDIA_PROJECTION`, `POST_NOTIFICATIONS`, và `<service android:name=".ScreenCaptureService" android:foregroundServiceType="mediaProjection" android:exported="false" />`.
- `MainActivity.kt`: kiểm tra quyền thông báo (Android 13+), gọi `MediaProjectionManager.createScreenCaptureIntent()` để xin quyền tường minh của người dùng, nhận token dùng 1 lần và khởi động `ScreenCaptureService`.
- `ScreenCaptureService.kt`: gọi `startForeground(NOTIF_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION)` **trước** `getMediaProjection()`, đăng ký `MediaProjection.Callback.onStop()` để dọn sạch `VirtualDisplay`, `MediaCodec`, `LocalServerSocket`, và `stopSelf()` khi người dùng thu hồi quyền hoặc khóa màn hình (Android 14/15).
- `ScreenEncoder.kt`: `MediaCodec.createEncoderByType(MIMETYPE_VIDEO_AVC)` (`COLOR_FormatSurface`) gắn với `VirtualDisplay` (`DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR`), bắt `BUFFER_FLAG_CODEC_CONFIG` (SPS/PPS), `BUFFER_FLAG_KEY_FRAME` (IDR), P-frame, và hỗ trợ `requestSyncFrame()`.
- `SocketServer.kt` + `MirrorProtocol.kt`: lắng nghe `LocalServerSocket("scft_mirror_v1")`, chỉ cho phép 1 kết nối chủ động (trả `BUSY` nếu đang bận), bắt tay `SCMR v1`, trả lời `Ping`→`Pong`, xử lý `RequestKeyframe` và `StopStream`.

### 4.8. Tài liệu & ADR
- `rust-mirror/ARCHITECTURE.md` & `rust-mirror/README.md`: tài liệu kiến trúc chi tiết, đặc tả nhị phân `SCMR v1`, hướng dẫn chạy 3 chế độ và build APK.
- `.agents/knowledge/decisions/ADR-0001-rust-screen-mirroring-architecture.md`: ADR ghi nhận quyết định thiết kế, phương án đã cân nhắc và ranh giới bảo mật, cùng cập nhật `.agents/context/` và `.agents/tasks/current-task.md` sau khi kiểm thử xong.

---

## 5. Rủi ro Kỹ thuật đã lường trước & Cách xử lý

1. **Stride & Crop 16-pixel của Windows Media Foundation (`1080` → `1088`)**: Microsoft H.264 MFT giải mã theo khối macroblock 16×16 nên buffer NV12 có chiều cao bộ nhớ 1088 và `MF_MT_DEFAULT_STRIDE` có thể lớn hơn `width`. Phải đọc `MF_MT_MINIMUM_DISPLAY_APERTURE` và `MF_MT_DEFAULT_STRIDE` / `IMF2DBuffer::Lock2D` để cắt đúng vùng hiển thị, tránh viền xanh lá ở cạnh dưới.
2. **Rò rỉ COM refcount ở `MFT_OUTPUT_DATA_BUFFER` trong `windows 0.62`**: các trường `pSample` và `pEvents` dùng `ManuallyDrop<Option<...>>`. Luôn gọi `ManuallyDrop::into_inner` sau `ProcessOutput` để Rust tự `Drop` COM interface.
3. **Nạp P-frame trước SPS/PPS vào MFT**: Decoder sẽ lỗi hoặc không xuất ảnh nếu thiếu config ban đầu. `AnnexBSplitter` và `MfH264Decoder` luôn đệm `SPS` + `PPS` và chỉ bắt đầu giải mã từ `IDR` đầu tiên.
4. **Giới hạn 180 giây của `adb screenrecord`**: `ScreenrecordFallbackSource` tự phát hiện EOF sạch khi hết `time-limit` và khởi chạy lại đoạn kế tiếp kèm SPS/PPS mới mà không sập phiên chiếu.
5. **Android 14/15 `SecurityException` với `MediaProjection`**: bắt buộc gọi `startForeground(..., FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION)` trước `getMediaProjection()`, không dùng lại `Intent` token, và dọn sạch tài nguyên trong `MediaProjection.Callback.onStop()`.

---

## 6. Kế hoạch Kiểm thử & Xác minh (Verification Plan)

### 6.1. Kiểm thử tự động (chạy trực tiếp bằng Cargo trên máy Windows)
Tại `D:\project\scft\rust-mirror\`:
```powershell
cargo check --workspace --all-targets
cargo test --workspace
cargo build --workspace
```
**Phạm vi test tự động bắt buộc đạt**:
- `mirror-protocol`: roundtrip `ClientHello`/`ServerHello` và mọi frame `SCMR v1`; từ chối `MAGIC` sai, `version` sai, frame type không hỗ trợ (gồm cả `0x30`), `payload_len > 8 MiB`, `device_name_len > 128`; `AnnexBSplitter` xử lý hỗn hợp start code 3/4-byte bị chia mảnh và ghép SPS/PPS vào IDR.
- `mirror-adb`: parse `adb devices -l` (USB, TCP Tailscale, `unauthorized`, `offline`, CRLF), parse `wm size` và làm tròn bội số 16; kiểm tra allowlist `validate_serial` / `validate_abstract_name`.
- `mirror-decoder`: unit test `nv12_to_rgba` với màu chuẩn + kiểm tra stride padding & crop `1080/1088`; integration test khởi tạo thực tế `MfH264Decoder` trên Windows Media Foundation + giải mã/flush sạch không leak COM.
- `mirror-capture`: integration test `MockLoopbackSource` chạy qua TCP loopback `SCMR v1`, xác minh nhận `StreamConfigured` + nhiều khung `RawRgba` + `RttUpdate` và dừng sạch.
- Kiểm tra vệ sinh Git: `git status --short` xác nhận không sửa `src/`, `pom.xml`, và `.agents/` vẫn bị ignore.

### 6.2. Kiểm thử thủ công (Manual Verification)
1. **Không cần điện thoại (Mock Loopback)**: chạy `cargo run -p mirror-app`, chọn **Mock Loopback** → bấm **Bắt đầu chiếu** → xác nhận hiển thị khung động ~30 FPS trên GPU và thông số HUD.
2. **Với điện thoại thật chưa cần cài APK (ADB Screenrecord Fallback)**: cắm USB bật USB Debugging hoặc `adb connect <ip:port>`, chọn thiết bị + **ADB Screenrecord** → bấm **Bắt đầu chiếu** → xác nhận màn hình điện thoại hiển thị thời gian thực trên PC qua Windows Media Foundation H.264.
3. **Với Android MediaProjection Agent chính thức (khi có JDK 17 + Android SDK)**: build `rust-mirror/android-agent/` (`./gradlew assembleDebug`), cài APK lên điện thoại, chọn **Android MediaProjection** → **Mở Android Agent** → xác nhận hộp thoại ghi màn hình → **Bắt đầu chiếu**.
