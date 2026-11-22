//! Safe ADB CLI wrapper, device enumeration, `wm size` parsing, and RAII forward tunnels.
//!
//! Never executes commands through a system shell (`cmd /c`, `sh -c`) and never invokes
//! `adb kill-server` or restarts the host ADB daemon.

pub mod device;
pub mod tunnel;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

pub use device::{AdbDevice, DeviceState, parse_devices_output, parse_wm_size};
pub use tunnel::AdbTunnelGuard;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Errors returned by `mirror-adb` operations.
#[derive(Debug, thiserror::Error)]
pub enum AdbError {
    #[error("adb executable not found (set ADB_PATH or add platform-tools to PATH)")]
    AdbNotFound,

    #[error("invalid ADB serial: {0}")]
    InvalidSerial(String),

    #[error("invalid ADB abstract socket name: {0}")]
    InvalidSocketName(String),

    #[error("invalid ADB TCP address: {0}")]
    InvalidTcpAddress(String),

    #[error("adb command failed: {0}")]
    CommandFailed(String),

    #[error("failed to parse adb output: {0}")]
    ParseError(String),

    #[error("I/O error running adb: {0}")]
    Io(#[from] std::io::Error),
}

/// Validates an ADB device serial against a strict allowlist (`[A-Za-z0-9._:-]{1,128}`,
/// never starting with `-`).
pub fn validate_serial(serial: &str) -> Result<(), AdbError> {
    if serial.is_empty() || serial.len() > 128 || serial.starts_with('-') {
        return Err(AdbError::InvalidSerial(serial.to_owned()));
    }
    if !serial
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
    {
        return Err(AdbError::InvalidSerial(serial.to_owned()));
    }
    Ok(())
}

/// Validates a Linux/Android abstract socket name against `[A-Za-z0-9_.-]{1,64}`.
pub fn validate_abstract_name(name: &str) -> Result<(), AdbError> {
    if name.is_empty() || name.len() > 64 || name.starts_with('-') {
        return Err(AdbError::InvalidSocketName(name.to_owned()));
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
    {
        return Err(AdbError::InvalidSocketName(name.to_owned()));
    }
    Ok(())
}

/// Validates a `host:port` target for `adb connect`.
pub fn validate_tcp_addr(addr: &str) -> Result<(), AdbError> {
    let trimmed = addr.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || trimmed.starts_with('-') {
        return Err(AdbError::InvalidTcpAddress(addr.to_owned()));
    }
    let Some((host, port_str)) = trimmed.rsplit_once(':') else {
        return Err(AdbError::InvalidTcpAddress(addr.to_owned()));
    };
    if host.is_empty() || host.starts_with('-') {
        return Err(AdbError::InvalidTcpAddress(addr.to_owned()));
    }
    let host_valid = if host.starts_with('[') && host.ends_with(']') && host.len() > 2 {
        let inner = &host[1..host.len() - 1];
        inner
            .bytes()
            .all(|b| b.is_ascii_hexdigit() || matches!(b, b':' | b'.' | b'%' | b'_' | b'-'))
    } else {
        host.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    };
    if !host_valid {
        return Err(AdbError::InvalidTcpAddress(addr.to_owned()));
    }
    let port: u16 = port_str
        .parse()
        .map_err(|_| AdbError::InvalidTcpAddress(addr.to_owned()))?;
    if port == 0 {
        return Err(AdbError::InvalidTcpAddress(addr.to_owned()));
    }
    Ok(())
}

/// Scales `(src_w, src_h)` so the longer side does not exceed `max_size` (`0` keeps original
/// size) and rounds both dimensions to 16-pixel macroblock multiples (`>= 16`).
pub fn compute_scaled_size(src_w: u32, src_h: u32, max_size: u32) -> (u32, u32) {
    if src_w == 0 || src_h == 0 {
        return (720, 1280);
    }
    let longest = src_w.max(src_h);
    let (raw_w, raw_h) = if max_size > 0 && longest > max_size {
        let scale = max_size as f64 / longest as f64;
        (
            (src_w as f64 * scale).round() as u32,
            (src_h as f64 * scale).round() as u32,
        )
    } else {
        (src_w, src_h)
    };
    let align16 = |v: u32| -> u32 {
        let rounded = ((v + 8) / 16).max(1) * 16;
        if max_size >= 16 && rounded > max_size {
            (v / 16).max(1) * 16
        } else {
            rounded
        }
    };
    (align16(raw_w), align16(raw_h))
}

/// Client wrapping a verified `adb` executable path without ever invoking a shell.
#[derive(Debug, Clone)]
pub struct AdbClient {
    adb_path: PathBuf,
}

impl AdbClient {
    /// Locates `adb` using `ADB_PATH` or `PATH`.
    pub fn detect() -> Result<Self, AdbError> {
        if let Ok(explicit) = std::env::var("ADB_PATH") {
            let p = PathBuf::from(explicit.trim());
            if p.is_file() {
                return Ok(Self { adb_path: p });
            }
        }
        let exe_names: &[&str] = if cfg!(target_os = "windows") {
            &["adb.exe", "adb"]
        } else {
            &["adb"]
        };
        if let Some(paths) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&paths) {
                for name in exe_names {
                    let candidate = dir.join(name);
                    if candidate.is_file() {
                        return Ok(Self {
                            adb_path: candidate,
                        });
                    }
                }
            }
        }
        Err(AdbError::AdbNotFound)
    }

    /// Creates a client pointing at an explicit `adb` executable path.
    pub fn with_path(adb_path: impl Into<PathBuf>) -> Result<Self, AdbError> {
        let path = adb_path.into();
        if !path.is_file() {
            return Err(AdbError::AdbNotFound);
        }
        Ok(Self { adb_path: path })
    }

