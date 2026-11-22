//! RAII guard for `adb forward tcp:0 localabstract:<socket>` tunnels.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use crate::{AdbError, build_adb_command, validate_abstract_name, validate_serial};

/// Owns a local ephemeral TCP port forwarded over ADB to an Android abstract socket,
/// automatically removing the forward rule when dropped.
#[derive(Debug)]
pub struct AdbTunnelGuard {
    adb_path: PathBuf,
    serial: String,
    local_port: u16,
    active: bool,
}

impl AdbTunnelGuard {
    /// Creates an ADB forward rule `tcp:0 -> localabstract:<abstract_name>`.
    pub(crate) fn create(
        adb_path: &Path,
        serial: &str,
        abstract_name: &str,
    ) -> Result<Self, AdbError> {
        validate_serial(serial)?;
        validate_abstract_name(abstract_name)?;
        let remote = format!("localabstract:{abstract_name}");

        let mut cmd = build_adb_command(adb_path);
        cmd.args(["-s", serial, "forward", "tcp:0", &remote])
            .stdin(Stdio::null());
        let output = cmd.output()?;
        if !output.status.success() {
            let err = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Err(AdbError::CommandFailed(err));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let port_str = stdout.trim();
        let local_port: u16 = port_str.parse().map_err(|_| {
            AdbError::ParseError(format!(
                "expected ephemeral TCP port from adb forward, got {port_str:?}"
            ))
        })?;
        if local_port == 0 {
            return Err(AdbError::ParseError(
                "adb forward returned port 0".to_owned(),
            ));
        }

        tracing::info!(serial = serial, local_port = local_port, remote = %remote, "opened ADB forward tunnel");
        Ok(Self {
            adb_path: adb_path.to_path_buf(),
            serial: serial.to_owned(),
            local_port,
            active: true,
        })
    }

    /// Local loopback TCP port assigned by `adb forward`.
    pub fn local_port(&self) -> u16 {
        self.local_port
    }

    /// Local loopback socket address (`127.0.0.1:<local_port>`).
    pub fn local_addr(&self) -> SocketAddr {
        SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, self.local_port))
    }

    /// ADB device serial associated with this tunnel.
    pub fn serial(&self) -> &str {
        &self.serial
    }

    /// Explicitly removes the ADB forward rule early.
    pub fn close(mut self) {
        self.remove_forward();
    }

    fn remove_forward(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        let tcp_spec = format!("tcp:{}", self.local_port);
        let mut cmd = build_adb_command(&self.adb_path);
        cmd.args(["-s", &self.serial, "forward", "--remove", &tcp_spec])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        match cmd.output() {
            Ok(out) if out.status.success() => {
                tracing::info!(
                    serial = %self.serial,
                    local_port = self.local_port,
                    "removed ADB forward tunnel"
                );
            }
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr);
                tracing::warn!(
                    serial = %self.serial,
                    local_port = self.local_port,
                    error = %err.trim(),
                    "failed to remove ADB forward tunnel"
                );
            }
            Err(err) => {
                tracing::warn!(
                    serial = %self.serial,
                    local_port = self.local_port,
                    error = %err,
                    "failed to spawn adb forward --remove"
                );
            }
        }
    }
}

impl Drop for AdbTunnelGuard {
    fn drop(&mut self) {
        self.remove_forward();
    }
}
