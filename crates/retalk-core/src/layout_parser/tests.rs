use super::*;

fn b(text: &str, x: i32, y: i32, w: i32, h: i32) -> OcrBox {
    OcrBox::new(text, Rect::new(x, y, x + w, y + h), 0.96)
}

fn im(boxes: &[OcrBox]) -> ChatContext {
    parse_layout("微信", "微信", 1000, 800, boxes)
}

#[test]
fn ignore_header_artifacts_before_ranking_without_filtering_chat_content() {
    let mut boxes = vec![
        b("e-", 52, 12, 41, 36),
        b("19:02", 467, 50, 66, 20),
        b("e-", 68, 158, 27, 20),
    ];
    let ctx = im(&boxes);
    assert_eq!(ctx.contact_name, None);
    assert_eq!(ctx.messages[0].text, "e-");

    // Taller toolbar glyphs must not win over the actual conversation title.
    boxes.push(b("小陈", 172, 24, 50, 22));
    assert_eq!(im(&boxes).contact_name.as_deref(), Some("小陈"));
}

#[test]
fn reject_stray_separators_but_allow_short_names_and_internal_dashes() {
    for noise in ["E —", "-x", "o|", "e－", "WeChat", "微信", "···"] {
        assert_eq!(im(&[b(noise, 26, 12, 60, 20)]).contact_name, None, "{noise}");
    }
    for name in ["陈", "A", "7", "E-7", "小E", "C++", "小李-设计组"] {
        let ctx = im(&[b(name, 26, 12, 70, 24)]);
        assert_eq!(ctx.contact_name.as_deref(), Some(name));
    }
}

#[test]
fn sidebar_timestamps_and_previews_do_not_enter_the_conversation_or_draft() {
    let mut boxes = vec![
        b("搜索", 40, 36, 60, 28),
        b("张三", 55, 132, 53, 20),
        b("14:20", 204, 133, 50, 16),
        b("李总", 50, 219, 55, 20),
        b("昨天", 220, 220, 35, 17),
        b("私密摘要", 45, 652, 130, 20),
        b("王总（科技-甲方）", 288, 38, 228, 24),
        b("昨天 19:05", 575, 120, 110, 16),
        b("演示稿准备好了吗？", 325, 172, 230, 20),
        b("还有两页", 840, 223, 93, 20),
        b("明天上午", 300, 656, 90, 21),
    ];
    boxes.reverse();
    let ctx = im(&boxes);
    assert_eq!(ctx.kind, ConversationKind::InstantMessage);
    assert!((255..=288).contains(&ctx.x_main_left));
    assert_eq!(ctx.x_main_right, 1000);
    assert_eq!(ctx.contact_name.as_deref(), Some("王总（科技-甲方）"));
    assert_eq!(ctx.messages.len(), 3);
    assert_eq!(ctx.messages[0].sender, SenderRole::Time);
    assert_eq!(ctx.messages[1].sender, SenderRole::Other);
    assert_eq!(ctx.messages[2].sender, SenderRole::Me);
    assert_eq!(ctx.input_anchor, ScreenPoint { x: ctx.x_main_left + 24, y: 636 });
}

#[test]
fn column_evidence_works_with_a_centered_or_missing_title() {
    let mut boxes = vec![
        b("王工", 30, 130, 45, 18), b("昨天", 225, 131, 35, 15),
        b("同事", 30, 230, 46, 18), b("11:20", 213, 231, 46, 15),
        b("下午好", 325, 120, 80, 20), b("请确认", 890, 210, 75, 20),
    ];
    for _ in 0..2 {
        let ctx = im(&boxes);
        assert!((260..=310).contains(&ctx.x_main_left));
        assert_eq!(ctx.messages.len(), 2);
        assert_eq!(ctx.input_anchor, ScreenPoint { x: ctx.x_main_left + 24, y: 636 });
        boxes.push(b("张工", 602, 30, 70, 26));
    }
}

#[test]
fn detached_window_keeps_short_left_messages_and_ignores_send_button() {
    let ctx = im(
        &[
            b("林工", 463, 30, 74, 26),
            b("9:05", 475, 140, 50, 16),
            b("下午见", 52, 192, 90, 22),
            b("收到吗", 52, 252, 90, 22),
            b("行", 896, 300, 25, 20),
            b("林工撤回了一条消息", 385, 385, 230, 17),
            b("请输入消息", 24, 637, 105, 20),
            b("发送", 900, 755, 60, 18),
        ],
    );
    assert_eq!(ctx.x_main_left, 0);
    assert_eq!(ctx.messages.iter().map(|m| m.sender).collect::<Vec<_>>(), [
        SenderRole::Time, SenderRole::Other, SenderRole::Other,
        SenderRole::Me, SenderRole::System,
    ]);
    assert_eq!(ctx.input_anchor, ScreenPoint { x: 24, y: 636 });
}

