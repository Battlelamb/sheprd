//! OAuth follows URLs from untrusted discovery documents. Keep the user's
//! explicit local origin separate from everything learned during discovery.
use super::{Error, Result, http, validate_api_url};
use std::{net::IpAddr, time::Duration};
use ureq::{
    config::Config,
    http::Uri,
    unversioned::{
        resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver},
        transport::{DefaultConnector, NextTimeout},
    },
};
use url::{Host, Url};

#[derive(Debug)]
pub(super) struct Destination {
    // Only a literal address or explicit localhost can opt into a private
    // destination. DNS names cannot turn into private hosts on a later lookup.
    local: Option<(url::Origin, Option<IpAddr>)>,
}

impl Destination {
    pub(super) fn new(resource: Option<&str>) -> Result<Self> {
        let mut local = None;
        if let Some(raw) = resource {
            let url = Url::parse(&validate_api_url(raw)?).map_err(|_| Error::InvalidApiUrl)?;
            match url.host() {
                Some(Host::Domain("localhost")) => local = Some((url.origin(), None)),
                Some(Host::Ipv4(ip)) => local = Some((url.origin(), Some(ip.into()))),
                Some(Host::Ipv6(ip)) => local = Some((url.origin(), Some(ip.into()))),
                _ => {}
            }
        }
        Ok(Self { local })
    }

    pub(super) fn agent(self, custom: bool, timeout: Duration) -> ureq::Agent {
        // Resolving a proxy instead of the destination would bypass the filter.
        let config = http::config(custom, timeout, true);
        ureq::Agent::with_parts(config, DefaultConnector::new(), self)
    }

    fn allows(&self, url: &Url, ip: IpAddr) -> bool {
        if let Some((origin, literal)) = &self.local
            && url.origin() == *origin
        {
            return literal.map_or_else(|| ip.is_loopback(), |expected| expected == ip);
        }
        url.scheme() == "https" && sheprd_relay::endpoint::public(ip)
    }

    // A browser does its own DNS lookup. Check the destination before handing
    // off, and independently enforce the resolver on every request we send.
    pub(super) fn check_browser(&self, url: &str, timeout: Duration) -> Result<()> {
        let uri = url.parse::<Uri>().map_err(|_| Error::InvalidApiUrl)?;
        self.resolve(
            &uri,
            &Config::default(),
            NextTimeout {
                after: timeout.into(),
                reason: ureq::Timeout::Resolve,
                ..Default::default()
            },
        )?;
        Ok(())
    }
}

impl Resolver for Destination {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> std::result::Result<ResolvedSocketAddrs, ureq::Error> {
        let url = Url::parse(&uri.to_string()).map_err(|_| ureq::Error::HostNotFound)?;
        let resolved = DefaultResolver::default().resolve(uri, config, timeout)?;
        if resolved.is_empty() || resolved.iter().any(|addr| !self.allows(&url, addr.ip())) {
            return Err(ureq::Error::HostNotFound);
        }
        Ok(resolved)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[test]
    fn discovery_cannot_retarget_an_internal_service() {
        let public = Destination::new(Some("https://example.org/mcp")).unwrap();
        let auth = Url::parse("https://auth.example.org/token").unwrap();
        for ip in [
            "127.0.0.1",
            "::1",
            "10.0.0.3",
            "169.254.169.254",
            "::ffff:127.0.0.1",
            "fd00::1",
        ] {
            assert!(!public.allows(&auth, ip.parse().unwrap()));
        }
        assert!(public.allows(&auth, "1.1.1.1".parse().unwrap()));
        for url in ["http://127.0.0.1:1234/auth", "https://[::1]/auth"] {
            assert!(public.check_browser(url, Duration::from_secs(1)).is_err());
        }
        let local = Destination::new(Some("http://127.0.0.1:1234/mcp")).unwrap();
        let ip = "127.0.0.1".parse().unwrap();
        assert!(local.allows(&Url::parse("http://127.0.0.1:1234/auth").unwrap(), ip));
        assert!(!local.allows(&Url::parse("http://127.0.0.1:4321/auth").unwrap(), ip));
        assert!(!local.allows(&auth, ip));
    }

    #[test]
    fn discovery_agent_rejects_a_different_loopback_port_before_connecting() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let other = listener.local_addr().unwrap();
        let configured = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let policy = Destination::new(Some(&format!(
            "http://{}/mcp",
            configured.local_addr().unwrap()
        )))
        .unwrap();
        let agent = policy.agent(true, Duration::from_secs(1));
        assert!(matches!(
            agent.get(format!("http://{other}/metadata")).call(),
            Err(ureq::Error::HostNotFound)
        ));
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}
