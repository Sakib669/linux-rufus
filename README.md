# Rufus Linux (`rufus-linux`)

A native, non-web Linux desktop application written in **Rust (`eframe`/`egui`)** for creating bootable Windows and Linux USB drives—modeled after Rufus.

## Features
- **USB-Only Safety Filter:** Parses `lsblk` JSON and only lists removable USB disks (`tran == "usb"`, `rm` or `hotplug`), preventing accidental wipes of internal SATA/NVMe drives.
- **ISO / IMG Inspection:** Detects Windows ISOs vs Linux/Hybrid ISOs vs raw disk images, checks UEFI/Legacy BIOS support, and detects `install.wim`/`install.esd` > 4 GiB (auto-selecting NTFS).
- **Built-in SHA256 Verifier:** Streaming SHA256 checksum calculation with progress bar.
- **Rufus-Style Flashing:**
  - Windows NTFS (> 4 GiB) via `woeusb` (UEFI:NTFS + Legacy GRUB)
  - Optional **Windows 11 Bypass** (`autounattend.xml` for TPM 2.0, Secure Boot, 4 GB RAM, and `BypassNRO` local account)
  - `GPT` / `MBR` with `FAT32`, `exFAT`, or `NTFS`
  - `DD Image` mode (`dd bs=4M conv=fsync`)
- **Privilege Separation:** UI and inspection run unprivileged; flashing runs via `pkexec` after explicit confirmation.

## Build & Run
```bash
cargo build --release
./target/release/rufus-linux
```

## CLI Mode
```bash
./target/release/rufus-linux --list
./target/release/rufus-linux --inspect /path/to/windows11.iso
```

## Test
```bash
cargo test
```
