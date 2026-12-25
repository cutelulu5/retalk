//! A local, reproducible path from OCR coordinates to a clean, restored
//! reply. Coordinates reproduce overlapping word boxes from a synthetic CJK UI.

use retalk_core::{
    config::RoleMemory, layout_parser::parse_layout,
    llm::ThinkFilter, OcrBox, Rect, privacy::PiiMasker,
    prompt::build_masked_prompt, RelationshipRole, ReplyMode, ScreenPoint, SenderRole,
};

#[test]
fn overlapping_cjk_words_and_scrolled_draft_keep_the_full_intent_private() {
    let boxes = vec![
        OcrBox::new("搜索", Rect::new(46, 32, 88, 54), 0.96),
        OcrBox::new("王总（甲方）", Rect::new(289, 35, 478, 61), 0.90),
        OcrBox::new("其他联系人", Rect::new(42, 140, 83, 161), 0.93),
        OcrBox::new("14:20", Rect::new(197, 142, 235, 154), 0.96),
        OcrBox::new("演示", Rect::new(319, 177, 469, 199), 0.93),
        OcrBox::new("稿", Rect::new(372, 177, 396, 199), 0.90),
        OcrBox::new("准备", Rect::new(395, 177, 440, 199), 0.95),
        OcrBox::new("好", Rect::new(439, 177, 457, 199), 0.96),
        OcrBox::new("了", Rect::new(456, 177, 477, 199), 0.93),
        OcrBox::new("吗", Rect::new(474, 177, 504, 199), 0.91),
        OcrBox::new("?", Rect::new(495, 177, 504, 199), 0.93),
        OcrBox::new("需要打印两份。", Rect::new(319, 206, 458, 228), 0.95),
        OcrBox::new("还", Rect::new(831, 266, 917, 287), 0.96),
        OcrBox::new("有", Rect::new(860, 266, 881, 287), 0.97),
        OcrBox::new("两", Rect::new(881, 266, 906, 287), 0.92),
        OcrBox::new("页", Rect::new(905, 266, 917, 287), 0.94),
        OcrBox::new("私密摘要", Rect::new(41, 660, 127, 682), 0.93),
        OcrBox::new("明天上午能完成", Rect::new(305, 651, 456, 673), 0.92),
        OcrBox::new("您", Rect::new(304, 682, 368, 704), 0.96),
        OcrBox::new("看", Rect::new(337, 682, 356, 704), 0.96),
        OcrBox::new("可", Rect::new(372, 682, 379, 704), 0.96),
        OcrBox::new("以", Rect::new(377, 682, 423, 704), 0.93),
        OcrBox::new("吗", Rect::new(401, 682, 418, 704), 0.92),
        OcrBox::new("?", Rect::new(417, 682, 423, 704), 0.92),
        OcrBox::new("发送", Rect::new(894, 753, 928, 771), 0.93),
    ];
    let ctx = parse_layout("微信", "微信", 1000, 800, &boxes);
    assert_eq!(ctx.messages.len(), 2);
    assert_eq!(ctx.messages[0].sender, SenderRole::Other);
    assert_eq!(ctx.messages[0].text, "演示稿准备好了吗?\n需要打印两份。");
    assert_eq!(ctx.messages[1].text, "还有两页");
    assert_eq!(ctx.input_anchor, ScreenPoint { x: ctx.x_main_left + 24, y: 636 });

    let draft = "印刷费200元，请联系13800138000。\n明天上午能完成，您看可以吗？";
    let mut roles = RoleMemory::default();
    roles.remember("微信", "王总（甲方）", RelationshipRole::Client);
    let role = roles
        .lookup(&ctx.app_name, ctx.contact_name.as_deref().unwrap())
        .unwrap();
    let mode = ReplyMode::PolishDraft {
        raw_draft: draft.to_owned(),
    };
    let mut masker = PiiMasker::new();
    let prompt = build_masked_prompt(&ctx, role, &mode, &mut masker);
    assert!(prompt.user.contains("印刷费[AMOUNT_1]，请联系[PHONE_1]。"));
    for private in ["其他联系人", "私密摘要", "13800138000", "200元", "您看可以吗?"] {
        assert!(!prompt.user.contains(private));
    }

    let mut filter = ThinkFilter::new();
    let mut reply = String::new();
    for delta in [
        "<thin",
        "k>内部</th",
        "ink>印刷费为[AM",
        "OUNT_1]，请联系[PHONE_",
        "1]。",
    ] {
        reply.push_str(&filter.push(delta));
    }
    reply.push_str(&filter.finish());
    assert_eq!(masker.unmask(&reply), "印刷费为200元，请联系13800138000。");
}
