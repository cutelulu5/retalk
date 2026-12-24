//! SSE framing is independent of HTTP chunk boundaries. Decode UTF-8 only
//! after a line terminator. Bound both individual lines and multi-line events.

use super::LlmError;

const MAX_EVENT: usize = 1024 * 1024;

#[derive(Default)]
pub(super) struct Decoder {
    line: Vec<u8>,
    data: String,
    after_cr: bool,
    started: bool,
    error_event: bool,
}

impl Decoder {
    pub(super) fn byte(&mut self, b: u8) -> Result<Option<String>, LlmError> {
        if std::mem::take(&mut self.after_cr) && b == b'\n' {
            return Ok(None);
        }
        if !matches!(b, b'\r' | b'\n') {
            if self.line.len() + self.data.len() >= MAX_EVENT {
                return Err(LlmError::ResponseTooLarge);
            }
            self.line.push(b);
            return Ok(None);
        }
        self.after_cr = b == b'\r';
        let mut line = std::str::from_utf8(&self.line)
            .map_err(|_| LlmError::InvalidResponse)?;
        if !self.started {
            line = line.strip_prefix('\u{feff}').unwrap_or(line);
            self.started = true;
        }
        let mut result = None;
        if line.is_empty() {
            if self.error_event {
                return Err(LlmError::Provider);
            }
            if !self.data.is_empty() {
                // final newline inserted by the data field
                self.data.pop();
                result = Some(std::mem::take(&mut self.data));
            }
        } else {
            let (field, value) = line.split_once(':').unwrap_or((line, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match field {
                "event" => self.error_event = value == "error",
                "data" => {
                    self.data.push_str(value);
                    self.data.push('\n');
                }
                // comments, id, retry, and extension fields
                _ => {}
            }
        }
        self.line.clear();
        Ok(result)
    }

    /// Some compatible servers close immediately after [DONE], without the
    /// final blank line. The caller still checks for a completion marker.
    pub(super) fn finish(&mut self) -> Result<Option<String>, LlmError> {
        self.after_cr = false;
        if let Some(event) = self.byte(b'\n')? {
            return Ok(Some(event));
        }
        self.byte(b'\n')
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bom_crlf_comments_and_multi_line_data_survive_bytewise_feeding() {
        let mut d = Decoder::default();
        let stream = "\u{feff}:ping\r\nid: 10\r\nevent: message\r\ndata: 你\r\ndata: 好\r\n\r\ndata:下一条\r\rdata: [DONE]";
        let mut events: Vec<String> = stream
            .bytes()
            .filter_map(|b| d.byte(b).unwrap())
            .collect();
        events.extend(d.finish().unwrap());
        assert_eq!(events, ["你\n好", "下一条", "[DONE]"]);
    }

    #[test]
    fn rejects_invalid_utf8_errors_and_unbounded_frames() {
        let mut d = Decoder::default();
        d.byte(0xff).unwrap();
        assert!(matches!(d.byte(b'\n'), Err(LlmError::InvalidResponse)));
        let mut d = Decoder::default();
        for b in b"event: error\ndata: redacted\n" {
            d.byte(*b).unwrap();
        }
        assert!(matches!(d.byte(b'\n'), Err(LlmError::Provider)));
        let mut d = Decoder {
            line: vec![b'x'; MAX_EVENT],
            ..Default::default()
        };
        assert!(matches!(d.byte(b'x'), Err(LlmError::ResponseTooLarge)));
    }
}
