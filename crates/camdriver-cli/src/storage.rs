//! Camera storage browsing, download, and deletion commands.

use std::fs;
use std::path::{Path, PathBuf};

use camdriver_usb::{CameraSelector, UsbPtpSession};

use crate::args::{DownloadOptions, FilesOptions};
use crate::format::{
    derive_thumb_filename, format_bytes, format_object_date, format_storage_access,
    format_storage_type, sanitize_filename,
};

/// Lists storage volumes and all objects stored on them.
pub fn cmd_files(
    selector: &CameraSelector,
    opts: FilesOptions,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut session = UsbPtpSession::open(selector)?;
    let storage_ids = match opts.storage_id {
        Some(sid) => vec![sid],
        None => session.storage_ids()?.into_vec(),
    };

    if storage_ids.is_empty() {
        println!("No storage volumes reported.");
        return Ok(());
    }

    for (idx, sid) in storage_ids.iter().copied().enumerate() {
        if idx > 0 {
            println!();
        }
        print_storage_header(&mut session, sid);

        let handles = session.object_handles(sid, None, None)?;
        if handles.is_empty() {
            println!("  (empty)");
            continue;
        }

        println!(
            "  {:<10}  {:<18}  {:<18}  {:>10}  {:<11}  Date",
            "Handle", "Filename", "Format", "Size", "Dimensions"
        );
        println!(
            "  {:-<10}  {:-<18}  {:-<18}  {:-<10}  {:-<11}  {:-<19}",
            "", "", "", "", "", ""
        );

        for handle in handles {
            match session.object_info(handle) {
                Ok(info) => {
                    let filename = if info.filename.is_empty() {
                        "-"
                    } else {
                        info.filename.as_str()
                    };
                    let dims = if info.image_pix_width > 0 && info.image_pix_height > 0 {
                        format!("{}x{}", info.image_pix_width, info.image_pix_height)
                    } else {
                        "-".to_owned()
                    };
                    println!(
                        "  0x{handle:08X}  {filename:<18}  {:<18}  {:>10}  {dims:<11}  {}",
                        info.object_format.to_string(),
                        format_bytes(u64::from(info.object_compressed_size)),
                        format_object_date(&info.capture_date)
                    );
                }
                Err(err) => println!("  0x{handle:08X}  <error: {err}>"),
            }
        }
    }

    Ok(())
}

fn print_storage_header(session: &mut UsbPtpSession, sid: u32) {
    match session.storage_info(sid) {
        Ok(st) => {
            let desc = if st.storage_description.is_empty() {
                "Storage"
            } else {
                st.storage_description.as_str()
            };
            let label = if st.volume_label.is_empty() {
                "-"
            } else {
                st.volume_label.as_str()
            };
            println!(
                "Storage 0x{sid:08X}: {desc} (label: {label}, {}, {}, {} / {} free)",
                format_storage_type(st.storage_type),
                format_storage_access(st.access_capability),
                format_bytes(st.free_space_in_bytes),
                format_bytes(st.max_capacity),
            );
        }
        Err(err) => println!("Storage 0x{sid:08X}: <unavailable: {err}>"),
    }
}

/// Downloads an object or thumbnail from camera storage to disk.
pub fn cmd_download(
    selector: &CameraSelector,
    opts: &DownloadOptions,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut session = UsbPtpSession::open(selector)?;
    let info = session.object_info(opts.handle)?;

    let default_name = if opts.thumb {
        derive_thumb_filename(&info.filename, opts.handle)
    } else {
        sanitize_filename(&info.filename, &format!("object_{:08x}.bin", opts.handle))
    };
    let dest = resolve_output_path(opts.out.as_deref(), &default_name);

    let mut data = Vec::new();
    if opts.thumb {
        session.get_thumb(opts.handle, &mut data)?;
    } else {
        session.get_object(opts.handle, &mut data)?;
    }

    fs::write(&dest, &data)?;
    let kind = if opts.thumb { "thumbnail" } else { "object" };
    println!(
        "Downloaded {kind} 0x{:08X} -> {} ({})",
        opts.handle,
        dest.display(),
        format_bytes(data.len() as u64)
    );
    Ok(())
}

/// Deletes an object handle from camera storage.
pub fn cmd_delete(selector: &CameraSelector, handle: u32) -> Result<(), Box<dyn std::error::Error>> {
    let mut session = UsbPtpSession::open(selector)?;
    session.delete_object(handle)?;
    println!("Deleted object 0x{handle:08X}.");
    Ok(())
}

fn resolve_output_path(out: Option<&Path>, default_name: &str) -> PathBuf {
    match out {
        Some(path) if path.is_dir() => path.join(default_name),
        Some(path) => path.to_path_buf(),
        None => PathBuf::from(default_name),
    }
}
