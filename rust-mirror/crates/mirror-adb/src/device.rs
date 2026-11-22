//! Parsers for `adb devices -l` and `adb shell wm size`.

use crate::AdbError;

/// Connection state reported by `adb devices -l`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceState {
    Device,
    Offline,
    Unauthorized,
    Other,
}

impl DeviceState {
    fn from_token(token: &str) -> Self {
        match token {
            "device" => Self::Device,
            "offline" => Self::Offline,
            "unauthorized" => Self::Unauthorized,
            _ => Self::Other,
        }
    }

    /// Returns `true` when the device is authorized and ready for ADB commands.
    pub fn is_ready(self) -> bool {
        matches!(self, Self::Device)
    }
}

/// Parsed device entry from `adb devices -l`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdbDevice {
    pub serial: String,
    pub state: DeviceState,
    pub model: Option<String>,
    pub device: Option<String>,
    pub transport_id: Option<String>,
}

impl AdbDevice {
    /// Human-friendly display label for UI selectors.
    pub fn display_label(&self) -> String {
        let model = self
            .model
            .as_deref()
            .or(self.device.as_deref())
            .unwrap_or("Android");
        let status = match self.state {
            DeviceState::Device => "Sẵn sàng",
            DeviceState::Offline => "Offline",
            DeviceState::Unauthorized => "Chưa cấp quyền USB",
            DeviceState::Other => "Khác",
        };
        format!("{model} ({}) [{status}]", self.serial)
    }
}

/// Parses `adb devices -l` output (supporting Windows CRLF and both USB & TCP serials).
pub fn parse_devices_output(stdout: &str) -> Vec<AdbDevice> {
    let mut devices = Vec::new();
    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        if line.is_empty()
            || line.starts_with("List of devices attached")
            || line.starts_with("* daemon")
        {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(serial) = parts.next() else {
            continue;
        };
        let Some(state_tok) = parts.next() else {
            continue;
        };
        let state = DeviceState::from_token(state_tok);
        let mut model = None;
        let mut device = None;
        let mut transport_id = None;
        for token in parts {
            if let Some(val) = token.strip_prefix("model:") {
                model = Some(val.replace('_', " "));
            } else if let Some(val) = token.strip_prefix("device:") {
                device = Some(val.to_owned());
            } else if let Some(val) = token.strip_prefix("transport_id:") {
                transport_id = Some(val.to_owned());
            }
        }
        devices.push(AdbDevice {
            serial: serial.to_owned(),
            state,
            model,
            device,
            transport_id,
        });
    }
    devices
}

/// Parses `adb shell wm size` output, preferring `Override size:` over `Physical size:`.
pub fn parse_wm_size(stdout: &str) -> Result<(u32, u32), AdbError> {
    let mut physical: Option<(u32, u32)> = None;
    let mut override_sz: Option<(u32, u32)> = None;

    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        if let Some(rest) = line.strip_prefix("Override size:") {
            override_sz = parse_dims(rest.trim());
        } else if let Some(rest) = line.strip_prefix("Physical size:") {
            physical = parse_dims(rest.trim());
        }
    }

    override_sz.or(physical).ok_or_else(|| {
        AdbError::ParseError(format!("could not parse wm size from: {}", stdout.trim()))
    })
}

fn parse_dims(text: &str) -> Option<(u32, u32)> {
    let (w_str, h_str) = text.split_once('x')?;
    let w: u32 = w_str.trim().parse().ok()?;
    let h: u32 = h_str.trim().parse().ok()?;
    if w == 0 || h == 0 {
        return None;
    }
    Some((w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_usb_tcp_unauthorized_and_crlf_devices() {
        let sample = "* daemon not running; starting now at tcp:5037\r\n\
                      * daemon started successfully\r\n\
                      List of devices attached\r\n\
                      R5CR998877A          device product:b2qeea model:SM_F711B device:b2q transport_id:2\r\n\
                      100.115.117.61:5555  device product:b2q model:Galaxy_Z_Flip3 device:b2q transport_id:3\r\n\
                      ABCD0001             unauthorized usb:1-2 transport_id:4\r\n\
                      192.168.1.50:5555    offline transport_id:5\r\n";

        let devs = parse_devices_output(sample);
        assert_eq!(devs.len(), 4);

        assert_eq!(devs[0].serial, "R5CR998877A");
        assert_eq!(devs[0].state, DeviceState::Device);
        assert_eq!(devs[0].model.as_deref(), Some("SM F711B"));

        assert_eq!(devs[1].serial, "100.115.117.61:5555");
        assert_eq!(devs[1].state, DeviceState::Device);
        assert_eq!(devs[1].model.as_deref(), Some("Galaxy Z Flip3"));

        assert_eq!(devs[2].serial, "ABCD0001");
        assert_eq!(devs[2].state, DeviceState::Unauthorized);

        assert_eq!(devs[3].serial, "192.168.1.50:5555");
        assert_eq!(devs[3].state, DeviceState::Offline);
    }

    #[test]
    fn parses_wm_size_prefers_override() {
        let both = "Physical size: 1080x2640\r\nOverride size: 720x1760\r\n";
        assert_eq!(parse_wm_size(both).unwrap(), (720, 1760));

        let physical_only = "Physical size: 1080x2400\n";
        assert_eq!(parse_wm_size(physical_only).unwrap(), (1080, 2400));

        assert!(parse_wm_size("unexpected output").is_err());
    }
}
