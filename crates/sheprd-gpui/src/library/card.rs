//! The social card of a link a chat shared: the picture its site gives for
//! links to it (`og:image`, else `twitter:image`), kept as the link's
//! Library preview. Asking a site tells it this computer's address, so it
//! happens only when `[chat] link_previews` allows, and only public sites
//! are asked: a resolver refuses every address on this computer or its
//! networks at connection time, redirects included, so neither a link nor
//! a name that resolves differently later reaches them. Answers are bounded,
//! no cookies are kept, and the picture must be one the app decodes.

use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    time::Duration,
};
use ureq::{
    ResponseExt as _,
    config::Config,
    http::Uri,
    unversioned::{
        resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver},
        transport::{DefaultConnector, NextTimeout},
    },
};
use url::Url;

/// How long one link may take, its page and picture together.
const TIMEOUT: Duration = Duration::from_secs(15);
/// Bytes of a page read for its card; it is in the head, near the start.
const MAX_PAGE: u64 = 1024 * 1024;
/// Bytes of a card's picture; a larger one is refused.
const MAX_PICTURE: u64 = 8 * 1024 * 1024;
const MAX_REDIRECTS: u32 = 4;
/// The longest picture address taken from a page.
const MAX_URL: usize = 2048;

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("the site could not be read: {0}")]
    Fetch(#[from] Box<ureq::Error>),
    #[error("the address is not a web page")]
    NotWeb,
    #[error("the site sent no page")]
    NotAPage,
    #[error("the page names no picture for links to it")]
    NoCard,
    #[error("the site's picture is not one Sheprd shows")]
    NotAPicture,
}

impl From<ureq::Error> for Error {
    fn from(error: ureq::Error) -> Self {
        Self::Fetch(Box::new(error))
    }
}

/// The picture the site at `url` gives for links to it, as its bytes.
/// Blocks, so it runs on a background thread.
pub(crate) fn fetch(url: &str) -> Result<Vec<u8>, Error> {
    let page = web(url).ok_or(Error::NotWeb)?;
    let agent = agent();
    let mut response = agent
        .get(page.as_str())
        .header("Accept", "text/html,application/xhtml+xml") // i18n: data
        .call()?;
    let html = response
        .headers()
        .get("content-type")
        .and_then(|kind| kind.to_str().ok())
        .is_some_and(|kind| kind.contains("html"));
    if !html {
        return Err(Error::NotAPage);
    }
    // Pictures named relative to the page are relative to where it ended.
    let base = web(&response.get_uri().to_string()).unwrap_or(page);
    let bytes = response
        .body_mut()
        .with_config()
        .limit(MAX_PAGE)
        .read_to_vec()?;
    let picture = card(&String::from_utf8_lossy(&bytes), &base).ok_or(Error::NoCard)?;
    let picture = agent
        .get(picture.as_str())
        .header("Accept", "image/*") // i18n: data
        .call()?
        .body_mut()
        .with_config()
        .limit(MAX_PICTURE)
        .read_to_vec()?;
    let shown = image::guess_format(&picture).is_ok_and(|format| {
        matches!(
            format,
            image::ImageFormat::Gif
                | image::ImageFormat::Jpeg
                | image::ImageFormat::Png
                | image::ImageFormat::WebP
        )
    });
    if !shown {
        return Err(Error::NotAPicture);
    }
    Ok(picture)
}

fn agent() -> ureq::Agent {
    let config = Config::builder()
        .timeout_global(Some(TIMEOUT))
        .max_redirects(MAX_REDIRECTS)
        // A proxy would be resolved instead of the site, so none is used.
        .proxy(None)
        .user_agent("Mozilla/5.0 (compatible; Sheprd link preview)") // i18n: data
        .build();
    ureq::Agent::with_parts(config, DefaultConnector::new(), PublicOnly)
}

/// `text` as a web address worth asking: `http` or `https` with a host and
/// no user name or password.
fn web(text: &str) -> Option<Url> {
    let url = Url::parse(text).ok()?;
    let plain = matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some_and(|host| !host.is_empty())
        && url.username().is_empty()
        && url.password().is_none()
        && url.as_str().len() <= MAX_URL;
    plain.then_some(url)
}

