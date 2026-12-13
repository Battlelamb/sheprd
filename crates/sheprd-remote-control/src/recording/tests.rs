use super::*;

#[test]
fn rejects_bad_timing_and_addresses_samples_beyond_four_gib() {
    assert!(parts(&[(0, 1), (0, 1)], 2, (1, 1)).is_none());
    assert!(parts(&[(0, 1)], u32::MAX, (1, 1)).is_none());
    let Some(movie) = parts(&[(0, u32::MAX), (1, 10)], 2, (320, 240)) else {
        panic!("valid samples")
    };
    assert_eq!(movie.header.len(), HEADER_LEN as usize);
    assert_eq!(
        &movie.header[32..],
        &(u64::from(u32::MAX) + 26).to_be_bytes()
    );
    assert_eq!(&movie.index[4..8], b"moov");
}
