use super::*;

#[test]
fn audit_log_bounds_capacity_and_filters_by_since() {
    let mut log = AuditLog::default();
    for i in 0..(MAX_AUDIT_ENTRIES + 25) {
        log.record("claim", Some(format!("vm-{i}")), None, "ok");
    }
    let all = log.list(None, None);
    assert_eq!(all.len(), MAX_AUDIT_LIMIT as usize);
    let latest_seq = all.last().map(|entry| entry.seq).unwrap_or(0);
    assert_eq!(latest_seq, (MAX_AUDIT_ENTRIES + 25) as u64);

    let recent = log.list(Some(latest_seq - 3), Some(10));
    assert_eq!(recent.len(), 3);
    assert_eq!(recent[0].seq, latest_seq - 2);
}
