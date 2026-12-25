//! Real CPU inference over generated chat windows, without credentials or a desktop.
use retalk_core::{
    layout_parser::{parse_context, ChatArea},
    ocr::LocalOcrManager,
    profiles::ProfileSettings,
    SenderRole,
};
use std::{process::Command, time::Instant};

const EXPECTED: [&str; 7] = [
    "明天下午三点开会，记得带上项目资料",
    "好的，我确认一下时间",
    "周五之前能把最新的报价单发给我吗?",
    "预算是3500元，合同编号A2026",
    "收到，稍后发给你",
    "会议室改到二楼，别走错了",
    "麻烦把修改后的方案同步给研发同事",
];

fn normalize(text: &str) -> String {
    text.replace('？', "?").replace(' ', "")
}

async fn chat(ocr: &LocalOcrManager, app: &str, theme: &str, scale: &str, size: &str) {
    let fixture = Command::new("python3")
        .args(["tests/chat_fixture.py", app, theme, scale, size])
        .output()
        .unwrap();
    assert!(
        fixture.status.success(),
        "{}",
        String::from_utf8_lossy(&fixture.stderr)
    );
    verify(ocr, app, &fixture.stdout, scale.parse().unwrap()).await;
    println!("{app} {theme} {size}px {scale}× OK");
}

// The bundled smoke case runs on headless CI without fonts or Python.
// Recreate it with python3 tests/chat_fixture.py WeChat light 1 13 > tests/data/wechat.png.
#[tokio::test]
async fn embedded_chinese_chat() {
    let ocr = LocalOcrManager::detect().await.unwrap();
    assert!(ocr.backend_name().contains("PP-OCRv6 Small"));
    verify(&ocr, "WeChat", include_bytes!("data/wechat.png"), 1.0).await;
}

async fn verify(ocr: &LocalOcrManager, app: &str, png: &[u8], scale: f64) {
    let mut image = image::load_from_memory(png).unwrap().into_rgba8();
    let (w, h) = image.dimensions();
    let panel = ChatArea::mask_window(&mut image, None, app, scale);
    let bounds = panel.bounds(w);
    let start = Instant::now();
    let boxes = ocr.recognize_chat(image, bounds, scale).await.unwrap();
    print!("OCR {:?} ", start.elapsed());
    for b in &boxes {
        assert_eq!(b.rect.intersection(bounds), Some(b.rect));
        for excluded in ["其他联系人", "输入区草稿", "群成员名单"] {
            assert!(!b.text.contains(excluded));
        }
    }
    let ctx = parse_context(app, "", w, h, &boxes, Some(panel));
    assert_eq!(ctx.contact_name.as_deref(), Some("张经理"));
    let profiles = ProfileSettings { enabled: true, ..Default::default() };
    assert!(profiles.identify(&ctx, Some(panel), &boxes).is_some(), "{app} {scale}×");
    assert_eq!(ctx.messages.len(), EXPECTED.len(), "{:?}", ctx.messages);
    for (i, msg) in ctx.messages.iter().enumerate() {
        assert_eq!(
            msg.sender,
            if i % 2 == 0 {
                SenderRole::Other
            } else {
                SenderRole::Me
            }
        );
        assert_eq!(normalize(&msg.text), EXPECTED[i]);
    }
}

#[tokio::test]
#[ignore = "needs Python Pillow and Noto Sans CJK"]
async fn chinese_desktop_chats() {
    let ocr = LocalOcrManager::detect().await.unwrap();
    for (app, theme, scale, size) in [
        ("WeChat", "light", "1", "13"),
        ("WeChat", "dark", "1.5", "15"),
        ("QQ", "light", "1", "15"),
        ("QQ", "dark", "1.25", "14"),
        ("Feishu", "light", "2", "14"),
        ("Feishu", "dark", "1", "16"),
    ] {
        chat(&ocr, app, theme, scale, size).await;
    }
}

#[tokio::test]
#[ignore = "small text benchmark, needs Python Pillow and Noto Sans CJK"]
async fn small_chinese_chats() {
    let ocr = LocalOcrManager::detect().await.unwrap();
    for size in ["10", "11", "12"] {
        for app in ["WeChat", "QQ", "Feishu"] {
            for theme in ["light", "dark"] {
                chat(&ocr, app, theme, "1", size).await;
            }
        }
    }
}
