//! Minimal RFC 6455 server-side framing.
//!
//! The gateway only carries one kind of traffic: newline-delimited JSON in both
//! directions. That makes a hand-written codec safer than a general WebSocket
//! stack: there is no extension negotiation, no compression, and no binary
//! payload to guess about. The decoder keeps partial bytes so a read timeout
//! in the middle of a frame loses nothing.

use sha1::{Digest, Sha1};

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/// A single transcript with base64 images easily reaches several megabytes.
pub const MAX_MESSAGE: usize = 32 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Protocol(&'static str),
    TooLarge,
}

impl std::fmt::Display for Error {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Protocol(message) => formatter.write_str(message),
            Self::TooLarge => formatter.write_str("websocket message too large"),
        }
    }
}

/// `Sec-WebSocket-Accept` for a client's `Sec-WebSocket-Key`.
pub fn accept_key(client_key: &str) -> String {
    use base64::Engine as _;
    let mut hasher = Sha1::new();
    hasher.update(client_key.as_bytes());
    hasher.update(WS_GUID.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(hasher.finalize())
}

#[derive(Debug, PartialEq, Eq)]
pub enum Frame {
    Text(String),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    Close,
}

/// Incremental decoder for client-to-server frames.
///
/// Browsers always mask; an unmasked frame is a protocol error rather than a
/// hint that this is not a browser.
#[derive(Default)]
pub struct Decoder {
    buffer: Vec<u8>,
    /// `(is_text, payload)` of a message whose final flag has not arrived.
    partial: Option<(bool, Vec<u8>)>,
}

impl Decoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if self.buffer.len() + bytes.len() > MAX_MESSAGE + 1024 {
            return Err(Error::TooLarge);
        }
        self.buffer.extend_from_slice(bytes);
        Ok(())
    }

    pub fn next(&mut self) -> Result<Option<Frame>, Error> {
        let Some((frame, consumed)) = self.parse()? else {
            return Ok(None);
        };
        self.buffer.drain(..consumed);
        Ok(Some(frame))
    }

    fn parse(&mut self) -> Result<Option<(Frame, usize)>, Error> {
        let buffer = &self.buffer;
        if buffer.len() < 2 {
            return Ok(None);
        }
        let final_frame = buffer[0] & 0x80 != 0;
        let opcode = buffer[0] & 0x0f;
        let masked = buffer[1] & 0x80 != 0;
        let short_len = u64::from(buffer[1] & 0x7f);
        let mut cursor = 2usize;

        let length = match short_len {
            126 => {
                if buffer.len() < cursor + 2 {
                    return Ok(None);
                }
                let value = u16::from_be_bytes([buffer[cursor], buffer[cursor + 1]]);
                cursor += 2;
                u64::from(value)
            }
            127 => {
                if buffer.len() < cursor + 8 {
                    return Ok(None);
                }
                let mut bytes = [0u8; 8];
                bytes.copy_from_slice(&buffer[cursor..cursor + 8]);
                cursor += 8;
                u64::from_be_bytes(bytes)
            }
            other => other,
        };

        if !masked {
            return Err(Error::Protocol("client frames must be masked"));
        }
        if length > MAX_MESSAGE as u64 {
            return Err(Error::TooLarge);
        }
        if matches!(opcode, 0x8..=0xa) && (!final_frame || length > 125) {
            return Err(Error::Protocol("invalid control frame"));
        }
        if buffer.len() < cursor + 4 {
            return Ok(None);
        }
        let mut mask = [0u8; 4];
        mask.copy_from_slice(&buffer[cursor..cursor + 4]);
        cursor += 4;
        let length = usize::try_from(length).map_err(|_| Error::TooLarge)?;
        if buffer.len() < cursor + length {
            return Ok(None);
        }
        let payload: Vec<u8> = buffer[cursor..cursor + length]
            .iter()
            .enumerate()
            .map(|(index, byte)| byte ^ mask[index % 4])
            .collect();
        let consumed = cursor + length;

        match opcode {
            0x0 => {
                let Some((is_text, mut assembled)) = self.partial.take() else {
                    return Err(Error::Protocol("continuation without a message"));
                };
                if assembled.len() + payload.len() > MAX_MESSAGE {
                    return Err(Error::TooLarge);
                }
                assembled.extend_from_slice(&payload);
                if !final_frame {
                    self.partial = Some((is_text, assembled));
                    return Ok(Some((Frame::Pong(Vec::new()), consumed)));
                }
                return Ok(Some((self.message(is_text, assembled)?, consumed)));
            }
            0x1 | 0x2 => {
                if !final_frame {
                    self.partial = Some((opcode == 0x1, payload));
                    return Ok(Some((Frame::Pong(Vec::new()), consumed)));
                }
                Ok(Some((self.message(opcode == 0x1, payload)?, consumed)))
            }
            0x8 => Ok(Some((Frame::Close, consumed))),
            0x9 => Ok(Some((Frame::Ping(payload), consumed))),
            0xa => Ok(Some((Frame::Pong(payload), consumed))),
            _ => Err(Error::Protocol("unsupported opcode")),
        }
    }

    fn message(&self, is_text: bool, payload: Vec<u8>) -> Result<Frame, Error> {
        if !is_text {
            return Err(Error::Protocol("binary frames are not supported"));
        }
        String::from_utf8(payload)
            .map(Frame::Text)
            .map_err(|_| Error::Protocol("text frame is not UTF-8"))
    }
}

