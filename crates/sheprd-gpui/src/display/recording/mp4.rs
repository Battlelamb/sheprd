//! One all-intra Motion JPEG track. Keep the validated JPEGs verbatim in a
//! single chunk and append the sample tables on close. ISO/IEC 14496-14
//! uses mp4v with JPEG object type 0x6c. No external encoder or child process.
use std::io::{self, Seek, SeekFrom, Write};

pub(super) use sheprd_remote_control::recording::MAX_SECONDS;
use sheprd_remote_control::recording::{HEADER_LEN, parts};

pub(super) struct Movie<W> {
    out: W,
    // At most one entry per 1/60 second for an hour (< 2 MiB).
    samples: Vec<(u32, u32)>,
}

impl<W: Write + Seek> Movie<W> {
    pub(super) fn new(mut out: W) -> io::Result<Self> {
        out.write_all(&[0; HEADER_LEN as usize])?;
        Ok(Self {
            out,
            samples: Vec::new(),
        })
    }

    pub(super) fn push(&mut self, tick: u32, jpeg: &[u8]) -> io::Result<()> {
        if self.samples.last().is_some_and(|&(prev, _)| tick <= prev) {
            return Ok(());
        }
        self.out.write_all(jpeg)?;
        self.samples.push((tick, jpeg.len() as u32));
        Ok(())
    }

    pub(super) fn finish(mut self, end: u32, size: (u32, u32)) -> io::Result<W> {
        let parts = parts(&self.samples, end, size).ok_or(io::ErrorKind::InvalidData)?;
        self.out.write_all(&parts.index)?;
        self.out.seek(SeekFrom::Start(0))?;
        self.out.write_all(&parts.header)?;
        self.out.flush()?;
        Ok(self.out)
    }
}
