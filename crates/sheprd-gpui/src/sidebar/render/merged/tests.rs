use super::plan::project_subgroups;
use crate::window::backend_label::WorkspaceBackend;
use sheprd_backend::TerminalBackend;

#[test]
fn subgroups_partition_by_host_and_backend_when_needed() {
    let h1 = WorkspaceBackend::Single(TerminalBackend::Herdr);
    let h2 = WorkspaceBackend::Single(TerminalBackend::Core);
    let items = [
        (0usize, "local", "Local", h1),
        (0, "local", "Local", h2),
        (0, "local", "Local", h1),
        (1, "ssh:herdr-2", "herdr-2", h1),
    ];

    // Multi-host + multi-backend groups by (host, backend) in first-seen order.
    let groups = project_subgroups(&[0, 1, 2, 3], true, true, |i| {
        let (pos, id, label, backend) = items[i];
        (pos, id.to_owned(), label.to_owned(), backend)
    });
    assert_eq!(groups.len(), 3);
    assert_eq!(groups[0].id, "local:herdr");
    assert_eq!(groups[0].label, "Local · H1");
    assert_eq!(groups[0].indices, vec![0, 2]);
    assert_eq!(groups[1].id, "local:herdr-core");
    assert_eq!(groups[1].label, "Local · H2");
    assert_eq!(groups[1].indices, vec![1]);
    assert_eq!(groups[2].id, "ssh:herdr-2:herdr");
    assert_eq!(groups[2].label, "herdr-2 · H1");
    assert_eq!(groups[2].indices, vec![3]);

    // Multi-host + single backend groups by host alone.
    let by_host = project_subgroups(&[0, 2, 3], true, false, |i| {
        let (pos, id, label, backend) = items[i];
        (pos, id.to_owned(), label.to_owned(), backend)
    });
    assert_eq!(by_host.len(), 2);
    assert_eq!(by_host[0].id, "local");
    assert_eq!(by_host[0].label, "Local");
    assert_eq!(by_host[0].indices, vec![0, 2]);
    assert_eq!(by_host[1].id, "ssh:herdr-2");
    assert_eq!(by_host[1].label, "herdr-2");
    assert_eq!(by_host[1].indices, vec![3]);

    // Single host + multi-backend groups by backend alone.
    let by_backend = project_subgroups(&[0, 1, 2], false, true, |i| {
        let (pos, id, label, backend) = items[i];
        (pos, id.to_owned(), label.to_owned(), backend)
    });
    assert_eq!(by_backend.len(), 2);
    assert_eq!(by_backend[0].label, "H1");
    assert_eq!(by_backend[0].indices, vec![0, 2]);
    assert_eq!(by_backend[1].label, "H2");
    assert_eq!(by_backend[1].indices, vec![1]);

    // Single host + single backend emits no sub-groups.
    let none = project_subgroups(&[0, 2], false, false, |i| {
        let (pos, id, label, backend) = items[i];
        (pos, id.to_owned(), label.to_owned(), backend)
    });
    assert!(none.is_empty());
}