/// The card picture `html` names, made absolute against `base`.
pub(super) fn card(html: &str, base: &Url) -> Option<Url> {
    // The card is in the head; a body may quote other pages' tags.
    let head = html
        .char_indices()
        .find(|(at, _)| {
            html[*at..]
                .get(..7)
                .is_some_and(|tag| tag.eq_ignore_ascii_case("</head>"))
        })
        .map_or(html, |(at, _)| &html[..at]);
    let tags: Vec<Vec<(String, String)>> = head
        .match_indices('<')
        .filter_map(|(at, _)| {
            let rest = &head[at + 1..];
            let named = rest.get(..4)?.eq_ignore_ascii_case("meta")
                && rest[4..].starts_with(|c: char| c.is_ascii_whitespace() || c == '/');
            named.then(|| attributes(&rest[4..rest.find('>').unwrap_or(rest.len())]))
        })
        .collect();
    let named = |wanted: &str| {
        tags.iter().find_map(|tag| {
            let key = tag
                .iter()
                .find(|(name, _)| name == "property" || name == "name")?;
            if !key.1.trim().eq_ignore_ascii_case(wanted) {
                return None;
            }
            let content = &tag.iter().find(|(name, _)| name == "content")?.1;
            let url = base.join(&unescape(content.trim())).ok()?;
            web(url.as_str())
        })
    };
    [
        "og:image:secure_url",
        "og:image",
        "og:image:url",
        "twitter:image",
        "twitter:image:src",
    ]
    .into_iter()
    .find_map(named)
}

/// The attributes of a tag, from after its name to before its `>`, with
/// names in lowercase.
fn attributes(tag: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut rest = tag;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
        let end = rest
            .find(|c: char| c.is_ascii_whitespace() || c == '=' || c == '/')
            .unwrap_or(rest.len());
        if end == 0 {
            return found;
        }
        let name = rest[..end].to_ascii_lowercase();
        rest = rest[end..].trim_start();
        let Some(after) = rest.strip_prefix('=') else {
            found.push((name, String::new()));
            continue;
        };
        rest = after.trim_start();
        let (value, next) = match rest.chars().next() {
            Some(quote @ ('"' | '\'')) => {
                let inner = &rest[1..];
                let close = inner.find(quote).unwrap_or(inner.len());
                (&inner[..close], inner.get(close + 1..).unwrap_or(""))
            }
            _ => {
                let close = rest
                    .find(|c: char| c.is_ascii_whitespace())
                    .unwrap_or(rest.len());
                (&rest[..close], &rest[close..])
            }
        };
        found.push((name, value.to_owned()));
        rest = next;
    }
}

/// The few character references a picture's address holds.
fn unescape(text: &str) -> String {
    text.replace("&amp;", "&")
        .replace("&#38;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

/// Resolves as the system does, keeping public addresses alone.
#[derive(Debug)]
struct PublicOnly;

impl Resolver for PublicOnly {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let resolved = DefaultResolver::default().resolve(uri, config, timeout)?;
        let mut public = self.empty();
        for address in resolved.iter().filter(|address| public_ip(address.ip())) {
            public.push(*address);
        }
        if public.is_empty() {
            return Err(ureq::Error::HostNotFound);
        }
        Ok(public)
    }
}

/// Whether `ip` is a public address on the internet: not this computer,
/// its networks, or a range set apart.
pub(super) fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => public_v4(ip),
        IpAddr::V6(ip) => public_v6(ip),
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_multicast()
        // Shared address space, for carrier NAT.
        || (a == 100 && (64..128).contains(&b))
        // IETF protocol assignments.
        || (a == 192 && b == 0 && c == 0)
        // Benchmarking.
        || (a == 198 && (18..20).contains(&b))
        // Reserved, broadcast included.
        || a >= 240)
}

fn public_v6(ip: Ipv6Addr) -> bool {
    let segments = ip.segments();
    // An IPv4 address carried in IPv6 is judged as itself.
    if let Some(v4) = ip.to_ipv4_mapped() {
        return public_v4(v4);
    }
    if segments[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        let [a, b] = segments[6].to_be_bytes();
        let [c, d] = segments[7].to_be_bytes();
        return public_v4(Ipv4Addr::new(a, b, c, d));
    }
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        // IPv4-compatible and other addresses in ::/96.
        || segments[..6] == [0; 6]
        // Unique local.
        || (segments[0] & 0xfe00) == 0xfc00
        // Link-local and the old site-local.
        || (segments[0] & 0xffc0) == 0xfe80
        || (segments[0] & 0xffc0) == 0xfec0
        // Documentation.
        || (segments[0] == 0x2001 && segments[1] == 0x0db8)
        // Discard-only.
        || segments[..4] == [0x100, 0, 0, 0])
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
