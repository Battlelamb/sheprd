use super::*;
use sheprd_credentials::vault::{UnlockMethod, XWingSecretKey};

#[test]
fn a_paired_phone_returns_the_secret_that_unwraps_the_vault_key() {
    let key = VaultKey::generate().unwrap();
    let desktop = XWingSecretKey::generate().unwrap();
    let phone = XWingSecretKey::generate().unwrap();
    let (desktop_id, phone_id) = ("a".repeat(64), "b".repeat(64));
    let mut wrappers = KeyWrappers::default();
    let request = enroll_paired_phone(
        &mut wrappers,
        &key,
        &Sender {
            member_id: &desktop_id,
            secret: &desktop,
        },
        &phone_id,
        &phone.public(),
    )
    .unwrap();
    assert_eq!(
        wrappers.wrappers[0].method,
        UnlockMethod::PairedPhone {
            device_id: phone_id.clone()
        }
    );
    // Nothing in the request is the secret in the clear.
    let json = serde_json::to_string(&request).unwrap();
    let answer = answer_unlock_request(&request, &phone_id, &phone, &desktop.public()).unwrap();
    assert!(!json.contains(&STANDARD.encode(&*answer)));
    let unlocked = unlock_with_phone(&wrappers, &phone_id, &answer).unwrap();
    assert_eq!(unlocked.expose(), key.expose());

    // Another phone cannot open it, and a wrong answer unwraps nothing.
    let stranger = XWingSecretKey::generate().unwrap();
    assert!(
        answer_unlock_request(&request, &"c".repeat(64), &stranger, &desktop.public()).is_err()
    );
    assert!(unlock_with_phone(&wrappers, &phone_id, &[0; 32]).is_err());
    assert!(matches!(
        unlock_with_phone(&wrappers, &"c".repeat(64), &answer),
        Err(Error::NotEnrolled { .. })
    ));
    // Removing the method stops it working.
    assert!(wrappers.remove(&UnlockMethod::PairedPhone {
        device_id: phone_id.clone()
    }));
    assert!(unlock_with_phone(&wrappers, &phone_id, &answer).is_err());
}

const CARD: &str = "\
sec:u:255:22:AAAA1111AAAA1111:1700000000:::u:::scESC:::D2760001240100000006123456780000::ed25519:::0:
fpr:::::::::0123456789ABCDEF0123456789ABCDEF01234567:
grp:::::::::0000000000000000000000000000000000000000:
uid:u::::1700000000::HASH::Someone <someone@example.com>::::::::::0:
ssb:u:255:18:BBBB2222BBBB2222:1700000000::::::e:::D2760001240100000006123456780000::cv25519::
fpr:::::::::FEDCBA9876543210FEDCBA9876543210FEDCBA98:
grp:::::::::1111111111111111111111111111111111111111:
";

const SOFTWARE: &str = "\
sec:u:255:22:CCCC3333CCCC3333:1700000000:::u:::scESC:::+::ed25519:::0:
fpr:::::::::1111222233334444555566667777888899990000:
uid:u::::1700000000::HASH::Someone <someone@example.com>::::::::::0:
ssb:u:255:18:DDDD4444DDDD4444:1700000000::::::e:::+::cv25519::
fpr:::::::::AAAABBBBCCCCDDDDEEEEFFFF0000111122223333:
";

#[test]
fn a_card_backed_gpg_key_enrolls() {
    let card = card_gpg_key(CARD, None).unwrap();
    assert_eq!(card.fingerprint, "0123456789ABCDEF0123456789ABCDEF01234567");
    assert_eq!(card.encryption, "FEDCBA9876543210FEDCBA9876543210FEDCBA98");
    assert_eq!(card.serial, "D2760001240100000006123456780000");
    // By primary or subkey fingerprint, in any case.
    assert_eq!(
        card_gpg_key(CARD, Some("0123456789abcdef0123456789abcdef01234567")).unwrap(),
        card
    );
    assert_eq!(
        card_gpg_key(CARD, Some("FEDCBA9876543210FEDCBA9876543210FEDCBA98")).unwrap(),
        card
    );
}

#[test]
fn a_software_only_gpg_key_is_refused() {
    assert!(matches!(
        card_gpg_key(SOFTWARE, None),
        Err(Error::GpgNotOnCard)
    ));
    // A stub (`#`) is no card either.
    let stub = SOFTWARE.replace(":+:", ":#:");
    assert!(matches!(
        card_gpg_key(&stub, None),
        Err(Error::GpgNotOnCard)
    ));
    // Asking for the software key by name, beside a card key, still refuses.
    let both = format!("{SOFTWARE}{CARD}");
    assert!(matches!(
        card_gpg_key(&both, Some("1111222233334444555566667777888899990000")),
        Err(Error::GpgNotOnCard)
    ));
    assert!(card_gpg_key(&both, None).is_ok());
    assert!(matches!(
        card_gpg_key("", None),
        Err(Error::GpgNoKey { .. })
    ));
    assert!(matches!(
        card_gpg_key(CARD, Some("DEAD")),
        Err(Error::GpgNoKey { .. })
    ));
}

#[test]
fn the_backend_enrolls_a_phone_keeps_its_request_and_never_removes_the_last_method() {
    use crate::vault::{backend::Backend, keys::MemorySource};
    let dir = tempfile::tempdir().unwrap();
    let backend = Backend::new(
        dir.path().join("vault"),
        Box::new(MemorySource::default()),
        TestPresence::granted(),
    );
    let key = backend.unlock().unwrap();
    let phone = XWingSecretKey::generate().unwrap();
    let (me, phone_id) = ("a".repeat(64), "b".repeat(64));
    backend
        .enroll_phone(&key, &me, &phone_id, &phone.public())
        .unwrap();
    let methods = backend.snapshot().unwrap().methods;
    let enrolled = UnlockMethod::PairedPhone {
        device_id: phone_id.clone(),
    };
    assert_eq!(
        methods,
        vec![UnlockMethod::PlatformKeyring, enrolled.clone()]
    );
    let request = backend.phone_request(&phone_id).unwrap();
    let desktop = backend
        .store()
        .unwrap()
        .recipient_public()
        .unwrap()
        .unwrap();
    let answer = answer_unlock_request(&request, &phone_id, &phone, &desktop).unwrap();
    assert!(answer.len() == 32);
    assert!(backend.phone_request("../x").is_err());

    assert!(backend.remove_method(&enrolled).unwrap());
    assert!(backend.phone_request(&phone_id).is_err());
    assert!(matches!(
        backend.remove_method(&UnlockMethod::PlatformKeyring),
        Err(Error::LastMethod)
    ));
    // The keyring still opens it.
    assert_eq!(backend.unlock().unwrap().expose(), key.expose());
}
