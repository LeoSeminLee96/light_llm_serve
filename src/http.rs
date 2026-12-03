use crate::config::invalid;
use serde_json::json;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

pub const MAX_RESPONSE: usize = 4 * 1024 * 1024;
const MAX_HEADERS: usize = 8192;

pub struct Wire {
    stream: TcpStream,
    deadline: Instant,
}

impl Wire {
    pub fn new(stream: TcpStream, duration: Duration) -> io::Result<Self> {
        stream.set_nodelay(true)?;
        Ok(Self {
            stream,
            deadline: Instant::now() + duration,
        })
    }

    pub fn deadline(&mut self, duration: Duration) {
        self.deadline = Instant::now() + duration;
    }

    fn remaining(&self) -> io::Result<Duration> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|duration| !duration.is_zero())
            .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "HTTP deadline elapsed"))
    }
}

impl Read for Wire {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.stream.set_read_timeout(Some(self.remaining()?))?;
        self.stream.read(buf)
    }
}

impl Write for Wire {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stream
            .set_write_timeout(Some(self.remaining()?.min(Duration::from_secs(5))))?;
        self.stream.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

pub struct Head {
    pub first: String,
    fields: Vec<(String, String)>,
}

impl Head {
    pub fn field(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    pub fn length(&self) -> io::Result<Option<usize>> {
        let Some(value) = self.field("content-length") else {
            return Ok(None);
        };
        if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid("invalid Content-Length"));
        }
        value
            .parse()
            .map(Some)
            .map_err(|_| invalid("invalid Content-Length"))
    }

    pub fn status(&self) -> io::Result<u16> {
        let (protocol, rest) = self
            .first
            .split_once(' ')
            .ok_or_else(|| invalid("invalid response"))?;
        let code = rest.split(' ').next().unwrap_or_default();
        if protocol != "HTTP/1.1" || code.len() != 3 {
            return Err(invalid("invalid response"));
        }
        code.parse().map_err(|_| invalid("invalid status"))
    }
}

fn line(reader: &mut impl BufRead, buf: &mut Vec<u8>, limit: usize) -> io::Result<()> {
    buf.clear();
    loop {
        let data = reader.fill_buf()?;
        if data.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "incomplete HTTP line",
            ));
        }
        let end = data.iter().position(|&c| c == b'\n');
        let size = end.map_or(data.len(), |pos| pos + 1);
        if size > limit.saturating_sub(buf.len()) {
            return Err(invalid("HTTP line exceeds limit"));
        }
        buf.extend_from_slice(&data[..size]);
        reader.consume(size);
        if end.is_some() {
            break;
        }
    }
    if !buf.ends_with(b"\r\n") {
        return Err(invalid("expected HTTP CRLF"));
    }
    buf.truncate(buf.len() - 2);
    Ok(())
}

