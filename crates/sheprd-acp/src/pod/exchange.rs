//! Only unambiguous network origins participate. No external command,
//! credential helper, include file or URL rewrite is evaluated here.
use super::{Checkout, Ledger, Uuid, now};
use sheprd_memory::pod::network::{Exchange, MAX_BYTES, Network};
use std::io::{Read, Write};

pub(super) fn connect(ledger: &mut Ledger, checkout: &Checkout) {
    if let Some(project) = project(checkout)
        && let Ok(net) = Network::open()
    {
        ledger.connect(project, net);
    }
}

fn project(checkout: &Checkout) -> Option<Uuid> {
    const MAX: u64 = 256 * 1024;
    let path = checkout.common_dir.join("config");
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut config = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX + 1)
        .read_to_string(&mut config)
        .ok()?;
    if config.len() as u64 > MAX {
        return None;
    }
    origin(&config)
}

fn origin(config: &str) -> Option<Uuid> {
    let mut inside = false;
    let mut remote = None;
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') {
            let section = line.to_ascii_lowercase();
            if section.starts_with("[include") || section.starts_with("[url ") {
                return None;
            }
            inside = line == r#"[remote "origin"]"#;
        } else if inside
            && let Some((key, value)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("url")
        {
            if remote.is_some() {
                return None;
            }
            remote = Some(value.trim());
        }
    }
    let raw = remote?;
    if raw.len() > 2048
        || raw.contains(['?', '#', '\\', '"'])
        || raw.chars().any(char::is_whitespace)
    {
        return None;
    }
    let url = if raw.contains("://") {
        url::Url::parse(raw).ok()?
    } else {
        let (host, path) = raw.strip_prefix("git@")?.split_once(':')?;
        url::Url::parse(&format!("ssh://git@{host}/{path}")).ok()?
    };
    if !matches!(url.scheme(), "https" | "ssh") {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    let port = match (url.scheme(), url.port()) {
        ("ssh", Some(22)) | (_, None) => String::new(),
        (_, Some(p)) => format!(":{p}"),
    };
    let path = url.path().trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    if !path.contains('/') || path.split('/').any(str::is_empty) {
        return None;
    }
    let path = if host == "github.com" {
        path.to_ascii_lowercase()
    } else {
        path.to_owned()
    };
    Some(Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("sheprd-pod/{host}{port}/{path}").as_bytes(),
    ))
}

pub(super) fn serve() -> anyhow::Result<()> {
    let mut data = Vec::new();
    std::io::stdin()
        .lock()
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut data)?;
    let reply = match Exchange::decode(&data)? {
        Exchange::PullV1 => Exchange::LocalV1(Network::open()?.snapshot(now())?),
        Exchange::DeliverV1(frame) => {
            Network::open()?.receive(&frame, now())?;
            Exchange::AckV1
        }
        _ => anyhow::bail!("expected a pod discovery request"),
    };
    std::io::stdout().lock().write_all(&reply.encode()?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_origin_across_transports_but_never_guess_from_name() {
        let repo = |url: &str| origin(&format!("[remote \"origin\"]\n url = {url}"));
        let expected = repo("git@github.com:Org/One.git");
        assert!(expected.is_some());
        assert_eq!(expected, repo("https://user:password@github.com/org/one"));
        assert_eq!(expected, repo("ssh://git@github.com:22/Org/One.git"));
        assert_ne!(expected, repo("https://github.com/fork/one"));
        assert_ne!(expected, repo("https://git.example/org/one"));
        assert_ne!(expected, repo("ssh://git@github.com:2222/Org/One.git"));
        for url in [
            "/a/b",
            "file:///a/b",
            "https://host/a/b\nurl = https://host/a/c",
            "https://host/a/b\n[include]",
        ] {
            assert!(repo(url).is_none());
        }
    }
}
