//! Reversible, request-scoped PII replacement. Keep the mapping local and
//! discard the masker after restoring the completed reply.

use regex::{Captures, Regex};
use std::{collections::HashMap, fmt::Write, net::IpAddr, sync::LazyLock};
use zeroize::Zeroizing;

static SENSITIVE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?x)
        (?P<LITERAL>\[(?:PHONE|EMAIL|ID|CARD|IP|AMOUNT|LITERAL)_[0-9]+\])
        |(?P<EMAIL>[a-zA-Z0-9_+%.-]+@[a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)*\.[a-zA-Z]{2,})
        |(?P<AMOUNT>
            (?:[¥￥$€£]|人民币|(?i:CNY|RMB|USD|EUR))\s*
                [0-9]+(?:[,，][0-9]{3})*(?:\.[0-9]+)?(?:[万亿千百]?[元块]|[万亿])?
            |[0-9]+(?:[,，][0-9]{3})*(?:\.[0-9]+)?\s*(?:[万亿千百]?[元块]|[万亿]|人民币|美元|欧元|(?i:CNY|RMB|USD|EUR))
        )
        |(?P<ID>[1-9][0-9]{5}(?:(?:18|19|20)[0-9]{2}(?:0[1-9]|1[0-2])(?:0[1-9]|[12][0-9]|3[01])[0-9]{3}[0-9Xx]
            |[0-9]{2}(?:0[1-9]|1[0-2])(?:0[1-9]|[12][0-9]|3[01])[0-9]{3})(?-u:\b))
        |(?P<CARD>[0-9]{16,19}|(?:[0-9]{4}[\x20-]){3}[0-9]{4}(?:[\x20-]?[0-9]{1,3}(?-u:\b))?)
        |(?P<PHONE>(?:\+?86[\x20-]?)?1[3-9][0-9][\x20-]?[0-9]{4}[\x20-]?[0-9]{4})
        |(?P<IP>(?:[0-9]{1,3}\.){3}[0-9]{1,3}
            |(?:
                (?-u:\b)[a-fA-F0-9]{1,4}:(?:[a-fA-F0-9]{0,4}:){1,6}
                |:::?(?:[a-fA-F0-9]{1,4}:){0,6}
            )(?:(?:[0-9]{1,3}\.){3}[0-9]{1,3}|[a-fA-F0-9]{0,4}))
    ").unwrap()
});

static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\[(PHONE|EMAIL|ID|CARD|IP|AMOUNT|LITERAL)_([1-9][0-9]*)\]").unwrap()
});

/// One instance per generation. No serialization or Debug implementation:
/// both would make it easy to leak the reverse mapping into logs.
#[derive(Default)]
pub struct PiiMasker {
    values: HashMap<&'static str, Vec<Zeroizing<String>>>,
}

impl PiiMasker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn mask(&mut self, input: &str) -> String {
        let mut result = String::with_capacity(input.len());
        let mut cursor = 0;