pub fn head(reader: &mut impl BufRead) -> io::Result<Head> {
    let mut buf = Vec::new();
    line(reader, &mut buf, MAX_HEADERS)?;
    if buf.is_empty() || !buf.iter().all(|&b| b == b' ' || b.is_ascii_graphic()) {
        return Err(invalid("invalid HTTP start line"));
    }
    let first = String::from_utf8_lossy(&buf).into_owned();
    let mut remaining = MAX_HEADERS - buf.len() - 2;
    let mut fields: Vec<(String, String)> = Vec::new();
    loop {
        line(reader, &mut buf, remaining)?;
        remaining -= buf.len() + 2;
        if buf.is_empty() {
            return Ok(Head { first, fields });
        }
        let text = std::str::from_utf8(&buf).map_err(|_| invalid("invalid HTTP header"))?;
        let (name, value) = text
            .split_once(':')
            .ok_or_else(|| invalid("invalid HTTP header"))?;
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^`_|~".contains(&b))
            || !value
                .bytes()
                .all(|b| b == b' ' || b == b'\t' || b.is_ascii_graphic())
            || fields.len() == 48
        {
            return Err(invalid("invalid HTTP header"));
        }
        let name = name.to_ascii_lowercase();
        if fields.iter().any(|(known, _)| *known == name) {
            return Err(invalid("duplicate HTTP header"));
        }
        fields.push((name, value.trim_matches([' ', '\t']).into()));
    }
}

pub fn upstream(
    port: u16,
    token: &str,
    path: &str,
    body: Option<&[u8]>,
    time: Duration,
) -> io::Result<(BufReader<Wire>, Head)> {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let socket = TcpStream::connect_timeout(&addr, time.min(Duration::from_millis(250)))?;
    let mut wire = Wire::new(socket, time)?;
    write!(
        wire,
        "{} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n",
        if body.is_some() { "POST" } else { "GET" }
    )?;
    if !token.is_empty() {
        write!(wire, "Authorization: Bearer {token}\r\n")?;
    }
    if let Some(body) = body {
        write!(
            wire,
            "Content-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            body.len()
        )?;
        wire.write_all(body)?;
    } else {
        wire.write_all(b"\r\n")?;
    }
    let mut reader = BufReader::new(wire);
    let head = head(&mut reader)?;
    Ok((reader, head))
}

pub fn respond(wire: &mut impl Write, code: u16, body: &[u8]) -> io::Result<()> {
    let reason = match code {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        417 => "Expectation Failed",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Error",
    };
    write!(
        wire,
        "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n",
        body.len()
    )?;
    wire.write_all(body)
}

pub fn error(wire: &mut impl Write, code: u16, message: &'static str) -> io::Result<()> {
    let kind = match code {
        401 => "authentication_error",
        429 => "rate_limit_error",
        500..=599 => "server_error",
        _ => "invalid_request_error",
    };
    respond(
        wire,
        code,
        &serde_json::to_vec(&json!({"error":{"message":message,"type":kind}}))?,
    )
}

pub fn framing(head: &Head) -> io::Result<Frame> {
    match (head.field("transfer-encoding"), head.length()?) {
        (Some("chunked"), None) => Ok(Frame::Chunked),
        (None, Some(len)) if len <= MAX_RESPONSE => Ok(Frame::Length(len)),
        _ => Err(invalid("unsupported response framing")),
    }
}

pub enum Frame {
    Chunked,
    Length(usize),
}

impl Frame {
    pub fn copy(self, reader: &mut impl BufRead, output: &mut impl Write) -> io::Result<()> {
        let mut buf = [0; 8192];
        let mut scratch = Vec::new();
        let mut budget = MAX_RESPONSE;
        match self {
            Self::Length(len) => copy_exact(reader, output, &mut buf, len),
            Self::Chunked => loop {
                line(reader, &mut scratch, 32)?;
                let hex = std::str::from_utf8(&scratch).map_err(|_| invalid("invalid chunk"))?;
                if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(invalid("invalid chunk size"));
                }
                let len =
                    usize::from_str_radix(hex, 16).map_err(|_| invalid("invalid chunk size"))?;
                budget = budget
                    .checked_sub(len)
                    .ok_or_else(|| invalid("response too large"))?;
                if len == 0 {
                    line(reader, &mut scratch, 2)?;
                    return Ok(());
                }
                copy_exact(reader, output, &mut buf, len)?;
                line(reader, &mut scratch, 2)?;
            },
        }
    }
}

fn copy_exact(
    reader: &mut impl Read,
    output: &mut impl Write,
    buf: &mut [u8],
    mut len: usize,
) -> io::Result<()> {
    while len != 0 {
        let size = len.min(buf.len());
        let count = reader.read(&mut buf[..size])?;
        if count == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated response",
            ));
        }
        output.write_all(&buf[..count])?;
        len -= count;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_ambiguous_framing_and_oversized_headers() {
        let mut duplicate =
            &b"POST / HTTP/1.1\r\nContent-Length: 1\r\ncontent-length: 2\r\n\r\n"[..];
        assert!(head(&mut duplicate).is_err());
        let mut ambiguous =
            &b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n"[..];
        assert!(framing(&head(&mut ambiguous).unwrap()).is_err());
        assert!(head(&mut &[b'x'; MAX_HEADERS + 1][..]).is_err());
    }

    #[test]
    fn decodes_chunks_and_detects_truncation() {
        let mut body = Vec::new();
        let mut valid = &b"3\r\none\r\n3\r\ntwo\r\n0\r\n\r\n"[..];
        Frame::Chunked.copy(&mut valid, &mut body).unwrap();
        assert_eq!(&body, b"onetwo");
        let mut truncated = &b"11\r\nboom"[..];
        assert!(
            Frame::Chunked
                .copy(&mut truncated, &mut Vec::new())
                .is_err()
        );
    }
}