#[test]
fn wechat_send_controls_do_not_become_a_draft_or_move_its_anchor() {
    for label in [
        "发送", "Send", "发 送（Ｓ）", "发送(S)", "发送丨", "｜发送",
        "按Enter发送", "按 Enter 键发送", "按Ctrl+Enter发送",
        "按 Ctrl ＋ Enter 发送", "按回车键发送", "Press Enter to send",
    ] {
        let button = b(label, 820, 747, 150, 22);
        let empty = im(std::slice::from_ref(&button));
        assert_eq!(empty.input_anchor, im(&[]).input_anchor, "{label}");

        let with_draft = im(&[b("你这", 326, 655, 40, 20), button]);
        assert_eq!(with_draft, empty, "{label}");
    }
}

#[test]
fn input_hints_are_whole_lines_and_only_filtered_in_the_editor() {
    let ctx = im(&[
        b("发送", 360, 150, 42, 20),
        b("请确认后发送", 320, 635, 125, 20),
        b("Send it today", 320, 667, 140, 20),
        b("按", 410, 748, 21, 20), b("Ctrl", 432, 748, 35, 20),
        b("+", 470, 748, 12, 20), b("Enter", 487, 748, 45, 20),
        b("发送", 540, 748, 42, 20),
    ]);
    assert_eq!(ctx.messages[0].text, "发送");
    assert_eq!(ctx.messages.len(), 1);
}

#[test]
fn only_narrow_centered_notices_are_system_events() {
    let ctx = im(
        &[
            b("老吴", 40, 30, 50, 20),
            b("14:35", 55, 101, 70, 20),
            b("14:35", 885, 161, 70, 20),
            b("下午见？", 442, 220, 112, 20),
            b("14：35", 462, 270, 72, 18),
        ],
    );
    assert_eq!(ctx.messages[0].sender, SenderRole::Other);
    assert_eq!(ctx.messages[1].sender, SenderRole::Me);
    assert_eq!(ctx.messages[2].sender, SenderRole::Other);
    assert_eq!(ctx.messages[3].sender, SenderRole::Time);
}

#[test]
fn group_nicknames_are_not_bubbles_and_do_not_bleed_into_other_speakers() {
    let ctx = im(
        &[
            b("研发群（25）", 40, 35, 150, 26),
            b("张工", 65, 140, 42, 14),
            b("请看一下附件", 70, 159, 145, 21),
            b("第二页有修改", 72, 186, 150, 22),
            b("李工", 68, 217, 42, 14),
            b("已看过", 70, 238, 80, 21),
            b("明早讨论", 830, 300, 95, 21),
            b("行吗？", 860, 327, 65, 21),
        ],
    );
    assert_eq!(ctx.messages.len(), 3);
    assert_eq!(ctx.messages[0].speaker.as_deref(), Some("张工"));
    assert_eq!(ctx.messages[0].text, "请看一下附件\n第二页有修改");
    assert_eq!(ctx.messages[0].rect, Rect::new(70, 159, 222, 208));
    assert_eq!(ctx.messages[1].speaker.as_deref(), Some("李工"));
    assert_eq!(ctx.messages[2].speaker, None);
    assert_eq!(ctx.messages[2].sender, SenderRole::Me);
    assert_eq!(ctx.messages[2].text, "明早讨论\n行吗？");
}

#[test]
fn word_level_ocr_joins_in_reading_order_and_ignores_composer() {
    let ctx = im(
        &[
            b("Rich", 34, 24, 55, 24),
            b("Li", 96, 25, 16, 23),
            b("world", 142, 150, 55, 18),
            b("Hello", 80, 152, 57, 18),
            b("后一行", 24, 697, 65, 20),
            b("这是长草稿的", 24, 666, 130, 21),
            b("第一行", 157, 666, 65, 21),
            b("发送(S)", 885, 755, 76, 20),
        ],
    );
    assert_eq!(ctx.contact_name.as_deref(), Some("Rich Li"));
    assert_eq!(ctx.messages[0].text, "Hello world");
    assert_eq!(ctx.messages.len(), 1);
    assert_eq!(ctx.input_anchor, im(&[]).input_anchor);
}

