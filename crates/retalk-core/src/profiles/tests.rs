use super::*;
use crate::{
    config::AppConfig,
    privacy::PiiMasker,
    prompt::configured_prompt,
    ChatMessage, ConversationKind, Rect, RelationshipRole, ReplyMode,
    SenderRole::{self, Me, Other, System, Time},
};
use image::RgbaImage;


fn msg(sender: SenderRole, text: &str) -> ChatMessage {
    ChatMessage { sender, speaker: None, text: text.into(), rect: Rect::default() }
}

fn contact() -> Contact {
    Contact { account: "个人".into(), app: "wechat".into(), name: "王工".into() }
}

fn sample() -> Vec<ChatMessage> {
    vec![
        msg(Other, "请问服务器今天能恢复吗？"),
        msg(Me, "好嘞，稍等下"),
        msg(Other, "请问大概几点？"),
        msg(Me, "正在检查啦"),
        msg(Other, "麻烦您留意一下"),
        msg(Me, "好哒，我看看"),
        msg(Time, "12:34"),
        msg(System, "系统提示"),
        msg(Other, "[图片]"),
        msg(Me, "https://example.org"),
        msg(Other, "> 转发消息"),
    ]
}

fn learn(book: &ContactBook, key: &Contact) -> Profile {
    book.visit(key, Some(&sample())).unwrap();
    book.visit(key, Some(&[msg(Me, "完成啦"), msg(Other, "有进度吗？")])).unwrap().unwrap()
}

#[test]
fn opt_in_requires_unambiguous_direct_message_header() {
    let mut settings = ProfileSettings::default();
    assert!(!settings.enabled);
    let mut ctx = ChatContext {
        app_name: "WeChat.exe".into(),
        contact_name: Some("王工".into()),
        messages: sample(),
        ..Default::default()
    };
    let area = Some(ChatArea::mask_window(&mut RgbaImage::new(640, 480), None, "WeChat", 1.0));
    let label = |name: &str, score| OcrBox::new(name, Rect::new(20, 12, 95, 35), score);
    let labels = [label("王工", 1.0)];
    assert!(settings.identify(&ctx, area, &labels).is_none());
    settings.enabled = true;
    settings.account = " 个人 ".into();
    assert!(settings.identify(&ctx, area, &labels).unwrap() == contact());
    assert!(settings.identify(&ctx, None, &labels).is_none());
    assert!(settings.identify(&ctx, area, &[]).is_none());
    assert!(settings.identify(&ctx, area, &[label("王工", 0.84)]).is_none());
    assert!(settings.identify(&ctx, area, &[label("李工", 1.0)]).is_none());
    assert!(settings.identify(&ctx, area, &[label("王工", 1.0), label("5人", 0.8)]).is_none());
    for name in ["项目讨论群", "产品（18）", "产品(4人)", "备忘 [3]", "文件传输助手", "Group Chat", "通讯录"]
    {
        ctx.contact_name = Some(name.into());
        assert!(settings.identify(&ctx, area, &[label(name, 1.0)]).is_none(), "{name}");
    }
    ctx.contact_name = Some("王工".into());
    ctx.messages[0].speaker = Some("小吴".into());
    assert!(settings.identify(&ctx, area, &labels).is_none());
    ctx.messages = vec![msg(System, "今天")];
    assert!(settings.identify(&ctx, area, &labels).is_none());
    ctx.messages = sample();
    ctx.kind = ConversationKind::Email;
    assert!(settings.identify(&ctx, area, &labels).is_none());
    ctx.kind = ConversationKind::InstantMessage;
    ctx.app_name = "Browser".into();
    assert!(settings.identify(&ctx, area, &labels).is_none());
}

