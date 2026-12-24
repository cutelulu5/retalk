//! Check the locally installed OCR backend with an in-memory synthetic frame.
//! Run with `cargo run -p retalk-core --example ocr_probe`.

use image::{Rgba, RgbaImage};
use retalk_core::ocr::LocalOcrManager;

fn fixture() -> RgbaImage {
    // A tiny bitmap alphabet keeps this diagnostic independent of system fonts.
    const H: [u8; 7] = [17, 17, 17, 31, 17, 17, 17];
    const E: [u8; 7] = [31, 16, 16, 30, 16, 16, 31];
    const L: [u8; 7] = [16, 16, 16, 16, 16, 16, 31];
    const O: [u8; 7] = [14, 17, 17, 17, 17, 17, 14];
    let mut image = RgbaImage::from_pixel(320, 120, Rgba([255; 4]));
    for (i, glyph) in [H, E, L, L, O].iter().enumerate() {
        for (y, row) in glyph.iter().enumerate() {
            for x in 0..5 {
                if row & (16 >> x) == 0 {
                    continue;
                }
                let left = 28 + (7 * i as u32 + x) * 8;
                let top = 32 + y as u32 * 8;
                for py in top..top + 8 {
                    for px in left..left + 8 {
                        image.put_pixel(px, py, Rgba([0, 0, 0, 255]));
                    }
                }
            }
        }
    }
    image
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let manager = LocalOcrManager::detect().await?;
    println!("OCR backend: {}", manager.backend_name());
    let boxes = manager.recognize(fixture()).await?;
    println!("Expected HELLO, received {boxes:?}");
    let text: String = boxes.iter().map(|b| b.text.as_str()).collect();
    if !text.eq_ignore_ascii_case("HELLO") {
        return Err("unexpected OCR result, check the eng language pack".into());
    }
    if boxes.iter().any(|b| {
        let r = b.rect;
        r.width() == 0 || r.height() == 0 || r.x1 < 0 || r.y1 < 0 || r.x2 > 320 || r.y2 > 120
    }) {
        return Err("OCR returned a box outside the test frame".into());
    }
    Ok(())
}