#[test]
fn invalid_boxes_are_ignored_and_edges_clipped() {
    let boxes = [
        b(" ", 900, 190, 10, 15),
        b("逆序", 27, 130, -10, 10),
        b("在窗外", 1050, 160, 65, 18),
        b("可见", -10, 320, 120, 17),
        b("部分可见", 930, 777, 155, 30),
    ];
    let ctx = im(&boxes);
    assert_eq!(ctx.messages.len(), 1);
    assert_eq!(ctx.messages[0].rect.x1, 0);
    assert_eq!(ctx.input_anchor, im(&[]).input_anchor);
    assert_eq!(parse_layout("", "", 0, 0, &boxes).input_anchor, ScreenPoint::default());
}

#[test]
fn mail_process_and_browser_detection() {
    for app in [r"C:\Office\OUTLOOK.EXE", "/usr/bin/thunderbird", "Foxmail.exe"] {
        assert!(is_email_window(app, ""));
    }
    for title in [
        "收件箱 - 企业邮箱",
        "Inbox - Gmail - Chrome",
        "Mail — 公司",
        "Outlook - Microsoft Edge",
    ] {
        assert!(is_email_window("chrome", title));
    }
    assert!(!is_email_window("微信", "Mailroom Team"));
    assert!(!is_email_window("Weixin.exe", "企业邮箱维护群"));
    assert!(!is_email_window("chrome", "会议 - Meet"));
}

#[test]
fn quoted_mail_is_chronological_and_stops_the_draft_even_above_the_im_input_cut() {
    let ctx = parse_layout(
        "Outlook.exe",
        "",
        1000,
        800,
        &[
            b("收件人：", 20, 30, 78, 18),
            b("赵经理", 172, 30, 63, 18),
            b("主题：Re: 项目", 30, 71, 192, 20),
            b("您好，", 25, 130, 60, 21),
            b("下周可以。", 25, 157, 120, 20),
            b("-----原始邮件-----", 25, 215, 230, 21),
            b("发件人：赵经理", 25, 255, 220, 20),
            b("发送时间：昨天", 25, 285, 200, 20),
            b("主题：项目", 25, 315, 120, 20),
            b("可以延期吗？", 700, 402, 186, 21),
            b("-----Original Message-----", 26, 480, 341, 20),
            b("From: Me <me@example.com>", 25, 533, 331, 20),
            b("To: 赵经理", 25, 565, 130, 20),
            b("Subject: 项目", 25, 599, 150, 20),
            b("时间暂定周三", 20, 712, 230, 20),
        ],
    );
    assert_eq!(ctx.kind, ConversationKind::Email);
    assert_eq!(ctx.subject.as_deref(), Some("Re: 项目"));
    assert_eq!(ctx.contact_name.as_deref(), Some("赵经理"));
    assert!(!ctx.messages.iter().any(|m| m.text.contains("下周可以")));
    assert_eq!(ctx.messages.len(), 2);
    assert_eq!(ctx.messages[0].sender, SenderRole::Me);
    assert_eq!(ctx.messages[0].text, "时间暂定周三");
    assert_eq!(ctx.messages[1].sender, SenderRole::Other);
    assert_eq!(ctx.messages[1].text, "可以延期吗？");
}

#[test]
fn read_only_mail_has_no_draft_even_with_a_long_footer() {
    let ctx = parse_layout(
        "firefox",
        "Mail",
        1000,
        800,
        &[
            b("From: Alice", 20, 110, 192, 19),
            b("To: Me", 20, 150, 135, 19),
            b("Subject: Demo", 20, 191, 200, 19),
            b("Thank you", 20, 230, 125, 19),
            b("Alice", 20, 716, 90, 19),
        ],
    );
    assert_eq!(ctx.contact_name.as_deref(), Some("Alice"));
    assert_eq!(ctx.messages[0].text, "Thank you\nAlice");
}

#[test]
fn detached_window_with_a_time_as_message_must_not_lose_its_left_column() {
    let ctx = im(
        &[
            b("小李", 23, 31, 58, 22),
            b("几点到？", 64, 158, 110, 20),
            b("14:35", 65, 206, 71, 20),
            b("车站见", 63, 252, 91, 20),
            b("没问题", 22, 670, 72, 19),
        ],
    );
    assert_eq!(ctx.x_main_left, 0);
    assert_eq!(ctx.messages.len(), 3);
    assert_eq!(ctx.messages[1].sender, SenderRole::Other);
}