#[test]
fn wechat_header_noise_requires_a_single_strong_matching_name() {
    let settings = ProfileSettings { enabled: true, account: "个人".into() };
    let panel = ChatArea::mask_window(&mut RgbaImage::new(1650, 1174), None, "wechat", 1.5);
    let area = Some(panel);
    let mut boxes = vec![
        OcrBox::new("x", Rect::new(810, 31, 834, 52), 0.512),
        OcrBox::new("O", Rect::new(1520, 28, 1540, 48), 0.639),
        OcrBox::new("王工", Rect::new(42, 26, 130, 62), 1.0),
        OcrBox::new("明天几点开会？", Rect::new(90, 170, 300, 196), 1.0),
        OcrBox::new("上午九点", Rect::new(1350, 280, 1520, 306), 1.0),
        OcrBox::new("在哪里？", Rect::new(90, 390, 245, 416), 1.0),
        OcrBox::new("一楼见", Rect::new(1350, 500, 1480, 526), 1.0),
    ];
    let mut ctx = crate::layout_parser::parse_context("微信", "", 1650, 1174, &boxes, area);
    assert_eq!(ctx.messages.len(), 4);
    assert_eq!(ctx.contact_name.as_deref(), Some("王工"));
    assert!(settings.identify(&ctx, area, &boxes).unwrap() == contact());
    boxes.swap(0, 2);
    boxes[0].confidence = 0.95;
    assert!(settings.identify(&ctx, area, &boxes).unwrap() == contact());
    ctx.app_name = "WeCom".into();
    assert!(settings.identify(&ctx, area, &boxes).is_none());
    ctx.app_name = "WeChat.exe".into();
    boxes[0].confidence = 0.94;
    assert!(settings.identify(&ctx, area, &boxes).is_none());
    boxes[0].confidence = 1.0;
    for (text, score, reason) in [
        ("王工", 0.5, ProfileSkip::UnclearHeader),
        ("李工", 0.70, ProfileSkip::UnclearHeader),
        ("李工", 0.98, ProfileSkip::UnclearHeader),
        ("X", f32::NAN, ProfileSkip::UnclearHeader),
        ("5人", 0.1, ProfileSkip::NotPrivate),
        ("(9)", 0.3, ProfileSkip::NotPrivate),
        ("讨论群", 0.51, ProfileSkip::NotPrivate),
    ] {
        boxes[1].text = text.into();
        boxes[1].confidence = score;
        assert_eq!(settings.identify_with_reason(&ctx, area, &boxes).err(), Some(reason));
    }
}

#[test]
fn learns_each_side_over_distinct_captures_without_saving_messages() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("roles.json");
    let book = ContactBook::beside(&path);
    let key = contact();
    assert!(book.manage(Manage::List { account: key.account.clone() }).unwrap().is_empty());
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    for _ in 0..3 {
        let row = book.visit(&key, Some(&sample())).unwrap().unwrap();
        assert_eq!(row.counts, [3, 3]);
        assert!(!row.personalization().is_active());
    }
    let single = book.visit(&key, Some(&[msg(Other, "还需要帮助吗？")])).unwrap().unwrap();
    assert!(single.traits.me.is_none());
    let peer = single.traits.peer.as_ref().unwrap();
    assert!(peer.questions && peer.tone == Tone::Polite);
    book.exclude_inserted(single.id, "AI生成，未确认发送。").unwrap();
    let next = [msg(Me, "AI 生成,未确认发送"), msg(Me, "哈哈，已处理"), msg(Other, "AI 生成,未确认发送")];
    let row = book.visit(&key, Some(&next)).unwrap().unwrap();
    assert_eq!(row.counts, [4, 5]);
    let mine = row.traits.me.as_ref().unwrap();
    assert_eq!(mine.tone, Tone::Casual);
    assert!(mine.commas && !mine.questions && mine.length == Length::Short);
    let after_restart = ContactBook::beside(&path).visit(&key, None).unwrap().unwrap();
    assert_eq!(after_restart.traits, row.traits);
    let view = serde_json::to_string(&row).unwrap();
    assert!(!view.contains("句号") && !view.contains("omit_period"));
    assert!(!view.contains("secret") && !view.contains("token") && !view.contains("samples"));
    let db = path.with_file_name("reply-contacts.sqlite3");
    let bytes = std::fs::read(&db).unwrap();
    let data = String::from_utf8_lossy(&bytes);
    for private in ["正在检查", "未确认发送", "服务器", "example.org"] {
        assert!(!view.contains(private) && !data.contains(private));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(db.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }
}

