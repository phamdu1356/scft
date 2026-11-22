//! Desktop `egui` interface for ADB device management, capture controls, GPU viewport, and HUD.

use std::thread;

use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::App;
use egui::{
    Align, Color32, ColorImage, CornerRadius, Layout, Margin, RichText, Stroke, TextureHandle,
    TextureOptions, Vec2,
};
use mirror_adb::{AdbClient, AdbDevice, DeviceState};
use mirror_capture::{BackendKind, CaptureError, StreamConfig};
use mirror_protocol::DEFAULT_SOCKET_NAME;

use crate::metrics::TelemetrySnapshot;
use crate::pipeline::MirrorPipeline;
use crate::theme::{NoticeKind, ThemePalette, apply_theme};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResolutionPreset {
    P720,
    P1080,
    Native,
}

impl ResolutionPreset {
    fn max_size(self) -> u32 {
        match self {
            Self::P720 => 1280,
            Self::P1080 => 1920,
            Self::Native => 0,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::P720 => "720p (1280px)",
            Self::P1080 => "1080p (1920px)",
            Self::Native => "Gốc (Native)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewportFit {
    FitWindow,
    NativeScale,
}

#[derive(Debug, Clone)]
struct Notice {
    kind: NoticeKind,
    text: String,
}

impl Notice {
    fn info(text: impl Into<String>) -> Self {
        Self {
            kind: NoticeKind::Info,
            text: text.into(),
        }
    }

    fn success(text: impl Into<String>) -> Self {
        Self {
            kind: NoticeKind::Success,
            text: text.into(),
        }
    }

    fn warning(text: impl Into<String>) -> Self {
        Self {
            kind: NoticeKind::Warning,
            text: text.into(),
        }
    }

    fn error(text: impl Into<String>) -> Self {
        Self {
            kind: NoticeKind::Error,
            text: text.into(),
        }
    }
}

enum AdbTaskResult {
    Refreshed {
        adb: Option<AdbClient>,
        adb_path: Option<String>,
        devices: Vec<AdbDevice>,
        notice: Option<Notice>,
    },
    TcpConnected(Result<String, String>),
    AgentLaunched(Result<(), String>),
}

pub struct MirrorApp {
    adb: Option<AdbClient>,
    adb_path: Option<String>,
    devices: Vec<AdbDevice>,
    selected_serial: Option<String>,
    tcp_addr_input: String,
    backend: BackendKind,
    resolution: ResolutionPreset,
    bitrate_mbps: u32,
    fps: u16,
    pipeline: Option<MirrorPipeline>,
    last_telemetry: TelemetrySnapshot,
    video_texture: Option<TextureHandle>,
    uploaded_seq: u64,
    notice: Option<Notice>,
    dark_mode: bool,
    show_sidebar: bool,
    viewport_fit: ViewportFit,
    adb_busy: bool,
    adb_tx: Sender<AdbTaskResult>,
    adb_rx: Receiver<AdbTaskResult>,
}

impl MirrorApp {
    pub fn new(ctx: egui::Context) -> Self {
        let (adb_tx, adb_rx) = unbounded();
        let mut app = Self {
            adb: None,
            adb_path: None,
            devices: Vec::new(),
            selected_serial: None,
            tcp_addr_input: String::new(),
            backend: BackendKind::MockLoopback,
            resolution: ResolutionPreset::P720,
            bitrate_mbps: 4,
            fps: 30,
            pipeline: None,
            last_telemetry: TelemetrySnapshot::default(),
            video_texture: None,
            uploaded_seq: 0,
            notice: None,
            dark_mode: true,
            show_sidebar: true,
            viewport_fit: ViewportFit::FitWindow,
            adb_busy: false,
            adb_tx,
            adb_rx,
        };
        app.refresh_devices_async(&ctx);
        app
    }

    fn refresh_devices_async(&mut self, ctx: &egui::Context) {
        if self.adb_busy {
            return;
        }
        self.adb_busy = true;
        let tx = self.adb_tx.clone();
        let repaint = ctx.clone();

        thread::Builder::new()
            .name("adb-refresh".into())
            .spawn(move || {
                let result = match AdbClient::detect() {
                    Ok(client) => {
                        let path = client.adb_path().display().to_string();
                        match client.list_devices() {
                            Ok(list) => AdbTaskResult::Refreshed {
                                adb: Some(client),
                                adb_path: Some(path),
                                devices: list,
                                notice: None,
                            },
                            Err(err) => AdbTaskResult::Refreshed {
                                adb: Some(client),
                                adb_path: Some(path),
                                devices: Vec::new(),
                                notice: Some(Notice::warning(format!(
                                    "Không liệt kê được thiết bị ADB: {err}"
                                ))),
                            },
                        }
                    }
                    Err(err) => AdbTaskResult::Refreshed {
                        adb: None,
                        adb_path: None,
                        devices: Vec::new(),
                        notice: Some(Notice::warning(format!(
                            "Chưa tìm thấy adb.exe ({err}). Bạn vẫn có thể chạy chế độ Mock Loopback."
                        ))),
                    },
                };
                let _ = tx.send(result);
                repaint.request_repaint();
            })
            .ok();
    }

    fn connect_tcp_async(&mut self, ctx: &egui::Context) {
        let addr = self.tcp_addr_input.trim().to_owned();
        if addr.is_empty() {
            self.notice = Some(Notice::warning(
                "Hãy nhập địa chỉ ADB TCP (ví dụ 100.115.117.61:5555).",
            ));
            return;
        }
        let Some(client) = self.adb.clone() else {
            self.notice = Some(Notice::error(
                "Không tìm thấy adb.exe trên hệ thống. Hãy cài Android Platform-Tools.",
            ));
            return;
        };
        if self.adb_busy {
            return;
        }
        self.adb_busy = true;
        self.notice = Some(Notice::info(format!("Đang kết nối ADB TCP tới {addr}...")));

        let tx = self.adb_tx.clone();
        let repaint = ctx.clone();
        thread::Builder::new()
            .name("adb-connect-tcp".into())
            .spawn(move || {
                let res = client
                    .connect_tcp(&addr)
                    .map(|msg| msg.trim().to_owned())
                    .map_err(|err| err.to_string());
                let _ = tx.send(AdbTaskResult::TcpConnected(res));
                repaint.request_repaint();
            })
            .ok();
    }

    fn launch_agent_async(&mut self, ctx: &egui::Context) {
        let Some(client) = self.adb.clone() else {
            self.notice = Some(Notice::error("Chưa tìm thấy adb.exe."));
            return;
        };
        let Some(serial) = self.selected_serial.clone() else {
            self.notice = Some(Notice::warning("Hãy chọn một thiết bị Android trước."));
            return;
        };
        if self.adb_busy {
            return;
        }
        self.adb_busy = true;
        let max_size = self.resolution.max_size();
        let bitrate = self.bitrate_mbps * 1_000_000;
        let fps = self.fps;
        let tx = self.adb_tx.clone();
        let repaint = ctx.clone();

        thread::Builder::new()
            .name("adb-launch-agent".into())
            .spawn(move || {
                let res = client
                    .launch_android_agent(&serial, max_size, bitrate, fps, DEFAULT_SOCKET_NAME)
                    .map_err(|err| err.to_string());
                let _ = tx.send(AdbTaskResult::AgentLaunched(res));
                repaint.request_repaint();
            })
            .ok();
    }

    fn poll_adb_tasks(&mut self, ctx: &egui::Context) {
        while let Ok(res) = self.adb_rx.try_recv() {
            self.adb_busy = false;
            match res {
                AdbTaskResult::Refreshed {
                    adb,
                    adb_path,
                    devices,
                    notice,
                } => {
                    self.adb = adb;
                    self.adb_path = adb_path;
                    if let Some(first_ready) = devices.iter().find(|d| d.state.is_ready()) {
                        if self
                            .selected_serial
                            .as_ref()
                            .is_none_or(|sel| !devices.iter().any(|d| &d.serial == sel))
                        {
                            self.selected_serial = Some(first_ready.serial.clone());
                        }
                    } else if !devices.is_empty() && self.selected_serial.is_none() {
                        self.selected_serial = Some(devices[0].serial.clone());
                    } else if devices.is_empty() {
                        self.selected_serial = None;
                    }
                    self.devices = devices;
                    if let Some(n) = notice {
                        self.notice = Some(n);
                    }
                }
                AdbTaskResult::TcpConnected(Ok(msg)) => {
                    let clean = if msg.is_empty() {
                        "Đã gửi lệnh kết nối ADB TCP.".to_owned()
                    } else {
                        msg
                    };
                    let lower = clean.to_ascii_lowercase();
                    let is_fail = lower.contains("cannot")
                        || lower.contains("unable")
                        || lower.contains("failed")
                        || lower.contains("refused");
                    self.notice = Some(if is_fail {
                        Notice::error(format!("Kết nối ADB TCP chưa thành công: {clean}"))
                    } else {
                        Notice::success(clean)
                    });
                    self.refresh_devices_async(ctx);
                }
                AdbTaskResult::TcpConnected(Err(err)) => {
                    self.notice = Some(Notice::error(format!("Kết nối ADB TCP thất bại: {err}")));
                }
                AdbTaskResult::AgentLaunched(Ok(())) => {
                    self.notice = Some(Notice::success(
                        "Đã mở Android Agent trên điện thoại. Hãy bấm cấp quyền chia sẻ màn hình rồi nhấn Bắt đầu chiếu.",
                    ));
                }
                AdbTaskResult::AgentLaunched(Err(err)) => {
                    self.notice = Some(Notice::error(format!(
                        "Không mở được Android Agent (hãy chắc chắn APK đã được cài): {err}"
                    )));
                }
            }
        }
    }

    fn selected_device(&self) -> Option<&AdbDevice> {
        let serial = self.selected_serial.as_deref()?;
        self.devices.iter().find(|d| d.serial == serial)
    }

    fn start_block_reason(&self) -> Option<&'static str> {
        if self.backend == BackendKind::MockLoopback {
            return None;
        }
        if self.adb.is_none() {
            return Some("Chưa tìm thấy adb.exe. Chuyển sang Mock Loopback hoặc cài Platform-Tools.");
        }
        match self.selected_device() {
            None => Some("Chưa có thiết bị Android nào được chọn. Cắm USB hoặc kết nối ADB TCP trước."),
            Some(dev) if dev.state == DeviceState::Unauthorized => {
                Some("Thiết bị chưa cấp quyền USB Debugging. Hãy xác nhận hộp thoại trên điện thoại rồi bấm Làm mới.")
            }
            Some(dev) if !dev.state.is_ready() => {
                Some("Thiết bị đang ở trạng thái Offline. Hãy kiểm tra cáp USB / mạng rồi bấm Làm mới.")
            }
            Some(_) => None,
        }
    }

    fn start_mirror(&mut self, ctx: &egui::Context) {
        self.stop_mirror();
        self.video_texture = None;
        self.uploaded_seq = 0;

        let cfg = StreamConfig {
            max_size: self.resolution.max_size(),
            bitrate_bps: self.bitrate_mbps * 1_000_000,
            fps: self.fps,
            socket_name: DEFAULT_SOCKET_NAME.to_owned(),
            serial: self.selected_serial.clone(),
        };
        match MirrorPipeline::start(self.backend, cfg, ctx.clone()) {
            Ok(pipe) => {
                self.notice = None;
                self.last_telemetry = pipe.metrics().lock().clone();
                self.pipeline = Some(pipe);
            }
            Err(err) => {
                self.notice = Some(Notice::error(friendly_capture_error(&err)));
            }
        }
    }

    fn stop_mirror(&mut self) {
        if let Some(mut pipe) = self.pipeline.take() {
            pipe.stop();
            self.last_telemetry = pipe.metrics().lock().clone();
            self.last_telemetry.is_streaming = false;
            self.last_telemetry.status_text = "Đã dừng trình chiếu".into();
        }
    }

    fn poll_pipeline(&mut self, ctx: &egui::Context) {
        let mut finished = false;
        if let Some(pipe) = &self.pipeline {
            pipe.sync_dropped_count();
            self.last_telemetry = pipe.metrics().lock().clone();
            finished = pipe.is_finished();

            let latest = {
                let slot = pipe.slot().lock();
                if slot.seq != self.uploaded_seq {
                    slot.frame.as_ref().map(|f| (slot.seq, f.clone()))
                } else {
                    None
                }
            };

            if let Some((seq, frame)) = latest {
                let image = ColorImage::from_rgba_unmultiplied(
                    [frame.width as usize, frame.height as usize],
                    &frame.rgba,
                );
                match &mut self.video_texture {
                    Some(handle) => handle.set(image, TextureOptions::LINEAR),
                    None => {
                        self.video_texture = Some(ctx.load_texture(
                            "scft_mirror_frame",
                            image,
                            TextureOptions::LINEAR,
                        ));
                    }
                }
                self.uploaded_seq = seq;
            }
        }

        if finished {
            if let Some(mut pipe) = self.pipeline.take() {
                pipe.stop();
                self.last_telemetry = pipe.metrics().lock().clone();
                self.last_telemetry.is_streaming = false;
                if let Some(err) = self.last_telemetry.last_error.clone() {
                    self.notice = Some(Notice::error(err));
                }
            }
        }
    }

    fn render_top_bar(&mut self, ctx: &egui::Context, p: &ThemePalette) {
        let is_running = self.pipeline.is_some();
        let (dot_color, pill_text) = if is_running && self.last_telemetry.is_streaming {
            (p.success, "Đang chiếu")
        } else if is_running {
            (p.warning, "Đang kết nối...")
        } else if self.last_telemetry.has_error {
            (p.danger, "Lỗi luồng")
        } else {
            (p.text_muted, "Sẵn sàng")
        };

        egui::TopBottomPanel::top("top_header")
            .frame(
                egui::Frame::new()
                    .fill(p.top_bar_bg)
                    .stroke(Stroke::new(1.0_f32, p.card_stroke))
                    .inner_margin(Margin::symmetric(14, 9)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("SCFT Mirror").strong().size(16.0));
                    p.chip_frame().show(ui, |ui| {
                        ui.label(RichText::new("Rust · wgpu").small().color(p.text_muted));
                    });

                    ui.add_space(6.0);
                    p.chip_frame().show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(8.0), egui::Sense::hover());
                            ui.painter().circle_filled(rect.center(), 4.0, dot_color);
                            ui.label(RichText::new(pill_text).small().strong());
                        });
                    });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let theme_lbl = if self.dark_mode {
                            "Giao diện sáng"
                        } else {
                            "Giao diện tối"
                        };
                        if ui.button(theme_lbl).clicked() {
                            self.dark_mode = !self.dark_mode;
                            apply_theme(ctx, self.dark_mode);
                        }

                        let sidebar_lbl = if self.show_sidebar {
                            "Ẩn bảng điều khiển"
                        } else {
                            "Hiện bảng điều khiển"
                        };
                        if ui.button(sidebar_lbl).clicked() {
                            self.show_sidebar = !self.show_sidebar;
                        }

                        if self.video_texture.is_some() {
                            let zoom_lbl = match self.viewport_fit {
                                ViewportFit::FitWindow => "Tỷ lệ: Vừa khung",
                                ViewportFit::NativeScale => "Tỷ lệ: 1:1 gốc",
                            };
                            if ui
                                .button(zoom_lbl)
                                .on_hover_text("Chuyển giữa vừa cửa sổ và kích thước điểm ảnh gốc 1:1")
                                .clicked()
                            {
                                self.viewport_fit = match self.viewport_fit {
                                    ViewportFit::FitWindow => ViewportFit::NativeScale,
                                    ViewportFit::NativeScale => ViewportFit::FitWindow,
                                };
                            }
                        }
                    });
                });
            });
    }

    fn render_sidebar(&mut self, ctx: &egui::Context, p: &ThemePalette) {
        let is_running = self.pipeline.is_some();

        egui::SidePanel::left("controls_panel")
            .resizable(true)
            .default_width(324.0)
            .min_width(284.0)
            .max_width(430.0)
            .frame(
                egui::Frame::new()
                    .fill(p.panel_bg)
                    .stroke(Stroke::new(1.0_f32, p.card_stroke))
                    .inner_margin(Margin::symmetric(12, 12)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        // ---- Card 1: ADB Devices ----
                        p.card_frame().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Thiết bị Android (ADB)").strong().size(14.0));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if self.adb_busy {
                                        ui.add(egui::Spinner::new().size(15.0));
                                    } else if ui.small_button("Làm mới").clicked() {
                                        self.refresh_devices_async(ctx);
                                    }
                                });
                            });

                            ui.add_space(2.0);
                            let (adb_color, adb_badge) = if self.adb.is_some() {
                                (p.success, "ADB sẵn sàng")
                            } else {
                                (p.warning, "Chưa tìm thấy ADB")
                            };
                            let badge_resp = ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let (rect, _) =
                                    ui.allocate_exact_size(Vec2::splat(7.0), egui::Sense::hover());
                                ui.painter().circle_filled(rect.center(), 3.5, adb_color);
                                ui.label(RichText::new(adb_badge).small().color(p.text_muted));
                            });
                            if let Some(path) = &self.adb_path {
                                badge_resp.response.on_hover_text(format!("Đường dẫn: {path}"));
                            }

                            ui.add_space(6.0);
                            let selected_label = self
                                .selected_device()
                                .map(AdbDevice::display_label)
                                .unwrap_or_else(|| {
                                    if self.devices.is_empty() {
                                        "Chưa có thiết bị kết nối".into()
                                    } else {
                                        "Chọn thiết bị...".into()
                                    }
                                });

                            egui::ComboBox::from_id_salt("adb_device_combo")
                                .selected_text(selected_label)
                                .width(ui.available_width())
                                .show_ui(ui, |ui| {
                                    if self.devices.is_empty() {
                                        ui.label(
                                            RichText::new("Cắm USB hoặc nhập IP:Port bên dưới")
                                                .small()
                                                .color(p.text_muted),
                                        );
                                    }
                                    for dev in &self.devices {
                                        ui.selectable_value(
                                            &mut self.selected_serial,
                                            Some(dev.serial.clone()),
                                            dev.display_label(),
                                        );
                                    }
                                });

                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("Kết nối không dây (ADB TCP / Tailscale)")
                                    .small()
                                    .color(p.text_muted),
                            );
                            let mut trigger_connect = false;
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let btn_enabled = !self.adb_busy && self.adb.is_some();
                                if ui
                                    .add_enabled(btn_enabled, egui::Button::new("Kết nối"))
                                    .clicked()
                                {
                                    trigger_connect = true;
                                }
                                let edit = ui.add_sized(
                                    Vec2::new(ui.available_width(), 28.0),
                                    egui::TextEdit::singleline(&mut self.tcp_addr_input)
                                        .hint_text("100.115.117.61:5555"),
                                );
                                if btn_enabled
                                    && edit.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                {
                                    trigger_connect = true;
                                }
                            });
                            if trigger_connect {
                                self.connect_tcp_async(ctx);
                            }
                        });

                        ui.add_space(10.0);

                        // ---- Card 2: Capture Backend ----
                        p.card_frame().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new("Nguồn thu màn hình").strong().size(14.0));
                            ui.add_space(4.0);

                            ui.add_enabled_ui(!is_running, |ui| {
                                backend_option(
                                    ui,
                                    p,
                                    &mut self.backend,
                                    BackendKind::MediaProjection,
                                    "Android MediaProjection (APK)",
                                    "Chính thức · độ trễ thấp qua Android Agent",
                                );
                                ui.add_space(4.0);
                                backend_option(
                                    ui,
                                    p,
                                    &mut self.backend,
                                    BackendKind::AdbScreenrecord,
                                    "ADB Screenrecord (Fallback)",
                                    "Chạy ngay qua USB/TCP, không cần cài APK",
                                );
                                ui.add_space(4.0);
                                backend_option(
                                    ui,
                                    p,
                                    &mut self.backend,
                                    BackendKind::MockLoopback,
                                    "Mock Loopback (Thử nghiệm)",
                                    "Kiểm tra giao thức SCMR v1 & GPU không cần ĐT",
                                );
                            });

                            if self.backend == BackendKind::MediaProjection {
                                ui.add_space(8.0);
                                let can_launch = !self.adb_busy
                                    && self.adb.is_some()
                                    && self.selected_device().is_some_and(|d| d.state.is_ready());
                                let resp = ui.add_enabled(
                                    can_launch,
                                    egui::Button::new("Mở Android Agent trên điện thoại")
                                        .min_size(Vec2::new(ui.available_width(), 30.0)),
                                );
                                if resp.clicked() {
                                    self.launch_agent_async(ctx);
                                }
                                if !can_launch {
                                    resp.on_disabled_hover_text(
                                        "Cần chọn thiết bị Android ở trạng thái Sẵn sàng",
                                    );
                                }
                            }
                        });

                        ui.add_space(10.0);

                        // ---- Card 3: Stream Quality ----
                        p.card_frame().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new("Chất lượng luồng").strong().size(14.0));
                            ui.add_space(6.0);

                            ui.add_enabled_ui(!is_running, |ui| {
                                egui::Grid::new("quality_grid")
                                    .num_columns(2)
                                    .spacing([12.0, 10.0])
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new("Độ phân giải").color(p.text_muted),
                                        );
                                        egui::ComboBox::from_id_salt("resolution_combo")
                                            .selected_text(self.resolution.label())
                                            .width(155.0)
                                            .show_ui(ui, |ui| {
                                                for preset in [
                                                    ResolutionPreset::P720,
                                                    ResolutionPreset::P1080,
                                                    ResolutionPreset::Native,
                                                ] {
                                                    ui.selectable_value(
                                                        &mut self.resolution,
                                                        preset,
                                                        preset.label(),
                                                    );
                                                }
                                            });
                                        ui.end_row();

                                        ui.label(RichText::new("Bitrate").color(p.text_muted));
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            for mbps in [2_u32, 4, 8, 12] {
                                                let selected = self.bitrate_mbps == mbps;
                                                if ui
                                                    .selectable_label(selected, format!("{mbps}M"))
                                                    .clicked()
                                                {
                                                    self.bitrate_mbps = mbps;
                                                }
                                            }
                                        });
                                        ui.end_row();

                                        ui.label(RichText::new("Tần số (FPS)").color(p.text_muted));
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 6.0;
                                            for target_fps in [30_u16, 60] {
                                                let selected = self.fps == target_fps;
                                                if ui
                                                    .selectable_label(
                                                        selected,
                                                        format!("{target_fps} FPS"),
                                                    )
                                                    .clicked()
                                                {
                                                    self.fps = target_fps;
                                                }
                                            }
                                        });
                                        ui.end_row();
                                    });
                            });
                        });

                        ui.add_space(12.0);

                        // ---- Primary Action CTA ----
                        if is_running {
                            let stop_btn = egui::Button::new(
                                RichText::new("■  Dừng chiếu")
                                    .strong()
                                    .size(15.0)
                                    .color(Color32::WHITE),
                            )
                            .fill(p.danger)
                            .corner_radius(CornerRadius::same(9))
                            .min_size(Vec2::new(ui.available_width(), 40.0));
                            if ui.add(stop_btn).clicked() {
                                self.stop_mirror();
                            }
                        } else {
                            let block_reason = self.start_block_reason();
                            let start_btn = egui::Button::new(
                                RichText::new("▶  Bắt đầu chiếu")
                                    .strong()
                                    .size(15.0)
                                    .color(Color32::WHITE),
                            )
                            .fill(if block_reason.is_none() {
                                p.accent
                            } else {
                                p.card_stroke
                            })
                            .corner_radius(CornerRadius::same(9))
                            .min_size(Vec2::new(ui.available_width(), 40.0));

                            if ui.add_enabled(block_reason.is_none(), start_btn).clicked() {
                                self.start_mirror(ctx);
                            }

                            if let Some(reason) = block_reason {
                                ui.add_space(4.0);
                                ui.label(RichText::new(reason).small().color(p.text_muted));
                            }
                        }

                        // ---- Dismissible Notice Banner ----
                        let mut dismiss_notice = false;
                        if let Some(notice) = &self.notice {
                            ui.add_space(10.0);
                            let (bg, border, fg) = p.notice_colors(notice.kind);
                            egui::Frame::new()
                                .fill(bg)
                                .stroke(Stroke::new(1.0_f32, border))
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(Margin::same(10))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal_top(|ui| {
                                        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new("×").strong().color(fg),
                                                    )
                                                    .frame(false),
                                                )
                                                .on_hover_text("Đóng thông báo")
                                                .clicked()
                                            {
                                                dismiss_notice = true;
                                            }
                                            ui.with_layout(
                                                Layout::top_down(Align::LEFT),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new(&notice.text)
                                                            .small()
                                                            .color(fg),
                                                    );
                                                },
                                            );
                                        });
                                    });
                                });
                        }
                        if dismiss_notice {
                            self.notice = None;
                        }
                    });
            });
    }

    fn render_bottom_hud(&self, ctx: &egui::Context, p: &ThemePalette) {
        let t = &self.last_telemetry;
        let res_str = if t.width > 0 && t.height > 0 {
            format!("{}×{}", t.width, t.height)
        } else {
            "—".into()
        };
        let rtt_str = t
            .rtt_ms
            .map_or_else(|| "—".into(), |v| format!("{v:.1} ms"));
        let fps_color = if t.fps >= 24.0 {
            p.success
        } else if t.fps > 0.0 {
            p.warning
        } else {
            p.text_muted
        };

        egui::TopBottomPanel::bottom("telemetry_hud")
            .frame(
                egui::Frame::new()
                    .fill(p.hud_bg)
                    .stroke(Stroke::new(1.0_f32, p.card_stroke))
                    .inner_margin(Margin::symmetric(14, 7)),
            )
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 4.0);
                    hud_chip(ui, p, "Trạng thái", &t.status_text, p.text_primary);
                    hud_chip(ui, p, "Backend", &t.backend_name, p.text_primary);
                    hud_chip(ui, p, "Decoder", &t.decoder_name, p.text_primary);
                    hud_chip(ui, p, "Khung hình", &res_str, p.text_primary);
                    hud_chip(ui, p, "FPS", &format!("{:.1}", t.fps), fps_color);
                    hud_chip(
                        ui,
                        p,
                        "Giải mã",
                        &format!("{:.2} ms", t.decode_ms),
                        p.text_primary,
                    );
                    hud_chip(ui, p, "RTT", &rtt_str, p.text_primary);
                    hud_chip(
                        ui,
                        p,
                        "Frames",
                        &format!("{} (bỏ {})", t.decoded_frames, t.dropped_frames),
                        p.text_primary,
                    );
                });
            });
    }

    fn render_stage(&mut self, ctx: &egui::Context, p: &ThemePalette) {
        let is_running = self.pipeline.is_some();

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(p.stage_bg)
                    .inner_margin(Margin::same(18)),
            )
            .show(ctx, |ui| {
                if let Some(tex) = &self.video_texture {
                    let tex_size = tex.size_vec2();
                    match self.viewport_fit {
                        ViewportFit::FitWindow => {
                            let avail = ui.available_size();
                            if let Some(draw_size) = compute_fit_size(avail, tex_size) {
                                let framed_w = draw_size.x + 10.0;
                                let framed_h = draw_size.y + 10.0;
                                let pad_x = ((avail.x - framed_w) * 0.5).max(0.0);
                                let pad_y = ((avail.y - framed_h) * 0.5).max(0.0);
                                ui.add_space(pad_y);
                                ui.horizontal(|ui| {
                                    ui.add_space(pad_x);
                                    egui::Frame::new()
                                        .fill(Color32::BLACK)
                                        .stroke(Stroke::new(1.5_f32, p.bezel_stroke))
                                        .corner_radius(CornerRadius::same(10))
                                        .inner_margin(Margin::same(4))
                                        .show(ui, |ui| {
                                            ui.image((tex.id(), draw_size));
                                        });
                                });
                            }
                        }
                        ViewportFit::NativeScale => {
                            egui::ScrollArea::both()
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    egui::Frame::new()
                                        .fill(Color32::BLACK)
                                        .stroke(Stroke::new(1.5_f32, p.bezel_stroke))
                                        .corner_radius(CornerRadius::same(10))
                                        .inner_margin(Margin::same(3))
                                        .show(ui, |ui| {
                                            ui.image((tex.id(), tex_size));
                                        });
                                });
                        }
                    }
                } else if is_running {
                    let card_w = 360.0_f32.min(ui.available_width());
                    let avail = ui.available_size();
                    let pad_x = ((avail.x - card_w) * 0.5).max(0.0);
                    let pad_y = ((avail.y - 130.0) * 0.45).max(0.0);
                    ui.add_space(pad_y);
                    ui.horizontal(|ui| {
                        ui.add_space(pad_x);
                        p.card_frame().show(ui, |ui| {
                            ui.set_width(card_w - 24.0);
                            ui.vertical_centered(|ui| {
                                ui.add_space(8.0);
                                ui.add(egui::Spinner::new().size(28.0));
                                ui.add_space(10.0);
                                ui.label(
                                    RichText::new(&self.last_telemetry.status_text)
                                        .strong()
                                        .size(15.0),
                                );
                                ui.label(
                                    RichText::new("Đang chờ khung hình đầu tiên từ thiết bị...")
                                        .small()
                                        .color(p.text_muted),
                                );
                                ui.add_space(8.0);
                            });
                        });
                    });
                } else {
                    let mut quick_mock = false;
                    let card_w = 520.0_f32.min(ui.available_width());
                    let avail = ui.available_size();
                    let pad_x = ((avail.x - card_w) * 0.5).max(0.0);
                    let pad_y = ((avail.y - 310.0) * 0.4).max(8.0);

                    ui.add_space(pad_y);
                    ui.horizontal(|ui| {
                        ui.add_space(pad_x);
                        p.card_frame().show(ui, |ui| {
                            ui.set_width(card_w - 24.0);
                            ui.label(
                                RichText::new("Trình chiếu màn hình Android → Windows")
                                    .strong()
                                    .size(19.0),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(
                                    "Chọn nguồn thu ở bảng bên trái rồi nhấn Bắt đầu chiếu.",
                                )
                                .color(p.text_muted),
                            );
                            ui.add_space(12.0);

                            guide_step(
                                ui,
                                p,
                                "1",
                                "Mock Loopback (Thử ngay)",
                                "Kiểm tra toàn bộ luồng SCMR v1, RTT và dựng hình GPU wgpu không cần điện thoại.",
                            );
                            ui.add_space(8.0);
                            guide_step(
                                ui,
                                p,
                                "2",
                                "ADB Screenrecord (Fallback)",
                                "Cắm cáp USB hoặc kết nối ADB TCP/Tailscale rồi chiếu ngay, chưa cần cài APK.",
                            );
                            ui.add_space(8.0);
                            guide_step(
                                ui,
                                p,
                                "3",
                                "Android MediaProjection (Chính thức)",
                                "Mở Android Agent trên điện thoại, cấp quyền chia sẻ màn hình rồi bắt đầu chiếu.",
                            );

                            ui.add_space(14.0);
                            ui.horizontal(|ui| {
                                let quick_btn = egui::Button::new(
                                    RichText::new("▶  Thử nhanh Mock Loopback")
                                        .strong()
                                        .color(Color32::WHITE),
                                )
                                .fill(p.accent)
                                .corner_radius(CornerRadius::same(8))
                                .min_size(Vec2::new(210.0, 34.0));
                                if ui.add(quick_btn).clicked() {
                                    quick_mock = true;
                                }
                            });
                        });
                    });

                    if quick_mock {
                        self.backend = BackendKind::MockLoopback;
                        self.start_mirror(ctx);
                    }
                }
            });
    }
}