#[test]
fn date_only_and_system_events_require_centering() {
    let ctx = im(
        &[
            b("2026年12月24日", 395, 122, 210, 16),
            b("星期四", 453, 185, 94, 16),
            b("以下为新消息", 419, 240, 160, 16),
            b("星期四", 50, 285, 94, 22),
            b("以下为新消息", 776, 360, 175, 22),
        ],
    );
    assert_eq!(ctx.messages.iter().map(|m| m.sender).collect::<Vec<_>>(), [
        SenderRole::Time, SenderRole::Time, SenderRole::System, SenderRole::Other, SenderRole::Me
    ]);
}

#[test]
fn wider_title_padding_does_not_discard_left_aligned_bubble() {
    let ctx = im(
        &[
            b("搜索", 41, 35, 60, 22),
            b("开发组", 318, 35, 96, 22),
            b("状态摘要", 51, 112, 100, 16),
            b("14:01", 201, 112, 52, 16),
            b("请问可以吗", 326, 188, 149, 20),
            b("好的", 273, 640, 62, 18),
        ],
    );
    assert!((253..=273).contains(&ctx.x_main_left));
    assert_eq!(ctx.contact_name.as_deref(), Some("开发组"));
    assert_eq!(ctx.messages.len(), 1);
}

#[test]
fn small_window_with_app_label_and_centered_title_is_full_width() {
    let ctx = im(
        &[
            b("微信", 20, 10, 55, 16),
            b("苏经理", 456, 45, 88, 24),
            b("下午方便吗", 66, 148, 160, 20),
            b("还有个事项想确认", 67, 203, 242, 20),
            b("好的", 824, 255, 70, 20),
        ],
    );
    assert_eq!(ctx.x_main_left, 0);
    assert_eq!(ctx.messages.len(), 3);
}

#[test]
fn webmail_separates_folder_list_and_column_headers_from_the_draft() {
    let ctx = parse_layout(
        "chrome",
        "Compose - Mail",
        1000,
        800,
        &[
            b("收件箱", 30, 42, 83, 20),
            b("禁止泄露的邮件摘要", 36, 161, 186, 20),
            b("另一封不相干的邮件", 36, 235, 186, 20),
            b("From", 305, 58, 62, 20),
            b("Me", 438, 58, 47, 20),
            b("To", 305, 108, 44, 20),
            b("Alice", 438, 108, 69, 20),
            b("Subject", 305, 150, 91, 20),
            b("Next steps", 438, 150, 168, 20),
            b("I can help.", 310, 225, 145, 20),
            b("-----Original Message-----", 310, 328, 334, 20),
            b("From: Alice", 310, 377, 147, 20),
            b("Any update?", 310, 500, 161, 20),
        ],
    );
    assert!(ctx.x_main_left > 222);
    assert_eq!(ctx.contact_name.as_deref(), Some("Alice"));
    assert_eq!(ctx.subject.as_deref(), Some("Next steps"));
    assert_eq!(ctx.messages.len(), 1);
    assert_eq!(ctx.messages[0].text, "Any update?");
}

#[test]
fn mail_beginning_with_quote_is_not_a_draft_even_without_a_sender_header() {
    let ctx = parse_layout(
        "Thunderbird",
        "Compose",
        900,
        800,
        &[
            b("-----原始邮件-----", 40, 122, 240, 21),
            b("收件人：本人", 40, 161, 166, 19),
            b("请留意更新", 40, 238, 148, 20),
        ],
    );
    assert_eq!(ctx.messages[0].text, "请留意更新");
}

#[test]
fn a_new_thread_with_subject_and_from_is_history_not_a_draft() {
    let ctx = parse_layout(
        "Thunderbird",
        "",
        900,
        800,
        &[
            b("Subject: Re: Project", 22, 44, 280, 20),
            b("From: A", 22, 112, 100, 18),
            b("Any news?", 22, 170, 152, 20),
            b("From: Me", 22, 260, 136, 18),
            b("I will check.", 22, 330, 176, 20),
        ],
    );
    assert_eq!(ctx.messages.len(), 2);
    assert_eq!(ctx.messages[0].sender, SenderRole::Me);
    assert_eq!(ctx.messages[1].speaker.as_deref(), Some("A"));
}
