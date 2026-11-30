use crate::flash::{
    execute_flash, sanitize_label, FileSystem, FlashConfig, PartitionScheme, WriteMode,
};
use crate::iso::{compute_sha256, inspect_image, ImageKind, IsoInfo};
use crate::usb::{format_bytes, list_usb_devices, UsbDevice};
use eframe::egui;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::thread;

enum WorkerMsg {
    Log(String),
    HashProgress(f32),
    HashDone(Result<String, String>),
    FlashDone(Result<(), String>),
}

pub struct RufusApp {
    devices: Vec<UsbDevice>,
    selected_device: usize,
    iso_path_input: String,
    iso_info: Option<IsoInfo>,
    sha256_result: Option<String>,
    hash_progress: Option<f32>,

    scheme: PartitionScheme,
    filesystem: FileSystem,
    write_mode: WriteMode,
    volume_label: String,
    bypass_win11: bool,

    confirm_open: bool,
    busy: bool,
    logs: Vec<String>,
    rx: Option<Receiver<WorkerMsg>>,
}

impl RufusApp {
    pub fn new() -> Self {
        let mut app = Self {
            devices: Vec::new(),
            selected_device: 0,
            iso_path_input: String::new(),
            iso_info: None,
            sha256_result: None,
            hash_progress: None,
            scheme: PartitionScheme::Mbr,
            filesystem: FileSystem::Ntfs,
            write_mode: WriteMode::StandardIso,
            volume_label: "BOOT_USB".to_string(),
            bypass_win11: true,
            confirm_open: false,
            busy: false,
            logs: vec!["Ready. Select a USB drive and an ISO/IMG file.".to_string()],
            rx: None,
        };
        app.refresh_devices();
        app
    }

    fn refresh_devices(&mut self) {
        match list_usb_devices() {
            Ok(devs) => {
                self.devices = devs;
                if self.selected_device >= self.devices.len() {
                    self.selected_device = 0;
                }
                self.logs.push(format!("Detected {} USB drive(s).", self.devices.len()));
            }
            Err(e) => self.logs.push(format!("Device scan error: {e}")),
        }
    }

    fn load_iso(&mut self, path: PathBuf) {
        self.iso_path_input = path.to_string_lossy().to_string();
        self.sha256_result = None;
        match inspect_image(&path) {
            Ok(info) => {
                self.volume_label = sanitize_label(&info.volume_id, self.filesystem);
                if info.kind == ImageKind::WindowsIso && info.needs_ntfs {
                    self.filesystem = FileSystem::Ntfs;
                    self.write_mode = WriteMode::StandardIso;
                } else if info.kind == ImageKind::RawDiskImage {
                    self.write_mode = WriteMode::DdImage;
                }
                self.logs.push(format!(
                    "Loaded {} ({}, {:?})",
                    path.display(),
                    format_bytes(info.size_bytes),
                    info.kind
                ));
                self.iso_info = Some(info);
            }
            Err(e) => {
                self.iso_info = None;
                self.logs.push(format!("ISO inspect error: {e}"));
            }
        }
    }

    fn start_sha256(&mut self) {
        let Some(info) = &self.iso_info else { return };
        let path = info.path.clone();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.busy = true;
        self.hash_progress = Some(0.0);
        self.sha256_result = None;
        self.logs.push(format!("Calculating SHA256 for {}...", path.display()));

        thread::spawn(move || {
            let res = compute_sha256(&path, |p| {
                let _ = tx.send(WorkerMsg::HashProgress(p));
            });
            let _ = tx.send(WorkerMsg::HashDone(res));
        });
    }

    fn start_flash(&mut self) {
        let Some(dev) = self.devices.get(self.selected_device).cloned() else {
            self.logs.push("No USB device selected.".to_string());
            return;
        };
        let Some(iso) = self.iso_info.clone() else {
            self.logs.push("No ISO/IMG file selected.".to_string());
            return;
        };

        let cfg = FlashConfig {
            device: dev,
            iso,
            scheme: self.scheme,
            filesystem: self.filesystem,
            write_mode: self.write_mode,
            volume_label: self.volume_label.clone(),
            bypass_win11: self.bypass_win11,
        };

        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.busy = true;
        self.logs.push(format!(
            "Starting flash to {} ({})...",
            cfg.device.path, cfg.device.model
        ));

        thread::spawn(move || {
            let res = execute_flash(&cfg, |line| {
                let _ = tx.send(WorkerMsg::Log(line));
            });
            let _ = tx.send(WorkerMsg::FlashDone(res));
        });
    }

    fn poll_worker(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.rx else { return };
        let mut finished = false;
        while let Ok(msg) = rx.try_recv() {
            match msg {
                WorkerMsg::Log(line) => self.logs.push(line),
                WorkerMsg::HashProgress(p) => self.hash_progress = Some(p),
                WorkerMsg::HashDone(res) => {
                    self.hash_progress = None;
                    match res {
                        Ok(hex) => {
                            self.logs.push(format!("SHA256: {hex}"));
                            self.sha256_result = Some(hex);
                        }
                        Err(e) => self.logs.push(format!("SHA256 error: {e}")),
                    }
                    finished = true;
                }
                WorkerMsg::FlashDone(res) => {
                    match res {
                        Ok(()) => self.logs.push("Flash completed successfully.".to_string()),
                        Err(e) => self.logs.push(format!("ERROR: {e}")),
                    }
                    finished = true;
                }
            }
        }
        if finished {
            self.busy = false;
            self.rx = None;
            self.refresh_devices();
        } else {
            ctx.request_repaint();
        }
    }
}

