use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageKind {
    WindowsIso,
    LinuxOrHybridIso,
    RawDiskImage,
}

#[derive(Debug, Clone)]
pub struct IsoInfo {
    pub path: PathBuf,
    pub size_bytes: u64,
    pub volume_id: String,
    pub kind: ImageKind,
    pub has_efi: bool,
    pub has_bios: bool,
    pub install_wim_bytes: Option<u64>,
    pub needs_ntfs: bool,
}

pub fn inspect_image(path: &Path) -> Result<IsoInfo, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("Cannot read file metadata: {e}"))?;
    let size_bytes = meta.len();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if ext == "img" || ext == "raw" {
        return Ok(IsoInfo {
            path: path.to_path_buf(),
            size_bytes,
            volume_id: path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("IMAGE")
                .to_string(),
            kind: ImageKind::RawDiskImage,
            has_efi: false,
            has_bios: false,
            install_wim_bytes: None,
            needs_ntfs: false,
        });
    }

    let volume_id = read_volume_id(path).unwrap_or_else(|| {
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("BOOT_USB")
            .to_string()
    });

    let list_out = Command::new("7z")
        .arg("l")
        .arg(path)
        .output()
        .map_err(|e| format!("Failed to run 7z (is p7zip-full installed?): {e}"))?;

    if !list_out.status.success() {
        return Err(format!(
            "7z failed to inspect {}: {}",
            path.display(),
            String::from_utf8_lossy(&list_out.stderr)
        ));
    }

    let listing = String::from_utf8_lossy(&list_out.stdout);
    Ok(parse_iso_listing(path, size_bytes, volume_id, &listing))
}

fn read_volume_id(path: &Path) -> Option<String> {
    let out = Command::new("isoinfo").args(["-d", "-i"]).arg(path).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Volume id:") {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

pub fn parse_iso_listing(
    path: &Path,
    size_bytes: u64,
    volume_id: String,
    listing: &str,
) -> IsoInfo {
    let mut has_setup_exe = false;
    let mut has_boot_wim = false;
    let mut has_efi = false;
    let mut has_bios = false;
    let mut install_wim_bytes: Option<u64> = None;

    for line in listing.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.ends_with("setup.exe") {
            has_setup_exe = true;
        }
        if lower.contains("sources/boot.wim") || lower.contains("sources\\boot.wim") {
            has_boot_wim = true;
        }
        if lower.contains("efi/boot/bootx64.efi") || lower.contains("efi\\boot\\bootx64.efi") {
            has_efi = true;
        }
        if lower.contains("boot/etfsboot.com") || lower.contains("isolinux/") || lower.contains("boot/grub/") {
            has_bios = true;
        }
        if lower.contains("sources/install.wim")
            || lower.contains("sources\\install.wim")
            || lower.contains("sources/install.esd")
            || lower.contains("sources\\install.esd")
        {
            if let Some(sz) = parse_7z_size_column(line) {
                install_wim_bytes = Some(sz);
            }
        }
    }

    let is_windows = has_setup_exe && (has_boot_wim || install_wim_bytes.is_some());
    let needs_ntfs = install_wim_bytes.is_some_and(|s| s > 4 * 1024 * 1024 * 1024);

    IsoInfo {
        path: path.to_path_buf(),
        size_bytes,
        volume_id,
        kind: if is_windows {
            ImageKind::WindowsIso
        } else {
            ImageKind::LinuxOrHybridIso
        },
        has_efi,
        has_bios,
        install_wim_bytes,
        needs_ntfs,
    }
}

fn parse_7z_size_column(line: &str) -> Option<u64> {
    // 7z l format: "2026-09-14 01:41:07 .....   8155984950   8155985920  sources/install.wim"
    let tokens: Vec<&str> = line.split_whitespace().collect();
    if tokens.len() >= 6 {
        tokens[3].parse::<u64>().ok()
    } else {
        None
    }
}

pub fn compute_sha256<F>(path: &Path, mut on_progress: F) -> Result<String, String>
where
    F: FnMut(f32),
{
    let mut file = File::open(path).map_err(|e| format!("Failed to open file: {e}"))?;
    let total = file.metadata().map(|m| m.len()).unwrap_or(0).max(1);
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 4 * 1024 * 1024];
    let mut read_total = 0u64;

    loop {
        let n = file.read(&mut buf).map_err(|e| format!("Read error: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        read_total += n as u64;
        on_progress((read_total as f32 / total as f32).clamp(0.0, 1.0));
    }

    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_windows_iso_requiring_ntfs() {
        let sample = "\
2026-09-14 01:40:33 .....      3087400      3088384  efi/boot/bootx64.efi
2026-09-14 01:40:33 .....         4096         4096  boot/etfsboot.com
2026-09-14 01:40:33 .....        99896       100352  setup.exe
2026-09-14 01:40:41 .....    612018500    612020224  sources/boot.wim
2026-09-14 01:41:07 .....   8155984950   8155985920  sources/install.wim
";
        let info = parse_iso_listing(
            Path::new("win11.iso"),
            9_047_330_816,
            "CCCOMA_X64FRE_EN-US_DV9".into(),
            sample,
        );
        assert_eq!(info.kind, ImageKind::WindowsIso);
        assert!(info.has_efi);
        assert!(info.has_bios);
        assert_eq!(info.install_wim_bytes, Some(8_155_984_950));
        assert!(info.needs_ntfs);
    }
}
