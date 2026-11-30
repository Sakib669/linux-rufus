mod app;
mod flash;
mod iso;
mod usb;

use app::RufusApp;
use iso::inspect_image;
use std::path::PathBuf;
use usb::{format_bytes, list_usb_devices};

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();

    if args.get(1).map(String::as_str) == Some("--list") {
        match list_usb_devices() {
            Ok(devs) if devs.is_empty() => println!("No removable USB drives found."),
            Ok(devs) => {
                for d in devs {
                    println!("{}", d.display_label());
                }
            }
            Err(e) => eprintln!("Error: {e}"),
        }
        return Ok(());
    }

    if args.get(1).map(String::as_str) == Some("--inspect") {
        let Some(p) = args.get(2) else {
            eprintln!("Usage: rufus-linux --inspect <path-to-iso>");
            return Ok(());
        };
        match inspect_image(&PathBuf::from(p)) {
            Ok(info) => {
                println!(
                    "File: {}\nSize: {}\nVolume ID: {}\nKind: {:?}\nUEFI: {} | BIOS: {}\nNeeds NTFS (>4GB WIM/ESD): {}",
                    info.path.display(),
                    format_bytes(info.size_bytes),
                    info.volume_id,
                    info.kind,
                    info.has_efi,
                    info.has_bios,
                    info.needs_ntfs
                );
            }
            Err(e) => eprintln!("Error: {e}"),
        }
        return Ok(());
    }

    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([560.0, 560.0])
            .with_min_inner_size([500.0, 480.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Rufus Linux",
        options,
        Box::new(|_cc| Ok(Box::new(RufusApp::new()))),
    )
}