impl App for MirrorApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_adb_tasks(ctx);
        self.poll_pipeline(ctx);

        let palette = ThemePalette::for_mode(self.dark_mode);
        self.render_top_bar(ctx, &palette);
        self.render_bottom_hud(ctx, &palette);
        if self.show_sidebar {
            self.render_sidebar(ctx, &palette);
        }
        self.render_stage(ctx, &palette);
    }

    fn on_exit(&mut self) {
        self.stop_mirror();
    }
}

fn backend_option(
    ui: &mut egui::Ui,
    p: &ThemePalette,
    current: &mut BackendKind,
    value: BackendKind,
    title: &str,
    subtitle: &str,
) {
    let selected = *current == value;
    let fill = if selected {
        p.card_selected_bg
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if selected {
        Stroke::new(1.5_f32, p.accent)
    } else {
        Stroke::new(1.0_f32, p.card_stroke)
    };

    let response = egui::Frame::new()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.radio_value(current, value, RichText::new(title).strong());
            });
            ui.label(RichText::new(subtitle).small().color(p.text_muted));
        })
        .response;

    if ui.is_enabled() && response.interact(egui::Sense::click()).clicked() {
        *current = value;
    }
}

fn hud_chip(ui: &mut egui::Ui, p: &ThemePalette, label: &str, value: &str, value_color: Color32) {
    p.chip_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            ui.label(RichText::new(format!("{label}:")).small().color(p.text_muted));
            ui.label(RichText::new(value).monospace().strong().color(value_color));
        });
    });
}

