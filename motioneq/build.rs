//! Gives MotionEQ.exe its icon and version details (shown in Explorer, Task
//! Manager and Windows' startup apps list), as MotionHub does. The icon is
//! drawn by the same code as the window icon (`src/brand_draw.rs`).

#[path = "src/brand_draw.rs"]
mod brand_draw;

use std::io::Write;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=src/brand_draw.rs");
    println!("cargo:rerun-if-changed=build.rs");

    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let ico_path = out.join("MotionEQ.ico");
    std::fs::write(&ico_path, build_ico(&[16, 20, 24, 32, 40, 48, 64, 96, 128, 256])).expect("write icon");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon(ico_path.to_str().unwrap());
        res.set("FileDescription", "MotionEQ");
        res.set("ProductName", "MotionEQ");
        res.set("CompanyName", "Motion");
        res.set("InternalName", "MotionEQ");
        res.set("OriginalFilename", "MotionEQ.exe");
        res.compile().expect("embed icon and version info");
    }
}

/// An .ico file holding the logo at each size, as 32-bit images with alpha.
fn build_ico(sizes: &[u32]) -> Vec<u8> {
    let images: Vec<Vec<u8>> = sizes.iter().map(|&s| bmp_entry(s)).collect();
    let mut ico = Vec::new();
    ico.write_all(&0u16.to_le_bytes()).unwrap();
    ico.write_all(&1u16.to_le_bytes()).unwrap(); // type: icon
    ico.write_all(&(sizes.len() as u16).to_le_bytes()).unwrap();
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (&s, img) in sizes.iter().zip(&images) {
        let dim = if s >= 256 { 0u8 } else { s as u8 }; // 0 means 256
        ico.extend_from_slice(&[dim, dim, 0, 0]);
        ico.write_all(&1u16.to_le_bytes()).unwrap();
        ico.write_all(&32u16.to_le_bytes()).unwrap();
        ico.write_all(&(img.len() as u32).to_le_bytes()).unwrap();
        ico.write_all(&offset.to_le_bytes()).unwrap();
        offset += img.len() as u32;
    }
    for img in images {
        ico.extend_from_slice(&img);
    }
    ico
}

/// One icon image: BITMAPINFOHEADER + bottom-up BGRA pixels + an (empty) AND mask.
fn bmp_entry(size: u32) -> Vec<u8> {
    let rgba = brand_draw::icon_rgba(size);
    let mut v = Vec::new();
    v.write_all(&40u32.to_le_bytes()).unwrap();
    v.write_all(&(size as i32).to_le_bytes()).unwrap();
    v.write_all(&((size * 2) as i32).to_le_bytes()).unwrap();
    v.write_all(&1u16.to_le_bytes()).unwrap();
    v.write_all(&32u16.to_le_bytes()).unwrap();
    v.write_all(&0u32.to_le_bytes()).unwrap();
    v.write_all(&(size * size * 4).to_le_bytes()).unwrap();
    v.write_all(&[0u8; 16]).unwrap();
    for y in (0..size).rev() {
        for x in 0..size {
            let i = ((y * size + x) * 4) as usize;
            v.extend_from_slice(&[rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
        }
    }
    let row = (size.div_ceil(32) * 4) as usize;
    v.extend(std::iter::repeat_n(0u8, row * size as usize));
    v
}
