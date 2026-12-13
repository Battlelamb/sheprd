//! A Windows named pipe has no write-side shutdown. Frame only the input
//! direction so a zero-length chunk ends stdin without closing the reader.
use std::io::{self, Read, Write};

const CHUNK: usize = 8192;

pub(super) fn send(mut input: impl Read, mut output: impl Write) -> io::Result<()> {
    let mut buf = [0; CHUNK];
    loop {
        let n = match input.read(&mut buf) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            other => other?,
        };
        output.write_all(&(n as u16).to_be_bytes())?;
        if n == 0 {
            return output.flush();
        }
        output.write_all(&buf[..n])?;
    }
}

pub(super) struct Input<R> {
    reader: R,
    remaining: usize,
    ended: bool,
}
impl<R: Read> Input<R> {
    pub(super) fn new(reader: R) -> Self {
        Self {
            reader,
            remaining: 0,
            ended: false,
        }
    }
}

impl<R: Read> Read for Input<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.ended || buf.is_empty() {
            return Ok(0);
        }
        if self.remaining == 0 {
            let mut length = [0; 2];
            self.reader.read_exact(&mut length)?;
            self.remaining = usize::from(u16::from_be_bytes(length));
            if self.remaining > CHUNK {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if self.remaining == 0 {
                self.ended = true;
                return Ok(0);
            }
        }
        let limit = self.remaining.min(buf.len());
        let read = self.reader.read(&mut buf[..limit])?;
        if read == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.remaining -= read;
        Ok(read)
    }
}

#[cfg(test)]
#[test]
#[allow(clippy::unwrap_used)]
fn input_reassembles_chunks_and_rejects_truncation_or_oversize() {
    let data = vec![7; CHUNK * 2 + 10];
    let mut wire = Vec::new();
    send(data.as_slice(), &mut wire).unwrap();
    let mut out = Vec::new();
    Input::new(wire.as_slice()).read_to_end(&mut out).unwrap();
    assert_eq!(out, data);
    for invalid in [&wire[..wire.len() - 1], &[0, 2, 1], &[255, 255]] {
        assert!(Input::new(invalid).read_to_end(&mut Vec::new()).is_err());
    }
}
