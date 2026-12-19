//! Settings > Vault: its place in the sidebar and search, and the page's
//! lock, unlock window, entry list, and Add form against a vault whose
//! keys live in memory.
use super::remote_control::{click, draw};
use super::*;
use crate::vault::DesktopVault;
use gpui::{px, size};

#[test]
fn vault_is_a_pane_beside_remote_and_fleet() {
    assert_eq!(Section::Vault.pane(), Pane::Vault);
    assert!(Section::Vault.is_pane_root());
    assert_eq!(Pane::Vault.cluster(), Pane::Fleet.cluster());
    assert_eq!(Section::Vault.name(), "vault");
    let fleet = Pane::ALL.iter().position(|pane| *pane == Pane::Fleet);
    let vault = Pane::ALL.iter().position(|pane| *pane == Pane::Vault);
    assert_eq!(vault, fleet.map(|index| index + 1));
}

#[test]
fn search_finds_the_vault_by_vault_and_secrets() {
    for query in ["Vault", "secrets", "unlock"] {
        assert!(
            catalog::search(query)
                .iter()
                .any(|&i| catalog::CATALOG[i].section == Section::Vault),
            "{query}"
        );
    }
}

fn page(
    cx: &mut TestAppContext,
) -> (
    Entity<SettingsWindow>,
    &mut VisualTestContext,
    tempfile::TempDir,
) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = cx.add_window_view(skill_fixture);
    let vault = dir.path().join("vault");
    cx.update(|_, cx| DesktopVault::install_for_tests(vault, cx));
    view.update_in(cx, |view, window, cx| {
        view.select_section(Section::Vault, window, cx)
    });
    cx.simulate_resize(size(px(960.), px(2400.)));
    cx.run_until_parked();
    draw(cx);
    (view, cx, dir)
}

#[gpui::test]
fn the_page_unlocks_for_ten_minutes_and_locks_now(cx: &mut TestAppContext) {
    let (_view, cx, _dir) = page(cx);
    for selector in [
        "vault-status",
        "vault-entries",
        "vault-sync",
        "vault-methods",
    ] {
        assert!(cx.debug_bounds(selector).is_some(), "{selector}");
    }
    assert!(cx.debug_bounds("vault-lock-now").is_none());
    click(cx, "vault-unlock-window");
    assert!(cx.debug_bounds("vault-lock-now").is_some());
    assert!(cx.update(|_, cx| {
        DesktopVault::get(cx)
            .unwrap()
            .is_unlocked(std::time::Instant::now())
    }));
    click(cx, "vault-lock-now");
    assert!(cx.debug_bounds("vault-lock-now").is_none());
    assert!(cx.debug_bounds("vault-unlock-window").is_some());
}

#[gpui::test]
fn the_add_form_saves_an_entry_into_the_list(cx: &mut TestAppContext) {
    let (view, cx, _dir) = page(cx);
    click(cx, "vault-add");
    assert!(cx.debug_bounds("vault-form-name").is_some());
    view.update(cx, |view, cx| {
        let form = view.vault_form_inputs_for_tests().unwrap();
        form.0
            .update(cx, |input, cx| input.set_text_quiet("bad name", cx));
    });
    click(cx, "vault-form-save");
    assert!(
        cx.debug_bounds("vault-form-name").is_some(),
        "an invalid name keeps the form"
    );
    view.update(cx, |view, cx| {
        let (name, value) = view.vault_form_inputs_for_tests().unwrap();
        name.update(cx, |input, cx| input.set_text_quiet("STRIPE_KEY", cx));
        value.update(cx, |input, cx| input.set_text_quiet("sk_test_1", cx));
    });
    click(cx, "vault-form-save");
    assert!(cx.debug_bounds("vault-form-name").is_none());
    assert!(cx.debug_bounds("vault-entry-0").is_some());
    assert!(cx.debug_bounds("vault-entry-0-sync").is_some());
    assert!(cx.debug_bounds("vault-entry-0-origin").is_some());
    assert_eq!(
        cx.update(|_, cx| DesktopVault::matching(cx, "STRIPE_KEY", None)),
        Some("STRIPE_KEY".to_owned())
    );
    // Adding another secret under the same name never overwrites it.
    click(cx, "vault-add");
    view.update(cx, |view, cx| {
        let (name, value) = view.vault_form_inputs_for_tests().unwrap();
        name.update(cx, |input, cx| input.set_text_quiet("STRIPE_KEY", cx));
        value.update(cx, |input, cx| input.set_text_quiet("clobbered", cx));
    });
    click(cx, "vault-form-save");
    assert!(
        cx.debug_bounds("vault-form-name").is_some(),
        "a taken name keeps the form"
    );
    click(cx, "vault-form-cancel");
    // Reveal shows the value, and Hide takes it away.
    click(cx, "vault-entry-0-reveal");
    assert!(cx.debug_bounds("vault-entry-0-value").is_some());
    click(cx, "vault-entry-0-hide");
    assert!(cx.debug_bounds("vault-entry-0-value").is_none());
    // Delete asks first.
    click(cx, "vault-entry-0-delete");
    click(cx, "vault-entry-0-confirm");
    assert!(cx.debug_bounds("vault-entry-0").is_none());
}

