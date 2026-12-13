//! One all-intra Motion JPEG track. Keep the validated JPEGs verbatim in a
//! single chunk and append the sample tables on close. ISO/IEC 14496-14
//! uses mp4v with JPEG object type 0x6c. No external encoder or child process.
const SCALE: u32 = 60_000;
const TICK: u32 = SCALE / 60;
pub const MAX_SECONDS: u32 = 3600;
pub const HEADER_LEN: u32 = 40;

/// The mobile clients write the same layout as the desktop writer. They
/// send only a bounded table of timestamps and sizes across the FFI.
pub struct Parts {
    pub header: Vec<u8>,
    pub index: Vec<u8>,
}

/// Parts to place before and after the consecutive JPEG bytes. Each pair
/// gives a time in 1/60 seconds and the corresponding JPEG length.
pub fn parts(samples: &[(u32, u32)], end: u32, size: (u32, u32)) -> Option<Parts> {
    if samples.first()?.0 != 0
        || samples.len() > MAX_SECONDS as usize * 60
        || end > MAX_SECONDS * 60
        || samples.last()?.0 >= MAX_SECONDS * 60
        || size.0 == 0
        || size.1 == 0
        || size.0 > 8192
        || size.1 > 8192
        || samples.iter().any(|s| s.1 == 0)
        || samples.windows(2).any(|w| w[1].0 <= w[0].0)
    {
        return None;
    }
    let len = samples.iter().map(|s| u64::from(s.1)).sum::<u64>();
    let mut header = b"\0\0\0\x18ftypisom\0\0\x02\0isommp41\0\0\0\x01mdat".to_vec();
    header.extend((len + 16).to_be_bytes());
    let duration = end.max(samples.last().map_or(0, |s| s.0) + 1) * TICK;
    let mut index = Boxes::default();
    index.atom(b"moov", |b| {
        b.atom(b"mvhd", |b| {
            b.words(&[0, 0, 0, SCALE, duration, 1 << 16, 1 << 24, 0, 0]);
            b.matrix();
            b.words(&[0, 0, 0, 0, 0, 0, 2]);
        });
        b.atom(b"trak", |b| {
            b.atom(b"tkhd", |b| {
                b.words(&[7, 0, 0, 1, 0, duration, 0, 0, 0, 0]);
                b.matrix();
                b.words(&[size.0 << 16, size.1 << 16]);
            });
            b.atom(b"mdia", |b| {
                b.atom(b"mdhd", |b| {
                    b.words(&[0, 0, 0, SCALE, duration, 0x55c4_0000])
                });
                b.atom(b"hdlr", |b| {
                    b.words(&[0, 0]);
                    b.0.extend(b"vide");
                    b.words(&[0, 0, 0]);
                    b.0.extend(b"Video\0");
                });
                b.atom(b"minf", |b| {
                    b.atom(b"vmhd", |b| b.words(&[1, 0, 0]));
                    b.atom(b"dinf", |b| {
                        b.atom(b"dref", |b| {
                            b.words(&[0, 1]);
                            b.atom(b"url ", |b| b.words(&[1]));
                        })
                    });
                    b.atom(b"stbl", |b| {
                        b.description(size);
                        let count = samples.len() as u32;
                        b.atom(b"stts", |b| {
                            b.words(&[0, count]);
                            for (i, &(start, _)) in samples.iter().enumerate() {
                                let next = samples.get(i + 1).map_or(duration, |s| s.0 * TICK);
                                b.words(&[1, next - start * TICK]);
                            }
                        });
                        b.atom(b"stsc", |b| b.words(&[0, 1, 1, count, 1]));
                        b.atom(b"stsz", |b| {
                            b.words(&[0, 0, count]);
                            for &(_, len) in samples {
                                b.words(&[len]);
                            }
                        });
                        b.atom(b"stco", |b| b.words(&[0, 1, HEADER_LEN]));
                    });
                });
            });
        });
    });
    Some(Parts {
        header,
        index: index.0,
    })
}

#[derive(Default)]
struct Boxes(Vec<u8>);

impl Boxes {
    fn atom(&mut self, kind: &[u8; 4], write: impl FnOnce(&mut Self)) {
        let start = self.0.len();
        self.words(&[0]);
        self.0.extend(kind);
        write(self);
        let len = (self.0.len() - start) as u32;
        self.0[start..start + 4].copy_from_slice(&len.to_be_bytes());
    }

    fn words(&mut self, values: &[u32]) {
        for value in values {
            self.0.extend(value.to_be_bytes());
        }
    }

    fn matrix(&mut self) {
        self.words(&[1 << 16, 0, 0, 0, 1 << 16, 0, 0, 0, 1 << 30]);
    }

    fn description(&mut self, (w, h): (u32, u32)) {
        self.atom(b"stsd", |b| {
            b.words(&[0, 1]);
            b.atom(b"mp4v", |b| {
                b.words(&[0, 1, 0, 0, 0, 0, w << 16 | h, 72 << 16, 72 << 16, 0]);
                b.0.extend(1u16.to_be_bytes());
                b.0.extend([0; 32]);
                b.words(&[0x0018_ffff]);
                b.atom(b"esds", |b| {
                    b.words(&[0]);
                    // ES descriptor, visual decoder config, SL config (MP4).
                    b.0.extend([3, 21, 0, 1, 0, 4, 13, 0x6c, 0x11, 0x40, 0, 0]);
                    b.words(&[0, 0]);
                    b.0.extend([6, 1, 2]);
                });
            });
        });
    }
}

#[cfg(test)]
mod tests;
