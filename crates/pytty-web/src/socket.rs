//! The server side of a WebSocket (RFC 6455), without extensions.

use std::io::{self, Read, Write};

use base64::Engine as _;

const MAX_MESSAGE: usize = 16 << 20;

pub enum Message {
    Text(String),
    /// The other end asks for a `pong` with these bytes.
    Ping(Vec<u8>),
    Pong,
    Close,
}

/// What a frame that the server sends has.
#[derive(Clone, Copy)]
pub enum Kind {
    Text = 1,
    Binary = 2,
    Ping = 9,
    Pong = 10,
}

/// The value of `Sec-WebSocket-Accept` for the key of a request.
pub fn accept_key(key: &str) -> String {
    let mut hash = sha1_smol::Sha1::from(key);
    hash.update(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    base64::engine::general_purpose::STANDARD.encode(hash.digest().bytes())
}

/// The next message with contents for the server; binary messages have none and are left out.
pub fn read(stream: &mut impl Read) -> io::Result<Message> {
    let mut message = Vec::new();
    loop {
        let mut head = [0; 2];
        stream.read_exact(&mut head)?;
        let (last, opcode) = (head[0] & 0x80 != 0, head[0] & 0x0f);
        let len = match head[1] & 0x7f {
            126 => {
                let mut len = [0; 2];
                stream.read_exact(&mut len)?;
                usize::from(u16::from_be_bytes(len))
            }
            127 => {
                let mut len = [0; 8];
                stream.read_exact(&mut len)?;
                usize::try_from(u64::from_be_bytes(len)).unwrap_or(usize::MAX)
            }
            len => usize::from(len),
        };
        if head[1] & 0x80 == 0 || len > MAX_MESSAGE - message.len() {
            return Err(io::Error::other("a frame without a mask or too long"));
        }
        let mut mask = [0; 4];
        stream.read_exact(&mut mask)?;
        let mut data = vec![0; len];
        stream.read_exact(&mut data)?;
        for (byte, mask) in data.iter_mut().zip(mask.iter().cycle()) {
            *byte ^= mask;
        }
        match opcode {
            8 => return Ok(Message::Close),
            9 => return Ok(Message::Ping(data)),
            // Between the parts of a message it changes nothing.
            10 if message.is_empty() => return Ok(Message::Pong),
            10 => continue,
            _ => message.extend(data),
        }
        if last {
            let text = String::from_utf8(message).map_err(io::Error::other)?;
            return Ok(Message::Text(text));
        }
    }
}

pub fn write(stream: &mut impl Write, kind: Kind, data: &[u8]) -> io::Result<()> {
    let mut frame = Vec::with_capacity(data.len() + 10);
    frame.push(0x80 | kind as u8);
    match data.len() {
        len @ 0..=125 => frame.push(len as u8),
        len @ 126..=0xffff => {
            frame.push(126);
            frame.extend((len as u16).to_be_bytes());
        }
        len => {
            frame.push(127);
            frame.extend((len as u64).to_be_bytes());
        }
    }
    frame.extend(data);
    stream.write_all(&frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn masked(first: u8, text: &[u8]) -> Vec<u8> {
        let mask = [7, 8, 9, 10];
        let mut out = vec![first, 0x80 | text.len() as u8];
        out.extend(mask);
        out.extend(text.iter().zip(mask.iter().cycle()).map(|(b, m)| b ^ m));
        out
    }

    #[test]
    fn the_key_of_the_specification() {
        assert_eq!(
            accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn a_message_in_parts() {
        let parts = [masked(0x01, b"hel"), masked(0x8a, b""), masked(0x80, b"lo")].concat();
        let Ok(Message::Text(text)) = read(&mut &parts[..]) else {
            panic!("no text");
        };
        assert_eq!(text, "hello");
    }

    #[test]
    fn bad_frames_end_the_connection() {
        assert!(read(&mut &[0x81, 1, b'a'][..]).is_err(), "no mask");
        let long = [&[0x81, 0xff][..], &u64::MAX.to_be_bytes(), &[0; 4]].concat();
        assert!(read(&mut &long[..]).is_err());
    }

    #[test]
    fn lengths_of_sent_frames() {
        for (len, head) in [(5, 2), (126, 4), (70_000, 10)] {
            let mut out = Vec::new();
            write(&mut out, Kind::Binary, &vec![0; len]).unwrap();
            assert_eq!(out.len(), len + head);
        }
    }
}
