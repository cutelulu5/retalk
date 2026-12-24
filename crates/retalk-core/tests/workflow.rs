//! A local, reproducible path from Tesseract coordinates to a clean, restored
//! reply. Coordinates reproduce overlapping word boxes from a synthetic CJK UI.

use retalk_core::{
    config::RoleMemory, layout_parser::parse_layout,
    llm::ThinkFilter, ocr::parse_tesseract_tsv, privacy::PiiMasker,
    prompt::build_masked_prompt, RelationshipRole, ReplyMode, ScreenPoint, SenderRole,
};

#[test]
fn overlapping_cjk_words_and_scrolled_draft_keep_the_full_intent_private() {
    let tsv = "\
level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext
5\t1\t1\t1\t1\t1\t46\t32\t42\t22\t96\t搜索
5\t1\t2\t1\t1\t1\t289\t35\t189\t26\t90\t王总（甲方）
5\t1\t3\t1\t1\t1\t42\t140\t41\t21\t93\t其他联系人
5\t1\t4\t1\t1\t1\t197\t142\t38\t12\t96\t14:20
4\t1\t6\t1\t1\t0\t319\t177\t185\t22\t-1\t
5\t1\t6\t1\t1\t1\t319\t177\t150\t22\t93\t演示
5\t1\t6\t1\t1\t2\t372\t173\t24\t37\t90\t稿
5\t1\t6\t1\t1\t3\t395\t177\t45\t22\t95\t准备
5\t1\t6\t1\t1\t4\t439\t173\t18\t37\t96\t好
5\t1\t6\t1\t1\t5\t456\t173\t21\t37\t93\t了
5\t1\t6\t1\t1\t6\t474\t179\t30\t20\t91\t吗
5\t1\t6\t1\t1\t7\t495\t173\t12\t37\t93\t?
5\t1\t7\t1\t1\t1\t319\t206\t139\t22\t95\t需要打印两份。
4\t1\t8\t1\t1\t0\t831\t266\t86\t21\t-1\t
5\t1\t8\t1\t1\t1\t831\t266\t86\t21\t96\t还
5\t1\t8\t1\t1\t2\t860\t262\t21\t36\t97\t有
5\t1\t8\t1\t1\t3\t881\t266\t25\t21\t92\t两
5\t1\t8\t1\t1\t4\t905\t262\t15\t36\t94\t页
5\t1\t9\t1\t1\t1\t41\t660\t86\t22\t93\t私密摘要
5\t1\t10\t1\t1\t1\t305\t651\t151\t22\t92\t明天上午能完成
4\t1\t11\t1\t1\t0\t304\t682\t119\t22\t-1\t
5\t1\t11\t1\t1\t1\t304\t682\t64\t22\t96\t您
5\t1\t11\t1\t1\t2\t337\t678\t19\t37\t96\t看
5\t1\t11\t1\t1\t3\t372\t685\t7\t16\t96\t可
5\t1\t11\t1\t1\t4\t377\t684\t46\t20\t93\t以
5\t1\t11\t1\t1\t5\t401\t678\t17\t37\t92\t吗
5\t1\t11\t1\t1\t6\t417\t678\t11\t37\t92\t?
5\t1\t12\t1\t1\t1\t894\t753\t34\t18\t93\t发送";
    let boxes = parse_tesseract_tsv(tsv).unwrap();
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
