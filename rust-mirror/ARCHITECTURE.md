# SCFT Rust Screen Mirroring — Architecture Specification (`rust-mirror/`)

## 1. Scope & Workspace Isolation

`rust-mirror/` is an independent Cargo workspace (`edition = "2024"`, `resolver = "2"`) and Android Kotlin/Gradle companion module implementing real-time **Android → Windows** screen mirroring. It shares **no** build files or runtime state with the JavaFX prototype in the repository root (`pom.xml`, `src/`).

---

## 2. Crate & Module Boundaries

| Module | Path | Responsibility |
| :--- | :--- | :--- |
| **`mirror-protocol`** | `crates/mirror-protocol/` | `SCMR v1` binary handshake & frame codec (`wire.rs`) + streaming H.264 Annex-B splitter (`annexb.rs`) with SPS/PPS caching and IDR prepending. |
| **`mirror-adb`** | `crates/mirror-adb/` | Direct `adb` process wrapper (`AdbClient`, no shell), strict `serial`/`socket_name`/`host:port` allowlist validators, `adb devices -l` / `wm size` parsers, RAII `AdbTunnelGuard` (`adb forward tcp:0 localabstract:...`). |
| **`mirror-capture`** | `crates/mirror-capture/` | Three capture backends (`MediaProjection`, `AdbScreenrecord`, `MockLoopback`), bounded backpressure queue helper, `Ping`/`Pong` RTT telemetry, `CaptureHandle` lifecycle. |
| **`mirror-decoder`** | `crates/mirror-decoder/` | `VideoDecoder` trait, fixed-point `nv12_to_rgba` with stride & crop aperture support (`color.rs`), and Windows Media Foundation `CLSID_MSH264DecoderMFT` (`windows_mf.rs`). |
| **`mirror-app`** | `crates/mirror-app/` | Desktop GUI (`eframe 0.31` + `egui 0.31` + `wgpu 24`), `MirrorPipeline` thread orchestration (`pipeline.rs`), live HUD telemetry (`metrics.rs`), and Vietnamese control panel (`ui.rs`). |
| **`android-agent`** | `android-agent/` | Android Kotlin/Gradle app (API 29–35) using `MediaProjection` + `ForegroundService` (`mediaProjection`) + `MediaCodec` H.264 + `LocalServerSocket("scft_mirror_v1")`. |

---

## 3. Wire Protocol (`SCMR v1`)

All integers are **Big-Endian**.

### 3.1. Handshake
1. **ClientHello (30 bytes fixed)**:
   `[magic: "SCMR" (4B)][version: u16 = 1][session_token: u64][requested_width: u32][requested_height: u32][requested_fps: u16][requested_bitrate: u32][flags: u16]`
2. **ServerHello (20 bytes + UTF-8 `device_name`, `name_len <= 128`)**:
   `[magic: "SCMR" (4B)][version: u16 = 1][status: u8][codec: u8][width: u32][height: u32][rotation_deg: u16][name_len: u16][device_name: utf8[name_len]]`
   - `status`: `0 = Ok`, `1 = ConsentRequired`, `2 = Busy`, `3 = UnsupportedVersion`, `4 = EncoderError`
   - `codec`: `1 = H264AnnexB`, `2 = RawRgba`

### 3.2. Framing
Every post-handshake frame begins with a **16-byte `FrameHeader`**:
`[frame_type: u8][flags: u8][reserved: u16 = 0][pts_us: u64][payload_len: u32]`

| Opcode | Name | Payload |
| :--- | :--- | :--- |
| `0x01` | `VideoConfig` | H.264 Annex-B `SPS` + `PPS` |
| `0x02` | `VideoKeyframe` | H.264 Annex-B IDR frame |
| `0x03` | `VideoDelta` | H.264 Annex-B non-IDR P-frame |
| `0x04` | `RawRgbaFrame` | `[width: u32][height: u32][rgba bytes]` |
| `0x10` | `Ping` | `[timestamp_us: u64]` |
| `0x11` | `Pong` | `[timestamp_us: u64]` |
| `0x12` | `StreamMeta` | `[width: u32][height: u32][rotation_deg: u16]` |
| `0x20` | `RequestKeyframe` | Empty |
| `0x21` | `StopStream` | Empty |
| `0x30..=0x3F` | *(Reserved for future input/control)* | Rejected with `ProtocolError::UnsupportedFrameType` |

---

## 4. Threading & Memory Lifecycle

1. **Capture Thread (`mirror-capture-*`)**:
   - Owns `AdbTunnelGuard` (for `MediaProjection`), `adb exec-out screenrecord` child process + killer monitor (for `AdbScreenrecord`), or internal TCP loopback client/server (for `MockLoopback`).
   - Sends `EncodedPacket` into a bounded channel (`capacity = 8`). Critical packets (`StreamConfigured`, `VideoConfig`, `VideoKeyframe`, `Status`, `Error`) wait cleanly until delivered or stopped; excess `VideoDelta` / `RawRgba` frames drop immediately under backpressure to prevent latency buildup.
2. **Decoder Thread (`mirror-decoder`)**:
   - Lazily initializes `MfH264Decoder` inside this single thread with **COM MTA** (`CoInitializeEx(COINIT_MULTITHREADED)` + `MFStartup(MF_VERSION, MFSTARTUP_LITE)`).
   - Drops `IMFTransform` and all COM objects **before** `ComMfGuard::drop` runs `MFShutdown()` and `CoUninitialize()`.
   - Writes decoded RGBA frames into `Arc<Mutex<LatestFrameSlot>>` and wakes the UI via `egui::Context::request_repaint()`.
3. **UI Thread (`mirror-app`)**:
   - Uploads the newest frame sequence to an `egui::TextureHandle` (`wgpu` DX12/Vulkan backend) and scales proportionally to preserve aspect ratio across portrait/landscape transitions.
   - `App::on_exit()` stops `MirrorPipeline`, guaranteeing `AdbTunnelGuard::drop()` executes `adb forward --remove`.

---

## 5. Security & Trust-Boundary Controls

- **Bounded Parsing**: `payload_len <= 8 MiB` (`MAX_FRAME_PAYLOAD`), `device_name <= 128` bytes, `reserved == 0`, and `width * height * 4 == payload.len()` are checked **before** heap allocation.
- **No Shell Execution**: Every `adb` invocation uses `Command::new(&adb_path).args(...)` (`CREATE_NO_WINDOW` on Windows) after validating `serial`, `abstract_name`, and `host:port` against strict ASCII allowlists. Never invokes `adb kill-server`.
- **Android User Consent**: `MainActivity` always launches `MediaProjectionManager.createScreenCaptureIntent()`, uses one-shot projection tokens, calls `startForeground(..., FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION)` prior to `getMediaProjection()`, and cleans up immediately in `MediaProjection.Callback.onStop()`.
- **No Reverse Input in v1**: Touch/keyboard injection opcodes (`0x30..=0x3F`) are unimplemented and rejected at the frame codec boundary pending a dedicated security ADR.
