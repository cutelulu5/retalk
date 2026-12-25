use eframe::egui::{Context, FontData, FontDefinitions, FontFamily};
use std::{fs, path::{Path, PathBuf}, sync::{Arc, OnceLock}};

pub fn install(ctx: &Context) {
    // A TTC can be tens of megabytes. Reuse its bytes across preview windows.
    static FONT: OnceLock<Option<Arc<FontData>>> = OnceLock::new();
    static MEDIUM: OnceLock<Option<Arc<FontData>>> = OnceLock::new();
    let mut fonts = FontDefinitions::default();
    if let Some(font) = FONT.get_or_init(|| find().map(Arc::new)) {
        fonts.font_data.insert("retalk-cjk".into(), font.clone());
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            // CJK punctuation should use the same face as the surrounding
            // text, before the emoji fonts get a chance to draw it.
            let names = fonts.families.entry(family).or_default();
            names.insert(1.min(names.len()), "retalk-cjk".into());
        }
    }
    let mut emphasis = fonts.families[&FontFamily::Proportional].clone();
    if let Some(font) = MEDIUM.get_or_init(|| {
        #[cfg(target_os = "linux")]
        { read_font(Path::new("/usr/share/fonts/opentype/noto/NotoSansCJK-Medium.ttc"), 2).map(Arc::new) }
        #[cfg(windows)]
        { read_font(&font_dir().join("msyhbd.ttc"), 0).map(Arc::new) }
        #[cfg(not(any(target_os = "linux", windows)))]
        { None }
    }) {
        fonts.font_data.insert("retalk-medium".into(), font.clone());
        emphasis.insert(0, "retalk-medium".into());
    }
    fonts.families.insert(FontFamily::Name("medium".into()), emphasis);
    ctx.set_fonts(fonts);
}

fn read_font(path: &Path, index: u32) -> Option<FontData> {
    let data = fs::read(path).ok()?;
    // Reject missing faces, invalid files and Latin-only fontconfig matches
    // before handing the data to egui's font atlas.
    let face = ttf_parser::Face::parse(&data, index).ok()?;
    face.glyph_index('中')?;
    face.glyph_index('文')?;
    let mut font = FontData::from_owned(data);
    font.index = index;
    Some(font)
}

#[cfg(windows)]
fn font_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into())).join("Fonts")
}

fn find() -> Option<FontData> {
    #[cfg(target_os = "linux")]
    {
        let candidates = [
            ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 2),
            ("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", 2),
            ("/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc", 2),
            ("/usr/share/fonts/opentype/source-han-sans/SourceHanSansSC-Regular.otf", 0),
            ("/usr/share/fonts/adobe-source-han-sans/SourceHanSansCN-Regular.otf", 0),
            ("/usr/share/fonts/truetype/wqy/wqy-microhei.ttc", 0),
            ("/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc", 0),
            ("/usr/share/fonts/wqy-microhei/wqy-microhei.ttc", 0),
        ];
        for (path, index) in candidates {
            if let Some(font) = read_font(Path::new(path), index) {
                return Some(font);
            }
        }
        // Include user-installed and distribution-specific fonts.
        let output = std::process::Command::new("fc-match")
            .args(["-f", "%{file}\\n%{index}\\n", "sans-serif:lang=zh-cn"]).output().ok()?;
        let text = String::from_utf8(output.stdout).ok()?;
        let mut lines = text.lines();
        let path = PathBuf::from(lines.next()?);
        read_font(&path, lines.next()?.parse().ok()?)
    }
    #[cfg(windows)]
    {
        let dir = font_dir();
        [("msyh.ttc", 0), ("msyh.ttf", 0), ("NotoSansCJK-Regular.ttc", 2),
         ("NotoSansCJKsc-Regular.otf", 0), ("simhei.ttf", 0), ("simsun.ttc", 0)]
            .iter().find_map(|(name, face)| read_font(&dir.join(name), *face))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    None
}