        // Fold full-width OCR digits, email letters and punctuation only for
        // matching. All output and reverse mappings use original byte ranges.
        let mut offsets = Vec::new();
        let mut folded = Zeroizing::new(String::new());
        let text = if input.contains(['＠', '．', '－', '＋', '　'])
            || input
                .contains(|c| matches!(c, '０'..='９' | 'Ａ'..='Ｚ' | 'ａ'..='ｚ'))
        {
            for (i, c) in input.char_indices() {
                let ch = match c {
                    '！'..='～' => char::from_u32(c as u32 - 0xfee0).unwrap(),
                    '　' => ' ',
                    _ => c,
                };
                folded.push(ch);
                offsets.resize(folded.len(), i);
            }
            offsets.push(input.len());
            folded.as_str()
        } else {
            input
        };
        let original = |i: usize| offsets.get(i).copied().unwrap_or(i);
        for caps in SENSITIVE.captures_iter(text) {
            let m = caps.get(0).unwrap();
            let kind = SENSITIVE
                .capture_names()
                .flatten()
                .find(|&name| caps.name(name).is_some())
                .expect("all sensitive patterns have a named capture");
            // Word boundaries alone fail when a number is adjacent to Chinese.
            if matches!(kind, "ID" | "CARD" | "PHONE" | "IP")
                && (text[..m.start()].ends_with(|c: char| c.is_ascii_digit())
                    || text[m.end()..].starts_with(|c: char| c.is_ascii_digit()))
            {
                continue;
            }
            // A label ending in ':' followed by a compressed IPv6 address
            // starts with three colons. The first belongs to the label.
            let prefix = usize::from(kind == "IP" && m.as_str().starts_with(":::"));
            if kind == "IP" && m.as_str()[prefix..].parse::<IpAddr>().is_err() {
                continue;
            }
            let start = original(m.start() + prefix);
            let end = original(m.end());
            result.push_str(&input[cursor..start]);
            let index = self.intern(kind, &input[start..end]);
            write!(result, "[{kind}_{index}]").unwrap();
            cursor = end;
        }
        result.push_str(&input[cursor..]);
        result
    }

    // Literal placeholders in source text receive their own token. Single-pass
    // restoration prevents collisions or recursive expansion.
    fn intern(&mut self, kind: &'static str, value: &str) -> usize {
        let bucket = self.values.entry(kind).or_default();
        if let Some(i) = bucket.iter().position(|s| s.as_str() == value) {
            return i + 1;
        }
        bucket.push(Zeroizing::new(value.to_owned()));
        bucket.len()
    }

    /// Run once on the assembled output so tokens split across SSE deltas can
    /// be restored. Unknown or malformed tokens are intentionally preserved.
    pub fn unmask(&self, input: &str) -> String {
        PLACEHOLDER
            .replace_all(
                input,
                |caps: &Captures<'_>| {
                    caps[2]
                        .parse::<usize>()
                        .ok()
                        .and_then(|n| self.values.get(&caps[1])?.get(n - 1))
                        .map_or_else(|| caps[0].to_owned(), |s| s.as_str().to_owned())
                },
            )
            .into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_adjacent_chinese_and_all_categories_reversibly() {
        let mut masker = PiiMasker::new();
        let text = "手机13800138000，邮箱a.b+test@example.co.uk，证件11010519491231002X，卡6222 0200 1234 5678，IP为192.168.1.23:443，报价￥12,345.67元。";
        let masked = masker.mask(text);
        assert_eq!(masked, "手机[PHONE_1]，邮箱[EMAIL_1]，证件[ID_1]，卡[CARD_1]，IP为[IP_1]:443，报价[AMOUNT_1]。");
        assert_eq!(masker.unmask(&masked), text);
    }

    #[test]
    fn stable_across_fields_and_safe_for_literal_tokens_and_unknown_indices() {
        let mut masker = PiiMasker::new();
        let text = "客户写了[PHONE_1]，电话13800138000或13900139000";
        let a = masker.mask(text);
        assert_eq!(a, "客户写了[LITERAL_1]，电话[PHONE_1]或[PHONE_2]");
        assert_eq!(masker.mask("13800138000回拨13800138000"), "[PHONE_1]回拨[PHONE_1]");
        assert_eq!(masker.unmask(&a), text);
        assert_eq!(masker.unmask("[PHONE_2] [ID_1] [PHONE_0] [IP_99999999999999999999999]"),
            "13900139000 [ID_1] [PHONE_0] [IP_99999999999999999999999]");
    }

    #[test]
    fn preserves_original_formatting_and_ignores_times_and_invalid_addresses() {
        let mut masker = PiiMasker::new();
        let text = "今天 10:45:20 发至 [2001:db8::1]，回拨 +86 138-0013-8000，2.5万元或 400 USD。";
        let masked = masker.mask(text);
        assert_eq!(masked, "今天 10:45:20 发至 [[IP_1]]，回拨 [PHONE_1]，[AMOUNT_1]或 [AMOUNT_2]。");
        assert_eq!(masker.unmask(&masked), text);
        let plain = "999.22.33.44 14:32 2025-02-01 12000000000";
        assert_eq!(masker.mask(plain), plain);
    }

    #[test]
    fn mappings_do_not_cross_requests() {
        let mut masker = PiiMasker::new();
        let masked = masker.mask("请寄给 user@example.org");
        assert_eq!(PiiMasker::new().unmask(&masked), masked);
    }

    #[test]
    fn full_width_ocr_text_round_trips_byte_for_byte() {
        let text = "☎️１３８００１３８０００；ｔｅｓｔ＠ｅｘａｍｐｌｅ．ｏｒｇ，金额￥１，２００．５０，周５确认。";
        let mut masker = PiiMasker::new();
        let masked = masker.mask(text);
        assert_eq!(masked, "☎️[PHONE_1]；[EMAIL_1]，金额[AMOUNT_1]，周５确认。");
        assert_eq!(masker.unmask(&masked), text);
    }

    #[test]
    fn id_like_prefix_cannot_leave_a_longer_card_unmasked() {
        let text = "卡6222021990010123456，另一张6222 0200 1234 5678 13800138000";
        let mut masker = PiiMasker::new();
        let masked = masker.mask(text);
        assert_eq!(masked, "卡[CARD_1]，另一张[CARD_2] [PHONE_1]");
        assert_eq!(masker.unmask(&masked), text);
    }

    #[test]
    fn handles_ipv6_after_a_label_and_legacy_id_cards() {
        let text = "IPv6:2001:db8:abcd::1234, 地址:::ffff:192.0.2.1，证件130503670401001";
        let mut masker = PiiMasker::new();
        let masked = masker.mask(text);
        assert_eq!(masked, "IPv6:[IP_1], 地址:[IP_2]，证件[ID_1]");
        assert_eq!(masker.unmask(&masked), text);
    }

    #[test]
    fn separated_values_are_distinct_even_when_adjacent_to_chinese_text() {
        let text = "电话+86-139-0000-1234，备用186 1234 5678，银行卡6222-0200-1234-5678-901，费用1.5万元";
        let mut masker = PiiMasker::new();
        let masked = masker.mask(text);
        assert_eq!(masked, "电话[PHONE_1]，备用[PHONE_2]，银行卡[CARD_1]，费用[AMOUNT_1]");
        assert_eq!(masker.unmask(&masked), text);
    }
}
