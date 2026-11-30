use serde::Deserialize;
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbDevice {
    pub name: String,
    pub path: String,
    pub size_bytes: u64,
    pub model: String,
    pub vendor: String,
    pub serial: String,
    pub mountpoints: Vec<String>,
}

impl UsbDevice {
    pub fn display_label(&self) -> String {
        let label = [self.vendor.trim(), self.model.trim()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let label = if label.is_empty() {
            "USB Drive".to_string()
        } else {
            label
        };
        format!("{} ({}) [{}]", label, self.path, format_bytes(self.size_bytes))
    }
}

#[derive(Debug, Deserialize)]
struct LsblkOutput {
    blockdevices: Vec<LsblkDevice>,
}

#[derive(Debug, Deserialize)]
struct LsblkDevice {
    name: String,
    #[serde(default)]
    size: Option<u64>,
    #[serde(rename = "type", default)]
    dev_type: Option<String>,
    #[serde(default)]
    tran: Option<String>,
    #[serde(default)]
    rm: Option<bool>,
    #[serde(default)]
    hotplug: Option<bool>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    vendor: Option<String>,
    #[serde(default)]
    serial: Option<String>,
    #[serde(default)]
    mountpoints: Option<Vec<Option<String>>>,
    #[serde(default)]
    children: Option<Vec<LsblkDevice>>,
}

pub fn list_usb_devices() -> Result<Vec<UsbDevice>, String> {
    let output = Command::new("lsblk")
        .args([
            "-J",
            "-b",
            "-o",
            "NAME,SIZE,TYPE,TRAN,RM,HOTPLUG,MODEL,VENDOR,SERIAL,MOUNTPOINTS",
        ])
        .output()
        .map_err(|e| format!("Failed to execute lsblk: {e}"))?;

    if !output.status.success() {
        return Err(format!(
            "lsblk exited with status {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    let json = String::from_utf8_lossy(&output.stdout);
    parse_lsblk_usb_json(&json)
}

pub fn parse_lsblk_usb_json(json: &str) -> Result<Vec<UsbDevice>, String> {
    let parsed: LsblkOutput =
        serde_json::from_str(json).map_err(|e| format!("Invalid lsblk JSON: {e}"))?;

    let mut devices = Vec::new();
    for dev in parsed.blockdevices {
        let is_disk = dev.dev_type.as_deref() == Some("disk");
        let is_usb = dev.tran.as_deref() == Some("usb");
        let is_removable = dev.rm.unwrap_or(false) || dev.hotplug.unwrap_or(false);
        let size_bytes = dev.size.unwrap_or(0);

        if !(is_disk && is_usb && is_removable && size_bytes > 0) {
            continue;
        }

        let mut mountpoints = Vec::new();
        collect_mountpoints(&dev, &mut mountpoints);

        devices.push(UsbDevice {
            path: format!("/dev/{}", dev.name),
            name: dev.name,
            size_bytes,
            model: dev.model.unwrap_or_default().trim().to_string(),
            vendor: dev.vendor.unwrap_or_default().trim().to_string(),
            serial: dev.serial.unwrap_or_default().trim().to_string(),
            mountpoints,
        });
    }
    Ok(devices)
}

fn collect_mountpoints(dev: &LsblkDevice, out: &mut Vec<String>) {
    if let Some(mps) = &dev.mountpoints {
        for mp in mps.iter().flatten() {
            if !mp.is_empty() {
                out.push(mp.clone());
            }
        }
    }
    if let Some(children) = &dev.children {
        for child in children {
            collect_mountpoints(child, out);
        }
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut val = bytes as f64;
    let mut idx = 0;
    while val >= 1024.0 && idx < UNITS.len() - 1 {
        val /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{bytes} B")
    } else {
        format!("{val:.1} {}", UNITS[idx])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_only_removable_usb_disks() {
        let sample = r#"{
          "blockdevices": [
            {
              "name": "sda", "size": 256060514304, "type": "disk", "tran": "sata",
              "rm": false, "hotplug": false, "model": "TOSHIBA", "vendor": "ATA"
            },
            {
              "name": "sdb", "size": 31029460992, "type": "disk", "tran": "usb",
              "rm": true, "hotplug": true, "model": "FLASH DRIVE", "vendor": "USB3.0",
              "serial": "07039240EBF55B20",
              "children": [
                {"name": "sdb1", "size": 30994857984, "type": "part", "mountpoints": ["/media/user/USB"]}
              ]
            },
            {
              "name": "nvme0n1", "size": 512110190592, "type": "disk", "tran": "nvme",
              "rm": false, "hotplug": false, "model": "Samsung"
            }
          ]
        }"#;

        let devs = parse_lsblk_usb_json(sample).expect("parse should succeed");
        assert_eq!(devs.len(), 1);
        assert_eq!(devs[0].path, "/dev/sdb");
        assert_eq!(devs[0].mountpoints, vec!["/media/user/USB"]);
    }
}