    /// Returns the resolved `adb` executable path.
    pub fn adb_path(&self) -> &Path {
        &self.adb_path
    }

    /// Lists connected USB and TCP ADB devices via `adb devices -l`.
    pub fn list_devices(&self) -> Result<Vec<AdbDevice>, AdbError> {
        let stdout = self.run_output(["devices", "-l"])?;
        Ok(parse_devices_output(&stdout))
    }

    /// Connects ADB over TCP/Tailscale (`adb connect <host:port>`).
    pub fn connect_tcp(&self, addr: &str) -> Result<String, AdbError> {
        validate_tcp_addr(addr)?;
        self.run_output(["connect", addr.trim()])
    }

    /// Queries the active display dimensions via `adb -s <serial> shell wm size`.
    pub fn query_display_size(&self, serial: &str) -> Result<(u32, u32), AdbError> {
        validate_serial(serial)?;
        let stdout = self.run_output(["-s", serial, "shell", "wm", "size"])?;
        parse_wm_size(&stdout)
    }

    /// Opens an RAII-managed `adb -s <serial> forward tcp:0 localabstract:<abstract_name>` tunnel.
    pub fn forward_abstract(
        &self,
        serial: &str,
        abstract_name: &str,
    ) -> Result<AdbTunnelGuard, AdbError> {
        AdbTunnelGuard::create(&self.adb_path, serial, abstract_name)
    }

    /// Launches the SCFT Android Agent `MainActivity` with requested stream parameters.
    pub fn launch_android_agent(
        &self,
        serial: &str,
        max_size: u32,
        bitrate_bps: u32,
        fps: u16,
        socket_name: &str,
    ) -> Result<(), AdbError> {
        validate_serial(serial)?;
        validate_abstract_name(socket_name)?;
        let max_s = max_size.to_string();
        let bitrate_s = bitrate_bps.to_string();
        let fps_s = fps.to_string();
        self.run_output([
            "-s",
            serial,
            "shell",
            "am",
            "start",
            "-n",
            "com.scft.mirroragent/.MainActivity",
            "--ei",
            "max_size",
            &max_s,
            "--ei",
            "bitrate",
            &bitrate_s,
            "--ei",
            "fps",
            &fps_s,
            "--es",
            "socket_name",
            socket_name,
        ])?;
        Ok(())
    }

    /// Spawns `adb -s <serial> exec-out screenrecord --output-format=h264 ... -`.
    pub fn spawn_screenrecord(
        &self,
        serial: &str,
        width: u32,
        height: u32,
        bitrate_bps: u32,
        time_limit_secs: u32,
    ) -> Result<Child, AdbError> {
        validate_serial(serial)?;
        let size_arg = format!("{width}x{height}");
        let bitrate_arg = bitrate_bps.max(500_000).to_string();
        let limit_arg = time_limit_secs.clamp(5, 180).to_string();
        let mut cmd = build_adb_command(&self.adb_path);
        cmd.args([
            "-s",
            serial,
            "exec-out",
            "screenrecord",
            "--output-format=h264",
            "--size",
            &size_arg,
            "--bit-rate",
            &bitrate_arg,
            "--time-limit",
            &limit_arg,
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        Ok(cmd.spawn()?)
    }

    fn run_output<I, S>(&self, args: I) -> Result<String, AdbError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<std::ffi::OsStr>,
    {
        let mut cmd = build_adb_command(&self.adb_path);
        cmd.args(args).stdin(Stdio::null());
        let output = cmd.output()?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            let detail = if !stderr.is_empty() { stderr } else { stdout };
            return Err(AdbError::CommandFailed(detail));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

pub(crate) fn build_adb_command(adb_path: &Path) -> Command {
    let mut cmd = Command::new(adb_path);
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_serial_socket_and_tcp_addr() {
        assert!(validate_serial("R5CR1234ABC").is_ok());
        assert!(validate_serial("100.115.117.61:5555").is_ok());
        assert!(validate_serial("emulator-5554").is_ok());
        assert!(validate_serial("").is_err());
        assert!(validate_serial("-rf").is_err());
        assert!(validate_serial("abc;calc").is_err());
        assert!(validate_serial("abc def").is_err());

        assert!(validate_abstract_name("scft_mirror_v1").is_ok());
        assert!(validate_abstract_name("scft.mirror-1").is_ok());
        assert!(validate_abstract_name("").is_err());
        assert!(validate_abstract_name("-bad").is_err());
        assert!(validate_abstract_name("bad/name").is_err());

        assert!(validate_tcp_addr("100.115.117.61:5555").is_ok());
        assert!(validate_tcp_addr("192.168.1.42:5555").is_ok());
        assert!(validate_tcp_addr("[::1]:5555").is_ok());
        assert!(validate_tcp_addr("192.168.1.42").is_err());
        assert!(validate_tcp_addr("192.168.1.42:0").is_err());
        assert!(validate_tcp_addr("-host:5555").is_err());
        assert!(validate_tcp_addr("host & calc:5555").is_err());
    }

    #[test]
    fn computes_16_aligned_scaled_dimensions() {
        assert_eq!(compute_scaled_size(1080, 2400, 1280), (576, 1280));
        assert_eq!(compute_scaled_size(1080, 1920, 1280), (720, 1280));
        assert_eq!(compute_scaled_size(1080, 1920, 0), (1088, 1920));
        let (w, h) = compute_scaled_size(1080, 2340, 720);
        assert_eq!(w % 16, 0);
        assert_eq!(h % 16, 0);
        assert!(h <= 720);
    }
}