impl eframe::App for RufusApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_worker(ctx);

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Rufus Linux — Bootable USB Creator");
            ui.add_space(6.0);

            ui.group(|ui| {
                ui.label(egui::RichText::new("Drive Properties").strong());
                ui.horizontal(|ui| {
                    ui.label("Device:");
                    let selected_text = self
                        .devices
                        .get(self.selected_device)
                        .map(|d| d.display_label())
                        .unwrap_or_else(|| "No USB drives detected".to_string());

                    egui::ComboBox::from_id_salt("usb_device_combo")
                        .selected_text(selected_text)
                        .width(340.0)
                        .show_ui(ui, |ui| {
                            for (i, dev) in self.devices.iter().enumerate() {
                                ui.selectable_value(&mut self.selected_device, i, dev.display_label());
                            }
                        });

                    if ui.add_enabled(!self.busy, egui::Button::new("Refresh")).clicked() {
                        self.refresh_devices();
                    }
                });

                ui.horizontal(|ui| {
                    ui.label("Boot selection:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.iso_path_input)
                            .desired_width(270.0)
                            .hint_text("Select .iso or .img file..."),
                    );
                    if ui.add_enabled(!self.busy, egui::Button::new("SELECT")).clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("Disk Images", &["iso", "img", "raw"])
                            .pick_file()
                        {
                            self.load_iso(path);
                        }
                    }
                    if ui
                        .add_enabled(!self.busy && self.iso_info.is_some(), egui::Button::new("SHA256"))
                        .clicked()
                    {
                        self.start_sha256();
                    }
                });

                if let Some(info) = &self.iso_info {
                    let kind_str = match info.kind {
                        ImageKind::WindowsIso => "Windows ISO",
                        ImageKind::LinuxOrHybridIso => "Linux / Hybrid ISO",
                        ImageKind::RawDiskImage => "Raw Disk Image",
                    };
                    let wim_note = info
                        .install_wim_bytes
                        .map(|s| format!(" | install.wim/esd: {}", format_bytes(s)))
                        .unwrap_or_default();
                    ui.label(
                        egui::RichText::new(format!(
                            "Detected: {kind_str} ({})",
                            format_bytes(info.size_bytes)
                        ))
                        .small(),
                    );
                    ui.label(
                        egui::RichText::new(format!(
                            "UEFI: {} | BIOS: {}{}",
                            if info.has_efi { "Yes" } else { "No" },
                            if info.has_bios { "Yes" } else { "No" },
                            wim_note
                        ))
                        .small(),
                    );
                }

                if let Some(p) = self.hash_progress {
                    ui.add(egui::ProgressBar::new(p).text(format!("SHA256: {:.0}%", p * 100.0)));
                }
                if let Some(hash) = &self.sha256_result {
                    ui.label(egui::RichText::new(format!("SHA256: {hash}")).monospace().small());
                }
            });

            ui.add_space(6.0);

            ui.group(|ui| {
                ui.label(egui::RichText::new("Format & Boot Options").strong());
                ui.horizontal(|ui| {
                    ui.label("Partition scheme:");
                    ui.radio_value(&mut self.scheme, PartitionScheme::Mbr, "MBR (BIOS/UEFI)");
                    ui.radio_value(&mut self.scheme, PartitionScheme::Gpt, "GPT (UEFI)");
                });

                ui.horizontal(|ui| {
                    ui.label("File system:");
                    ui.radio_value(&mut self.filesystem, FileSystem::Ntfs, "NTFS");
                    ui.radio_value(&mut self.filesystem, FileSystem::Fat32, "FAT32");
                    ui.radio_value(&mut self.filesystem, FileSystem::Exfat, "exFAT");
                });

                ui.horizontal(|ui| {
                    ui.label("Write mode:");
                    ui.radio_value(&mut self.write_mode, WriteMode::StandardIso, "Standard ISO");
                    ui.radio_value(&mut self.write_mode, WriteMode::DdImage, "DD Image");
                });

                ui.horizontal(|ui| {
                    ui.label("Volume label:");
                    ui.text_edit_singleline(&mut self.volume_label);
                });

                if self.iso_info.as_ref().is_some_and(|i| i.kind == ImageKind::WindowsIso) {
                    ui.checkbox(
                        &mut self.bypass_win11,
                        "Windows 11 Bypass (TPM 2.0, Secure Boot, 4GB RAM & Local Account via autounattend.xml)",
                    );
                }
            });

            ui.add_space(8.0);

            ui.horizontal(|ui| {
                let can_start = !self.busy && !self.devices.is_empty() && self.iso_info.is_some();
                if ui.add_enabled(can_start, egui::Button::new("START")).clicked() {
                    self.confirm_open = true;
                }
                if self.busy {
                    ui.spinner();
                    ui.label("Operation in progress...");
                }
            });

            ui.add_space(6.0);
            ui.label(egui::RichText::new("Status Log").strong());
            egui::ScrollArea::vertical()
                .max_height(180.0)
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    for line in &self.logs {
                        ui.add(egui::Label::new(egui::RichText::new(line).monospace().small()).wrap());
                    }
                });
        });

        if self.confirm_open {
            egui::Window::new("Confirm USB Erase")
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    if let Some(dev) = self.devices.get(self.selected_device) {
                        ui.label(format!(
                            "WARNING: ALL DATA ON {} WILL BE DESTROYED!",
                            dev.display_label()
                        ));
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("OK — Erase & Flash").clicked() {
                            self.confirm_open = false;
                            self.start_flash();
                        }
                        if ui.button("Cancel").clicked() {
                            self.confirm_open = false;
                        }
                    });
                });
        }
    }
}
