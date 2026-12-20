//! GitHub items stored by an account that has since signed out.
use super::opened;
use crate::{Checkpoint, Item, ItemKey, Provider, SourceKey};

fn item(provider: Provider, host: &str) -> Item {
    Item::stand_in(ItemKey {
        source: SourceKey {
            provider,
            host: host.into(),
            repository: "owner/app".into(),
        },
        native_id: "1".into(),
    })
}

fn providers(items: &[Item]) -> Vec<Provider> {
    items.iter().map(|item| item.key.source.provider).collect()
}

/// A worker whose store holds a GitHub issue and a GitLab one.
fn stored(dir: &std::path::Path) -> (super::Service, super::Worker) {
    let (service, mut worker, _) = opened(dir);
    let store = worker.store.as_mut().unwrap();
    for item in [
        item(Provider::Github, "github.com"),
        item(Provider::Gitlab, "gitlab.com"),
    ] {
        store
            .replace_items(
                &item.key.source,
                std::slice::from_ref(&item),
                &Checkpoint::default(),
            )
            .unwrap();
    }
    worker.reload().unwrap();
    assert_eq!(worker.snapshot.items.len(), 2);
    (service, worker)
}

#[test]
fn signed_out_lists_no_github_item_and_keeps_them_stored() {
    let dir = tempfile::tempdir().unwrap();
    let (service, mut worker) = stored(dir.path());
    service.set_github_signed_out(true);
    assert!(worker.reload_if_changed());
    assert_eq!(providers(&worker.snapshot.items), [Provider::Gitlab]);
    assert_eq!(worker.store.as_ref().unwrap().items().unwrap().len(), 2);
}

#[test]
fn signing_in_again_lists_what_was_stored() {
    let dir = tempfile::tempdir().unwrap();
    let (service, mut worker) = stored(dir.path());
    service.set_github_signed_out(true);
    worker.reload_if_changed();
    service.set_github_signed_out(false);
    assert!(worker.reload_if_changed());
    assert_eq!(worker.snapshot.items.len(), 2);
}

#[test]
fn signed_out_hides_a_github_listing_that_was_shown_but_not_stored() {
    let dir = tempfile::tempdir().unwrap();
    let (service, mut worker, _) = opened(dir.path());
    let issue = item(Provider::Github, "github.com");
    worker
        .uncached
        .insert(issue.key.source.clone(), vec![issue]);
    service.set_github_signed_out(true);
    worker.reload().unwrap();
    assert!(worker.snapshot.items.is_empty());
}

#[test]
fn a_sync_hides_them_before_it_reads_any_source() {
    let dir = tempfile::tempdir().unwrap();
    let (service, mut worker) = stored(dir.path());
    service.set_github_signed_out(true);
    // The repository's own source, an Enterprise host, has no account to sync as.
    worker.sync(None);
    assert_eq!(providers(&worker.snapshot.items), [Provider::Gitlab]);
}

#[test]
fn a_snapshot_from_a_worker_that_has_not_seen_the_sign_out_comes_without_github_items() {
    let dir = tempfile::tempdir().unwrap();
    let (service, worker) = stored(dir.path());
    service.set_github_signed_out(true);
    // A worker busy with a GitHub read publishes what it listed before.
    worker.publish();
    let snapshot = service.poll().unwrap();
    assert_eq!(providers(&snapshot.items), [Provider::Gitlab]);
}
