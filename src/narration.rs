//! Public Claude narration arrives as `thinking` blocks whose signature marks
//! them as narration. The TUI shows them as assistant text
//! (`core/assistant-narration.ts` in the pi fork); so do we.

use base64::Engine;
use serde_json::Value;

/// The public prose of an assistant content block: `text` blocks and
/// narration-signed `thinking` blocks.
pub fn assistant_block_text(block: &Value) -> Option<&str> {
    match block["type"].as_str()? {
        "text" => block["text"].as_str(),
        "thinking" if is_narration_signature(block["thinkingSignature"].as_str()?) => {
            block["thinking"].as_str()
        }
        _ => None,
    }
}

/// Envelope field 2 → header field 1 → kind field 8 equals "narration".
pub fn is_narration_signature(signature: &str) -> bool {
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(signature) else {
        return false;
    };
    protobuf_field(&bytes, 2)
        .and_then(|envelope| protobuf_field(envelope, 1))
        .and_then(|header| protobuf_field(header, 8))
        .is_some_and(|kind| kind == b"narration")
}

fn read_varint(bytes: &[u8], offset: &mut usize) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..35).step_by(7) {
        let byte = *bytes.get(*offset)?;
        *offset += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some(value);
        }
    }
    None
}

/// The bytes of the first length-delimited field `field`, if any.
fn protobuf_field(bytes: &[u8], field: u64) -> Option<&[u8]> {
    let mut offset = 0;
    while offset < bytes.len() {
        let key = read_varint(bytes, &mut offset)?;
        match key & 7 {
            0 => {
                read_varint(bytes, &mut offset)?;
            }
            1 => offset += 8,
            5 => offset += 4,
            2 => {
                let length = usize::try_from(read_varint(bytes, &mut offset)?).ok()?;
                let end = offset
                    .checked_add(length)
                    .filter(|end| *end <= bytes.len())?;
                if key >> 3 == field {
                    return Some(&bytes[offset..end]);
                }
                offset = end;
            }
            _ => return None,
        }
    }
    None
}

#[cfg(test)]
/// A signature shaped like Claude's: varint field 1, then envelope field 2
/// → header field 1 → kind field 8, followed by trailing signature bytes.
pub fn test_signature(kind: &str) -> String {
    let mut header = vec![0x42, kind.len() as u8];
    header.extend_from_slice(kind.as_bytes());
    let mut envelope = vec![0x0a, header.len() as u8];
    envelope.extend(header);
    let mut bytes = vec![0x08, 0x04, 0x12, envelope.len() as u8];
    bytes.extend(envelope);
    bytes.extend([0x12, 0x03, 0xfe, 0x0d, 0x31]);
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn narration_signature_is_public_text_and_thinking_is_not() {
        let narration = json!({"type": "thinking", "thinking": "Both bugs are fixed.", "thinkingSignature": test_signature("narration")});
        let thinking = json!({"type": "thinking", "thinking": "Let me check.", "thinkingSignature": test_signature("thinking")});
        let unsigned = json!({"type": "thinking", "thinking": "Hmm."});
        let text = json!({"type": "text", "text": "Done."});
        assert_eq!(
            assistant_block_text(&narration),
            Some("Both bugs are fixed.")
        );
        assert_eq!(assistant_block_text(&thinking), None);
        assert_eq!(assistant_block_text(&unsigned), None);
        assert_eq!(assistant_block_text(&text), Some("Done."));
        assert!(!is_narration_signature("not base64 at all!"));
    }
}