fn guide_step(ui: &mut egui::Ui, p: &ThemePalette, num: &str, title: &str, desc: &str) {
    ui.horizontal_top(|ui| {
        egui::Frame::new()
            .fill(p.card_selected_bg)
            .stroke(Stroke::new(1.0_f32, p.accent))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(8, 3))
            .show(ui, |ui| {
                ui.label(RichText::new(num).strong().color(p.accent));
            });
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(RichText::new(title).strong());
            ui.label(RichText::new(desc).small().color(p.text_muted));
        });
    });
}

/// Computes aspect-ratio-preserving display size inside `avail` (reserving bezel margin).
fn compute_fit_size(avail: Vec2, tex_size: Vec2) -> Option<Vec2> {
    let max_w = (avail.x - 12.0).max(0.0);
    let max_h = (avail.y - 12.0).max(0.0);
    if tex_size.x <= 0.0 || tex_size.y <= 0.0 || max_w <= 0.0 || max_h <= 0.0 {
        return None;
    }
    let scale = (max_w / tex_size.x).min(max_h / tex_size.y);
    Some(Vec2::new(tex_size.x * scale, tex_size.y * scale))
}

/// Translates internal `CaptureError` variants into concise Vietnamese user messages.
fn friendly_capture_error(err: &CaptureError) -> String {
    match err {
        CaptureError::MissingSerial => {
            "Chưa chọn thiết bị Android. Hãy cắm USB hoặc kết nối ADB TCP trước.".into()
        }
        CaptureError::Adb(e) => format!("Lỗi ADB: {e}"),
        CaptureError::Protocol(e) => format!("Lỗi giao thức SCMR: {e}"),
        CaptureError::Io(e) => format!("Lỗi kết nối/đọc luồng: {e}"),
        CaptureError::InvalidConfig(msg) => format!("Cấu hình không hợp lệ: {msg}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_size_preserves_portrait_and_landscape_aspect_ratios() {
        let portrait = compute_fit_size(Vec2::new(812.0, 612.0), Vec2::new(360.0, 640.0)).unwrap();
        assert!((portrait.y - 600.0).abs() < 0.01);
        assert!((portrait.x - 337.5).abs() < 0.01);

        let landscape =
            compute_fit_size(Vec2::new(812.0, 612.0), Vec2::new(1920.0, 1080.0)).unwrap();
        assert!((landscape.x - 800.0).abs() < 0.01);
        assert!((landscape.y - 450.0).abs() < 0.01);

        assert!(compute_fit_size(Vec2::new(0.0, 400.0), Vec2::new(360.0, 640.0)).is_none());
    }

    #[test]
    fn missing_serial_error_is_vietnamese() {
        let msg = friendly_capture_error(&CaptureError::MissingSerial);
        assert!(msg.contains("Chưa chọn thiết bị Android"));
    }
}
