//! Desktop application entry point for SCFT Rust screen mirroring (`eframe 0.31` + `wgpu`).

mod fonts;
mod metrics;
mod pipeline;
mod theme;
mod ui;

use std::sync::atomic::{AtomicU64, Ordering};

use eframe::Renderer;
use tracing::{Event, Level, Metadata, Subscriber, span};

/// Minimal zero-dependency `tracing` subscriber printing leveled diagnostics to `stderr`.
struct StderrLogger {
    max_level: Level,
    next_id: AtomicU64,
}

impl StderrLogger {
    fn from_env() -> Self {
        let max_level = match std::env::var("RUST_LOG")
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "trace" => Level::TRACE,
            "debug" => Level::DEBUG,
            "warn" => Level::WARN,
            "error" => Level::ERROR,
            _ => Level::INFO,
        };
        Self {
            max_level,
            next_id: AtomicU64::new(1),
        }
    }
}

struct MessageVisitor(String);

impl tracing::field::Visit for MessageVisitor {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if !self.0.is_empty() {
            self.0.push(' ');
        }
        if field.name() == "message" {
            self.0.push_str(&format!("{value:?}"));
        } else {
            self.0.push_str(&format!("{}={value:?}", field.name()));
        }
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if !self.0.is_empty() {
            self.0.push(' ');
        }
        if field.name() == "message" {
            self.0.push_str(value);
        } else {
            self.0.push_str(&format!("{}={value}", field.name()));
        }
    }
}

impl Subscriber for StderrLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        *metadata.level() <= self.max_level
    }

    fn new_span(&self, _span: &span::Attributes<'_>) -> span::Id {
        span::Id::from_u64(self.next_id.fetch_add(1, Ordering::Relaxed))
    }

    fn record(&self, _span: &span::Id, _values: &span::Record<'_>) {}

    fn record_follows_from(&self, _span: &span::Id, _follows: &span::Id) {}

    fn event(&self, event: &Event<'_>) {
        if !self.enabled(event.metadata()) {
            return;
        }
        let mut visitor = MessageVisitor(String::new());
        event.record(&mut visitor);
        eprintln!(
            "[{} {}] {}",
            event.metadata().level(),
            event.metadata().target(),
            visitor.0
        );
    }

    fn enter(&self, _span: &span::Id) {}

    fn exit(&self, _span: &span::Id) {}
}

fn main() -> eframe::Result<()> {
    let _ = tracing::subscriber::set_global_default(StderrLogger::from_env());

    let native_options = eframe::NativeOptions {
        renderer: Renderer::Wgpu,
        vsync: true,
        viewport: egui::ViewportBuilder::default()
            .with_title("SCFT Rust Mirror")
            .with_inner_size([1240.0, 780.0])
            .with_min_inner_size([860.0, 560.0]),
        ..Default::default()
    };

    eframe::run_native(
        "SCFT Rust Mirror",
        native_options,
        Box::new(|cc| {
            fonts::configure_fonts(&cc.egui_ctx);
            theme::apply_theme(&cc.egui_ctx, true);
            Ok(Box::new(ui::MirrorApp::new(cc.egui_ctx.clone())))
        }),
    )
}