/// Server frames are never masked.
fn server_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(payload.len() + 10);
    frame.push(0x80 | opcode);
    match payload.len() {
        len if len < 126 => frame.push(len as u8),
        len if len <= usize::from(u16::MAX) => {
            frame.push(126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        }
        len => {
            frame.push(127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
    }
    frame.extend_from_slice(payload);
    frame
}

pub fn text_frame(text: &str) -> Vec<u8> {
    server_frame(0x1, text.as_bytes())
}

pub fn pong_frame(payload: &[u8]) -> Vec<u8> {
    server_frame(0xa, payload)
}

pub fn close_frame() -> Vec<u8> {
    server_frame(0x8, &1000u16.to_be_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client_frame(opcode: u8, final_frame: bool, payload: &[u8]) -> Vec<u8> {
        let mut frame = Vec::new();
        frame.push(if final_frame { 0x80 | opcode } else { opcode });
        match payload.len() {
            len if len < 126 => frame.push(0x80 | len as u8),
            len if len <= usize::from(u16::MAX) => {
                frame.push(0x80 | 126);
                frame.extend_from_slice(&(len as u16).to_be_bytes());
            }
            len => {
                frame.push(0x80 | 127);
                frame.extend_from_slice(&(len as u64).to_be_bytes());
            }
        }
        let mask = [0x12u8, 0x34, 0x56, 0x78];
        frame.extend_from_slice(&mask);
        frame.extend(
            payload
                .iter()
                .enumerate()
                .map(|(index, byte)| byte ^ mask[index % 4]),
        );
        frame
    }

    #[test]
    fn accept_key_matches_the_rfc_example() {
        assert_eq!(
            accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn a_masked_text_frame_round_trips() {
        let mut decoder = Decoder::new();
        decoder.push(&client_frame(0x1, true, b"hello")).unwrap();
        assert_eq!(decoder.next().unwrap(), Some(Frame::Text("hello".into())));
        assert_eq!(decoder.next().unwrap(), None);
    }

    #[test]
    fn a_frame_split_across_reads_keeps_its_bytes() {
        let encoded = client_frame(0x1, true, b"hello world");
        let mut decoder = Decoder::new();
        for byte in &encoded[..7] {
            decoder.push(&[*byte]).unwrap();
            assert_eq!(decoder.next().unwrap(), None);
        }
        decoder.push(&encoded[7..]).unwrap();
        assert_eq!(decoder.next().unwrap(), Some(Frame::Text("hello world".into())));
    }

    #[test]
    fn fragmented_messages_are_reassembled() {
        let mut decoder = Decoder::new();
        decoder.push(&client_frame(0x1, false, b"hello ")).unwrap();
        assert!(matches!(decoder.next().unwrap(), Some(Frame::Pong(_))));
        decoder.push(&client_frame(0x0, false, b"big ")).unwrap();
        assert!(matches!(decoder.next().unwrap(), Some(Frame::Pong(_))));
        decoder.push(&client_frame(0x0, true, b"world")).unwrap();
        assert_eq!(
            decoder.next().unwrap(),
            Some(Frame::Text("hello big world".into()))
        );
    }

    #[test]
    fn extended_lengths_carry_large_messages() {
        for size in [200usize, 70_000] {
            let payload = "x".repeat(size);
            let mut decoder = Decoder::new();
            decoder.push(&client_frame(0x1, true, payload.as_bytes())).unwrap();
            assert_eq!(decoder.next().unwrap(), Some(Frame::Text(payload)));
        }
    }

    #[test]
    fn control_frames_are_reported() {
        let mut decoder = Decoder::new();
        decoder.push(&client_frame(0x9, true, b"hi")).unwrap();
        assert_eq!(decoder.next().unwrap(), Some(Frame::Ping(b"hi".to_vec())));
        decoder.push(&client_frame(0x8, true, &[0x03, 0xe8])).unwrap();
        assert_eq!(decoder.next().unwrap(), Some(Frame::Close));
    }

    #[test]
    fn unmasked_and_binary_and_invalid_utf8_frames_are_refused() {
        let mut unmasked = Decoder::new();
        unmasked.push(&[0x81, 0x02, b'h', b'i']).unwrap();
        assert!(unmasked.next().is_err());

        let mut binary = Decoder::new();
        binary.push(&client_frame(0x2, true, b"hi")).unwrap();
        assert!(binary.next().is_err());

        let mut invalid = Decoder::new();
        invalid.push(&client_frame(0x1, true, &[0xff, 0xfe])).unwrap();
        assert!(invalid.next().is_err());
    }

    #[test]
    fn oversized_messages_are_refused_before_buffering() {
        let mut decoder = Decoder::new();
        assert!(matches!(
            decoder.push(&vec![0u8; MAX_MESSAGE + 2048]),
            Err(Error::TooLarge)
        ));
    }

    #[test]
    fn server_frames_are_unmasked_and_length_prefixed() {
        let small = text_frame("hi");
        assert_eq!(small[..2], [0x81, 0x02]);
        let large = text_frame(&"x".repeat(300));
        assert_eq!(large[..4], [0x81, 0x7e, 0x01, 0x2c]);
        assert_eq!(pong_frame(b"p")[0], 0x8a);
        assert_eq!(close_frame()[0], 0x88);
    }
}
