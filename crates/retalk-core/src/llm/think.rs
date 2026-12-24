/// Incrementally removes reasoning spans without buffering their contents.
/// Only a possible tag prefix (at most 7 bytes) survives between deltas.
#[derive(Default)]
pub struct ThinkFilter {
    pending: String,
    depth: usize,
}

impl ThinkFilter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, chunk: &str) -> String {
        const OPEN: &str = "<think>";
        const CLOSE: &str = "</think>";
        let mut output = String::new();
        for ch in chunk.chars() {
            if ch == '<' {
                // No tag contains a second '<'. Restart matching here.
                if self.depth == 0 {
                    output.push_str(&self.pending);
                }
                self.pending.clear();
                self.pending.push(ch);
            } else if self.pending.is_empty() {
                if self.depth == 0 {
                    output.push(ch);
                }
            } else {
                self.pending.push(ch);
                let prefix = |tag: &str| {
                    tag
                        .get(..self.pending.len())
                        .is_some_and(|p| p.eq_ignore_ascii_case(&self.pending))
                };
                if self.pending.eq_ignore_ascii_case(OPEN) {
                    self.depth += 1;
                } else if self.pending.eq_ignore_ascii_case(CLOSE) {
                    self.depth = self.depth.saturating_sub(1);
                } else if prefix(OPEN) || prefix(CLOSE) {
                    continue;
                } else if self.depth == 0 {
                    output.push_str(&self.pending);
                }
                self.pending.clear();
            }
        }
        output
    }

    /// Flush literal text such as a trailing "<". Never flush a truncated
    /// reasoning span. The filter is ready for a new response afterwards.
    pub fn finish(&mut self) -> String {
        if self.depth != 0 {
            self.pending.clear();
            self.depth = 0;
        }
        std::mem::take(&mut self.pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_pairs_of_utf8_split_points_preserve_only_the_answer() {
        let s = "前<think>绝密🕵️</think>答复<think>x</think>完";
        let boundaries = s
            .char_indices()
            .map(|(i, _)| i)
            .chain([s.len()])
            .collect::<Vec<_>>();
        for &i in &boundaries {
            for &j in boundaries.iter().filter(|&&j| j >= i) {
                let mut f = ThinkFilter::new();
                let mut answer = String::new();
                for chunk in [&s[..i], &s[i..j], &s[j..]] {
                    answer.push_str(&f.push(chunk));
                    assert!("前答复完".starts_with(&answer), "{i}, {j}: {answer}");
                }
                answer.push_str(&f.finish());
                assert_eq!(answer, "前答复完");
            }
        }
    }

    #[test]
    fn nested_mixed_case_and_arbitrary_boundaries() {
        let mut f = ThinkFilter::new();
        let text = "2 < 3 <THINK>a<Think>b</think>c</THINK>ok</think> <title> <";
        let mut answer = String::new();
        for ch in text.chars() {
            answer.push_str(&f.push(&ch.to_string()));
        }
        answer.push_str(&f.finish());
        assert_eq!(answer, "2 < 3 ok <title> <");
    }

    #[test]
    fn never_leaks_a_partial_tag_or_unclosed_reasoning() {
        let mut f = ThinkFilter::new();
        assert_eq!(f.push("回复<th"), "回复");
        assert_eq!(f.push("ink>后台内容</th"), "");
        assert_eq!(f.finish(), "");
        assert_eq!(f.push("可见<<thi"), "可见<");
        assert_eq!(f.push("nk>秘密</think>结束"), "结束");
        assert_eq!(f.finish(), "");
    }
}