#[gpui::test]
fn without_confirmed_presence_the_page_stays_locked(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = cx.add_window_view(skill_fixture);
    cx.update(|_, cx| {
        let backend = crate::vault::backend_for_tests(
            dir.path().join("vault"),
            crate::vault::TestPresence::denied(),
        );
        DesktopVault::install_with(backend, cx);
    });
    view.update_in(cx, |view, window, cx| {
        view.select_section(Section::Vault, window, cx)
    });
    cx.simulate_resize(size(px(960.), px(2400.)));
    cx.run_until_parked();
    draw(cx);
    click(cx, "vault-unlock-window");
    let (unlocked, error) = cx.update(|_, cx| {
        let vault = DesktopVault::get(cx).unwrap();
        (
            vault.is_unlocked(std::time::Instant::now()),
            vault.error().map(str::to_owned),
        )
    });
    assert!(!unlocked);
    assert!(error.is_some_and(|error| error.contains("hardware key")));
    assert!(cx.debug_bounds("vault-lock-now").is_none());
}

/// A fleet of this desktop and one phone, behind a daemon that holds
/// nothing.
struct OnePhone;

struct EmptyDaemon;

type Answer<T> = std::result::Result<T, crate::vault::VaultError>;

impl crate::vault::SyncTransport for EmptyDaemon {
    fn push(
        &self,
        push: &sheprd_remote_control::control::vault::sync::SyncPush,
    ) -> Answer<sheprd_remote_control::control::vault::sync::SyncPushReply> {
        Ok(sheprd_remote_control::control::vault::sync::SyncPushReply {
            accepted: push.envelopes.len(),
            ..Default::default()
        })
    }
    fn pull(
        &self,
        _: &sheprd_remote_control::control::vault::sync::SyncPullQuery,
    ) -> Answer<sheprd_remote_control::control::vault::sync::SyncPullReply> {
        Ok(Default::default())
    }
    fn ack(
        &self,
        _: &sheprd_remote_control::control::vault::sync::SyncAck,
    ) -> Answer<sheprd_remote_control::control::vault::sync::SyncAckReply> {
        Ok(Default::default())
    }
}

impl crate::vault::SyncSource for OnePhone {
    fn context(&self) -> Answer<Option<crate::vault::SyncContext>> {
        use sheprd_credentials::vault::{Member, Role, XWingSecretKey};
        static PHONE: std::sync::OnceLock<XWingSecretKey> = std::sync::OnceLock::new();
        let phone = PHONE.get_or_init(|| XWingSecretKey::generate().unwrap());
        Ok(Some(crate::vault::SyncContext {
            me: Member {
                id: "a".repeat(64),
                role: Role::Desktop,
            },
            peers: vec![crate::vault::Peer {
                member: Member {
                    id: "b".repeat(64),
                    role: Role::Phone,
                },
                public: phone.public(),
            }],
            transport: Arc::new(EmptyDaemon),
        }))
    }
}

#[gpui::test]
fn sync_now_reports_its_status_and_a_phone_enrolls_to_unlock(cx: &mut TestAppContext) {
    let (_view, cx, _dir) = page(cx);
    // No fleet source: Sync now explains rather than doing nothing.
    assert!(cx.debug_bounds("vault-sync-now").is_some());
    assert!(cx.debug_bounds("vault-hardware-check").is_some());
    click(cx, "vault-sync-now");
    assert!(cx.update(|_, cx| DesktopVault::get(cx).unwrap().error().is_some()));

    cx.update(|_, cx| {
        DesktopVault::set_sync_source(cx, Some(Arc::new(OnePhone)));
    });
    cx.run_until_parked();
    draw(cx);
    assert!(cx.debug_bounds("vault-enroll-phone-0").is_some());
    click(cx, "vault-unlock-window");
    click(cx, "vault-sync-now");
    let status = cx.update(|_, cx| {
        DesktopVault::get(cx)
            .unwrap()
            .sync_ui()
            .status()
            .cloned()
            .unwrap()
    });
    assert_eq!(status.peers, 1);
    assert_eq!(status.last.map(|last| last.ok), Some(true));

    // Enrolling the phone lists it as a method with its own Remove.
    click(cx, "vault-enroll-phone-0-go");
    assert!(cx.debug_bounds("vault-enroll-phone-0").is_none());
    assert!(cx.debug_bounds("vault-method-1").is_some());
    click(cx, "vault-method-1-remove");
    assert!(cx.debug_bounds("vault-method-1").is_none());
    assert!(cx.debug_bounds("vault-enroll-phone-0").is_some());
}

#[gpui::test]
fn editing_an_entry_without_changing_scope_preserves_explicit_computers(cx: &mut TestAppContext) {
    let (_view, cx, _dir) = page(cx);
    let custom_scope = sheprd_credentials::vault::Scope {
        any_computer: false,
        computers: vec!["mac-a".to_owned(), "linux-b".to_owned()],
        repositories: Vec::new(),
    };
    click(cx, "vault-unlock-window");
    cx.update(|_, cx| {
        assert!(DesktopVault::save(
            cx,
            sheprd_credentials::vault::NewEntry {
                name: "SHARED_KEY".to_owned(),
                label: "Original".to_owned(),
                scope: custom_scope.clone(),
                ..Default::default()
            },
            Some(secrecy::SecretString::from("secret-value".to_owned())),
            None,
            |_| {},
        ));
    });
    cx.run_until_parked();
    draw(cx);

    click(cx, "vault-entry-0-edit");
    click(cx, "vault-form-save");
    cx.run_until_parked();

    let saved = cx.update(|_, cx| {
        DesktopVault::get(cx)
            .unwrap()
            .snapshot()
            .unwrap()
            .entries
            .iter()
            .find(|entry| entry.name == "SHARED_KEY")
            .cloned()
            .unwrap()
    });
    assert_eq!(saved.scope, custom_scope);
}
