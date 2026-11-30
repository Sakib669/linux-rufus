use crate::iso::{ImageKind, IsoInfo};
use crate::usb::UsbDevice;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartitionScheme {
    Gpt,
    Mbr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileSystem {
    Ntfs,
    Fat32,
    Exfat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteMode {
    StandardIso,
    DdImage,
}

#[derive(Debug, Clone)]
pub struct FlashConfig {
    pub device: UsbDevice,
    pub iso: IsoInfo,
    pub scheme: PartitionScheme,
    pub filesystem: FileSystem,
    pub write_mode: WriteMode,
    pub volume_label: String,
    pub bypass_win11: bool,
}

pub fn sanitize_label(label: &str, fs: FileSystem) -> String {
    let max_len = match fs {
        FileSystem::Fat32 => 11,
        FileSystem::Exfat => 15,
        FileSystem::Ntfs => 32,
    };
    let cleaned: String = label
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(max_len)
        .collect();
    if cleaned.is_empty() {
        "BOOT_USB".to_string()
    } else {
        cleaned
    }
}

pub fn generate_win11_autounattend() -> &'static str {
    r#"<?xml version="1.0" encoding="utf-8"?>
<unattend xmlns="urn:schemas-microsoft-com:unattend">
  <settings pass="windowsPE">
    <component name="Microsoft-Windows-Setup" processorArchitecture="amd64" publicKeyToken="31bf3856ad364e35" language="neutral" versionScope="nonSxS">
      <UserData>
        <ProductKey>
          <Key></Key>
          <WillShowUI>Never</WillShowUI>
        </ProductKey>
        <AcceptEula>true</AcceptEula>
      </UserData>
      <RunSynchronous>
        <RunSynchronousCommand wcm:action="add" xmlns:wcm="http://schemas.microsoft.com/WMIConfig/2002/State">
          <Order>1</Order>
          <Path>reg add HKLM\SYSTEM\Setup\LabConfig /v BypassTPMCheck /t REG_DWORD /d 1 /f</Path>
        </RunSynchronousCommand>
        <RunSynchronousCommand wcm:action="add" xmlns:wcm="http://schemas.microsoft.com/WMIConfig/2002/State">
          <Order>2</Order>
          <Path>reg add HKLM\SYSTEM\Setup\LabConfig /v BypassSecureBootCheck /t REG_DWORD /d 1 /f</Path>
        </RunSynchronousCommand>
        <RunSynchronousCommand wcm:action="add" xmlns:wcm="http://schemas.microsoft.com/WMIConfig/2002/State">
          <Order>3</Order>
          <Path>reg add HKLM\SYSTEM\Setup\LabConfig /v BypassRAMCheck /t REG_DWORD /d 1 /f</Path>
        </RunSynchronousCommand>
      </RunSynchronous>
    </component>
  </settings>
  <settings pass="specialize">
    <component name="Microsoft-Windows-Deployment" processorArchitecture="amd64" publicKeyToken="31bf3856ad364e35" language="neutral" versionScope="nonSxS">
      <RunSynchronous>
        <RunSynchronousCommand wcm:action="add" xmlns:wcm="http://schemas.microsoft.com/WMIConfig/2002/State">
          <Order>1</Order>
          <Path>reg add HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\OOBE /v BypassNRO /t REG_DWORD /d 1 /f</Path>
        </RunSynchronousCommand>
      </RunSynchronous>
    </component>
  </settings>
</unattend>
"#
}

fn shell_escape(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

pub fn build_flash_script(cfg: &FlashConfig) -> Result<String, String> {
    if !cfg.device.path.starts_with("/dev/") || cfg.device.name.is_empty() {
        return Err("Invalid target device path".into());
    }
    if !cfg.iso.path.exists() {
        return Err(format!("Source image not found: {}", cfg.iso.path.display()));
    }

    let dev = shell_escape(&cfg.device.path);
    let iso = shell_escape(&cfg.iso.path.to_string_lossy());
    let label = shell_escape(&sanitize_label(&cfg.volume_label, cfg.filesystem));

    let mut script = String::from(
        "#!/usr/bin/env bash\nset -euo pipefail\n\
         echo '[1/4] Unmounting existing partitions...'\n\
         for p in $(lsblk -ln -o PATH ",
    );
    script.push_str(&dev);
    script.push_str(" | tail -n +2); do umount \"$p\" 2>/dev/null || true; done\n");

    if cfg.write_mode == WriteMode::DdImage || cfg.iso.kind == ImageKind::RawDiskImage {
        script.push_str(&format!(
            "echo '[2/4] Writing raw image via dd...'\n\
             dd if={iso} of={dev} bs=4M status=progress conv=fsync\n\
             echo '[3/4] Syncing buffers...'\n\
             sync\n\
             echo '[4/4] Done! Safe to remove USB.'\n"
        ));
        return Ok(script);
    }

    if cfg.iso.kind == ImageKind::WindowsIso && cfg.filesystem == FileSystem::Ntfs {
        script.push_str(&format!(
            "if command -v woeusb >/dev/null 2>&1; then\n\
               echo '[2/4] Flashing Windows NTFS + UEFI:NTFS + Legacy GRUB via woeusb...'\n\
               woeusb --device {iso} {dev} --target-filesystem NTFS --label {label}\n\
             else\n\
               echo 'ERROR: woeusb is required for Windows NTFS >4GB images.' >&2\n\
               exit 1\n\
             fi\n"
        ));

        if cfg.bypass_win11 {
            let xml = generate_win11_autounattend();
            script.push_str(&format!(
                "echo '[3/4] Writing Windows 11 bypass autounattend.xml...'\n\
                 MNT=$(mktemp -d)\n\
                 mount \"${{dev_part:-{dev_raw}1}}\" \"$MNT\"\n\
                 cat <<'RUFUS_XML_EOF' > \"$MNT/autounattend.xml\"\n\
                 {xml}RUFUS_XML_EOF\n\
                 sync\n\
                 umount \"$MNT\"\n\
                 rmdir \"$MNT\"\n",
                dev_raw = cfg.device.path
            ));
        } else {
            script.push_str("echo '[3/4] Syncing buffers...'\nsync\n");
        }
        script.push_str("echo '[4/4] Done! Safe to remove USB.'\n");
        return Ok(script);
    }

    let (part_label, part_cmd, mkfs_cmd) = match (cfg.scheme, cfg.filesystem) {
        (PartitionScheme::Gpt, FileSystem::Fat32) => (
            "gpt",
            format!("parted -s {dev} mklabel gpt mkpart primary fat32 1MiB 100% set 1 esp on"),
            format!("mkfs.vfat -F32 -n {label} \"${{PART1}}\""),
        ),
        (PartitionScheme::Mbr, FileSystem::Fat32) => (
            "msdos",
            format!("parted -s {dev} mklabel msdos mkpart primary fat32 1MiB 100% set 1 boot on"),
            format!("mkfs.vfat -F32 -n {label} \"${{PART1}}\""),
        ),
        (PartitionScheme::Gpt, FileSystem::Exfat) => (
            "gpt",
            format!("parted -s {dev} mklabel gpt mkpart primary 1MiB 100%"),
            format!("mkfs.exfat -L {label} \"${{PART1}}\""),
        ),
        (PartitionScheme::Mbr, FileSystem::Exfat) => (
            "msdos",
            format!("parted -s {dev} mklabel msdos mkpart primary 1MiB 100% set 1 boot on"),
            format!("mkfs.exfat -L {label} \"${{PART1}}\""),
        ),
        (PartitionScheme::Gpt, FileSystem::Ntfs) => (
            "gpt",
            format!("parted -s {dev} mklabel gpt mkpart primary ntfs 1MiB 100%"),
            format!("mkfs.ntfs -f -L {label} \"${{PART1}}\""),
        ),
        (PartitionScheme::Mbr, FileSystem::Ntfs) => (
            "msdos",
            format!("parted -s {dev} mklabel msdos mkpart primary ntfs 1MiB 100% set 1 boot on"),
            format!("mkfs.ntfs -f -L {label} \"${{PART1}}\""),
        ),
    };

    script.push_str(&format!(
        "echo '[2/4] Creating {part_label} partition and formatting...'\n\
         wipefs -a {dev}\n\
         {part_cmd}\n\
         partprobe {dev} || true\n\
         sleep 2\n\
         PART1=$(lsblk -ln -o PATH {dev} | sed -n '2p')\n\
         {mkfs_cmd}\n\
         echo '[3/4] Extracting ISO contents...'\n\
         MNT=$(mktemp -d)\n\
         mount \"$PART1\" \"$MNT\"\n\
         7z x -y -o\"$MNT\" {iso}\n"
    ));

    if cfg.bypass_win11 && cfg.iso.kind == ImageKind::WindowsIso {
        let xml = generate_win11_autounattend();
        script.push_str(&format!(
            "cat <<'RUFUS_XML_EOF' > \"$MNT/autounattend.xml\"\n{xml}RUFUS_XML_EOF\n"
        ));
    }

    script.push_str(
        "echo '[4/4] Syncing and unmounting...'\n\
         sync\n\
         umount \"$MNT\"\n\
         rmdir \"$MNT\"\n\
         echo 'Done! Safe to remove USB.'\n",
    );

    Ok(script)
}

pub fn execute_flash<F>(cfg: &FlashConfig, mut on_log: F) -> Result<(), String>
where
    F: FnMut(String),
{
    let script = build_flash_script(cfg)?;
    let script_path: PathBuf =
        std::env::temp_dir().join(format!("rufus-linux-flash-{}.sh", std::process::id()));
    std::fs::write(&script_path, &script)
        .map_err(|e| format!("Failed to write temp script: {e}"))?;

    let mut child = Command::new("pkexec")
        .arg("bash")
        .arg(&script_path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            let _ = std::fs::remove_file(&script_path);
            format!("Failed to launch pkexec: {e}")
        })?;

    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            if !line.trim().is_empty() {
                on_log(line);
            }
        }
    }

    let status = child
        .wait()
        .map_err(|e| format!("Failed waiting for pkexec: {e}"))?;

    let mut err_text = String::new();
    if let Some(stderr) = child.stderr.take() {
        let reader = BufReader::new(stderr);
        for line in reader.lines().map_while(Result::ok) {
            err_text.push_str(&line);
            err_text.push('\n');
        }
    }

    let _ = std::fs::remove_file(&script_path);

    if status.success() {
        Ok(())
    } else {
        Err(format!("Flash failed (exit {}): {}", status, err_text.trim()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_volume_labels_per_filesystem() {
        assert_eq!(sanitize_label("CCCOMA_X64FRE_EN-US_DV9", FileSystem::Fat32), "CCCOMA_X64F");
        assert_eq!(sanitize_label("Win 11!", FileSystem::Ntfs), "Win11");
        assert_eq!(sanitize_label("!!!", FileSystem::Fat32), "BOOT_USB");
    }

    #[test]
    fn generates_dd_script_for_raw_or_dd_mode() {
        let cfg = FlashConfig {
            device: UsbDevice {
                name: "sdb".into(),
                path: "/dev/sdb".into(),
                size_bytes: 32_000_000_000,
                model: "Flash".into(),
                vendor: "USB".into(),
                serial: "123".into(),
                mountpoints: vec![],
            },
            iso: IsoInfo {
                path: PathBuf::from("/etc/hosts"),
                size_bytes: 100,
                volume_id: "TEST".into(),
                kind: ImageKind::LinuxOrHybridIso,
                has_efi: true,
                has_bios: true,
                install_wim_bytes: None,
                needs_ntfs: false,
            },
            scheme: PartitionScheme::Gpt,
            filesystem: FileSystem::Fat32,
            write_mode: WriteMode::DdImage,
            volume_label: "TEST".into(),
            bypass_win11: false,
        };
        let script = build_flash_script(&cfg).expect("script should build");
        assert!(script.contains("dd if='/etc/hosts' of='/dev/sdb'"));
    }
}