#[test]
fn rolling_window_and_minimum_evidence_are_per_side() {
    let mut state = style::Observations::default();
    let key = b"unique";
    for n in 0..2 {
        state.observe(key, &[msg(Me, &format!("通知{n}。"))]);
    }
    assert!(state.traits().me.is_none());
    state.observe(key, &[msg(Me, "最后一条。")]);
    assert_eq!(state.traits().me.unwrap().length, Length::Short);
    let batch = (0..100).map(|i| msg(Me, &format!("{}第{i}条", "详细内容".repeat(10)))).collect::<Vec<_>>();
    state.observe(key, &batch[0..32]);
    state.observe(key, &batch);
    assert_eq!(state.counts(), [64, 0]);
    assert!(!state.observe(key, &batch));
    assert_eq!(state.traits().me.unwrap().length, Length::Long);
}

#[test]
fn terminal_periods_are_neither_observed_nor_used_from_legacy_profiles() {
    let observe = |ending: &str| {
        let mut state = style::Observations::default();
        for i in 0..3 {
            // 12 and 34 characters are just below the next length category.
            state.observe(
                b"key",
                &[
                    msg(Me, &format!("收到，稍后跟你确认进度{i}{ending}")),
                    msg(Other, &format!("谢谢您{}{i}{ending}", "字".repeat(30))),
                ],
            );
        }
        state
    };
    let bare = observe("");
    let marked = observe("。");
    assert_eq!(serde_json::to_value(&bare).unwrap(), serde_json::to_value(&marked).unwrap());
    let traits = bare.traits();
    let mut legacy = serde_json::to_value(&traits).unwrap();
    assert!(!legacy.to_string().contains("omit_period"));
    legacy["me"]["omit_period"] = false.into();
    legacy["peer"]["omit_period"] = true.into();
    let restored: Traits = serde_json::from_value(legacy).unwrap();
    assert_eq!(restored, traits);
    assert_eq!(restored.me.unwrap().summary(), "常用短句，常用逗号衔接");
    assert_eq!(restored.peer.unwrap().summary(), "通常一两句话，常用礼貌用语");

    for value in ["true", "false", "null"] {
        let preferences: Preferences = serde_json::from_str(&format!(r#"{{"omit_period":{value}}}"#)).unwrap();
        assert!(!serde_json::to_string(&preferences).unwrap().contains("omit_period"));
        assert!(!Personalization { preferences, ..Default::default() }.is_active());
    }
}

#[test]
fn separation_across_accounts_apps_and_names_applies_to_edits_too() {
    let dir = tempfile::tempdir().unwrap();
    let book = ContactBook::beside(&dir.path().join("roles.json"));
    let key = contact();
    let row = learn(&book, &key);
    for other in [
        Contact { account: "办公".into(), ..key.clone() },
        Contact { app: "qq".into(), ..key.clone() },
        Contact { name: "小王".into(), ..key.clone() },
    ] {
        assert!(other != key);
        assert!(book.visit(&other, None).unwrap().is_none());
        let other = book.visit(&other, Some(&sample())).unwrap().unwrap();
        assert_ne!(row.id, other.id);
        assert!(!other.personalization().is_active());
    }
    assert!(matches!(
        book.manage(Manage::Delete { account: "办公".into(), id: row.id }),
        Err(ProfileError::Missing)
    ));
    assert_eq!(book.manage(Manage::List { account: key.account.clone() }).unwrap().len(), 3);
    assert!(book
        .manage(Manage::Update {
            account: key.account.clone(),
            id: row.id,
            preferences: Preferences { text: "字".repeat(2001), ..Default::default() }
        })
        .is_err());
    let mut config = ProfileSettings::default();
    assert_eq!(config.role_app("QQ"), "QQ");
    config.account = "办公".into();
    assert_ne!(config.role_app("QQ"), "QQ");
    config.account = " \n".into();
    assert!(!config.valid_account());
}

#[test]
fn manual_overrides_off_and_reset_preserve_user_control() {
    let dir = tempfile::tempdir().unwrap();
    let book = ContactBook::beside(&dir.path().join("roles.json"));
    let key = contact();
    let id = learn(&book, &key).id;
    let preferences = Preferences { text: "  先称呼王工  ".into(), ..Default::default() };
    let update = |mode| {
        book.manage(Manage::Update {
            account: key.account.clone(),
            id,
            preferences: Preferences { mode, ..preferences.clone() },
        })
        .unwrap()
        .pop()
        .unwrap()
    };
    let manual = update(Mode::Manual).personalization();
    assert!(manual.is_active());
    assert_eq!(manual.traits, Traits::default());
    assert_eq!(manual.preferences.text, "先称呼王工");
    assert!(!update(Mode::Off).personalization().is_active());
    let after = book.visit(&key, Some(&[msg(Me, "新的消息")])).unwrap().unwrap();
    assert_eq!(after.counts, [4, 4]);
    assert!(update(Mode::Learn).personalization().traits.me.is_some());
    let reset = book.manage(Manage::Reset { account: key.account.clone(), id }).unwrap().pop().unwrap();
    assert_eq!(reset.counts, [0, 0]);
    assert_eq!(reset.preferences.text, "先称呼王工");
    assert!(book.manage(Manage::Delete { account: key.account.clone(), id }).unwrap().is_empty());
    assert!(book.visit(&key, None).unwrap().is_none());
    assert_ne!(learn(&book, &key).id, id);
}

#[test]
fn prompt_priority_masks_manual_preferences_and_leaves_email_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let book = ContactBook::beside(&dir.path().join("roles.json"));
    let mut profile = learn(&book, &contact()).personalization();
    profile.preferences.text = "称呼 <老师>，联系 demo@example.com".into();
    let config = AppConfig::default();
    let mode = ReplyMode::DirectReply { intent: None };
    for kind in [ConversationKind::InstantMessage, ConversationKind::Email] {
        let ctx = ChatContext { kind, ..Default::default() };
        let mut masker = PiiMasker::new();
        let mut prompt =
            configured_prompt(&config, &ctx, &RelationshipRole::Colleague, &mode, Some(&mut masker));
        prompt.apply_contact_style(kind, &profile, Some(&mut masker));
        assert!(!prompt.user.contains("demo@example") && !prompt.user.contains("王工"));
        if kind == ConversationKind::Email {
            assert!(!prompt.user.contains("_style>") && !prompt.system.contains("句号"));
        } else {
            assert!(prompt.user.contains("<contact_style>称呼 &lt;老师&gt;，联系 [EMAIL_1]"));
            assert!(prompt.user.contains("<my_style>常用短句") && prompt.user.contains("<peer_style>"));
            assert!(!prompt.user.contains("句号"));
            assert!(prompt.system.contains("只在整条聊天消息末尾省略句号"));
        }
    }
}

#[test]
fn aliases_are_stable_but_similar_chat_products_never_share_identity() {
    let settings = ProfileSettings { enabled: true, ..Default::default() };
    let area = Some(ChatArea::mask_window(&mut RgbaImage::new(640, 480), None, "WeChat", 1.0));
    let labels = [OcrBox::new("王工", Rect::new(20, 12, 95, 35), 1.0)];
    let product = |app: &str| {
        let chat = ChatContext {
            app_name: app.into(),
            contact_name: Some("王工".into()),
            messages: sample(),
            ..Default::default()
        };
        settings.identify(&chat, area, &labels).unwrap().app
    };
    assert_eq!(product(r"C:\App\WeChat.exe"), product("微信"));
    assert_eq!(product("com.tencent.weixin"), product("weixin"));
    assert_ne!(product("企业微信"), product("微信"));
    assert_eq!(product("linuxqq"), product("QQNT"));
    assert_ne!(product("TIM"), product("QQ"));
    assert_eq!(product("飞书"), product("bytedance-feishu"));
    assert_ne!(product("Lark"), product("飞书"));
}

#[cfg(unix)]
#[test]
fn refuses_to_open_a_symlink_in_place_of_the_private_database() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("other");
    std::fs::write(&target, b"").unwrap();
    std::os::unix::fs::symlink(&target, dir.path().join("reply-contacts.sqlite3")).unwrap();
    let book = ContactBook::beside(&dir.path().join("roles.json"));
    assert!(book.visit(&contact(), Some(&sample())).is_err());
    assert_eq!(std::fs::read(target).unwrap(), b"");
}
