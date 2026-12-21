//! SSH target (`user@host[:port]`, `ssh://user@host[:port]`, IPv6) parsing
//! and validation.

use crate::{Error, Result};
use serde::{Deserialize, Serialize};

/// Default SSH TCP port.
pub const DEFAULT_PORT: u16 = 22;

const MAX_HOST_LEN: usize = 253;
const MAX_USER_LEN: usize = 128;

/// Validated SSH destination.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub user: String,
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
}

const fn default_port() -> u16 {
    DEFAULT_PORT
}

impl Target {
    /// Parses `user@host`, `user@host:port`, `ssh://user@host:port`, or
    /// `user@[::1]:2222`. If `fallback_user` is provided, `host[:port]`
    /// without `user@` uses it.
    pub fn parse(raw: &str, fallback_user: Option<&str>) -> Result<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(Error::InvalidTarget("enter a host address".into()));
        }
        let body = trimmed
            .strip_prefix("ssh://")
            .unwrap_or(trimmed)
            .trim_end_matches('/');

        let (user_part, host_port) = match body.rsplit_once('@') {
            Some((u, hp)) => (u.trim(), hp.trim()),
            None => (fallback_user.unwrap_or("").trim(), body),
        };

        let (host, port) = split_host_port(host_port)?;
        let target = Self {
            user: user_part.to_owned(),
            host: host.to_owned(),
            port,
        };
        target.validate()?;
        Ok(target)
    }

    /// Validates all fields of an already-constructed `Target`.
    pub fn validate(&self) -> Result<()> {
        validate_user(&self.user)?;
        validate_host(&self.host)?;
        if self.port == 0 {
            return Err(Error::InvalidTarget("port must be 1..65535".into()));
        }
        Ok(())
    }

    /// Canonical `host:port` key used for known-hosts pinning.
    #[must_use]
    pub fn host_key_id(&self) -> String {
        let host = self.host.to_ascii_lowercase();
        if self.port == DEFAULT_PORT {
            host
        } else if host.contains(':') {
            format!("[{host}]:{}", self.port)
        } else {
            format!("{host}:{}", self.port)
        }
    }

    /// Socket address string (`host:port` or `[ipv6]:port`) for TCP connect.
    #[must_use]
    pub fn socket_addr(&self) -> String {
        if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    /// Human-readable `user@host` (with `:port` when non-default).
    #[must_use]
    pub fn display_spec(&self) -> String {
        if self.port == DEFAULT_PORT {
            format!("{}@{}", self.user, self.host)
        } else if self.host.contains(':') {
            format!("{}@[{}]:{}", self.user, self.host, self.port)
        } else {
            format!("{}@{}:{}", self.user, self.host, self.port)
        }
    }
}

/// Validates a host name or IP literal without port.
pub fn validate_host(host: &str) -> Result<()> {
    if host.is_empty() || host.len() > MAX_HOST_LEN {
        return Err(Error::InvalidTarget("enter a valid hostname or IP".into()));
    }
    if host.starts_with('-')
        || host.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(
                    c,
                    '/' | '\\' | '\'' | '"' | '`' | '$' | ';' | '&' | '|' | '<' | '>'
                )
        })
    {
        return Err(Error::InvalidTarget(format!("invalid host '{host}'")));
    }
    Ok(())
}

/// Validates an SSH username.
pub fn validate_user(user: &str) -> Result<()> {
    if user.is_empty() || user.len() > MAX_USER_LEN {
        return Err(Error::InvalidTarget("enter an SSH username".into()));
    }
    if user.starts_with('-')
        || user.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(
                    c,
                    '@' | '/' | '\\' | '\'' | '"' | '`' | '$' | ';' | '&' | '|' | '<' | '>'
                )
        })
    {
        return Err(Error::InvalidTarget(format!("invalid username '{user}'")));
    }
    Ok(())
}

fn split_host_port(input: &str) -> Result<(&str, u16)> {
    if let Some(rest) = input.strip_prefix('[') {
        let Some((ipv6, tail)) = rest.split_once(']') else {
            return Err(Error::InvalidTarget("unclosed IPv6 bracket".into()));
        };
        if tail.is_empty() {
            return Ok((ipv6, DEFAULT_PORT));
        }
        let Some(port_str) = tail.strip_prefix(':') else {
            return Err(Error::InvalidTarget(
                "expected :port after IPv6 address".into(),
            ));
        };
        let port = parse_port(port_str)?;
        return Ok((ipv6, port));
    }

    // Bare IPv6 literal (multiple colons, no brackets) -> default port 22.
    if input.matches(':').count() > 1 {
        return Ok((input, DEFAULT_PORT));
    }

    if let Some((host, port_str)) = input.rsplit_once(':') {
        let port = parse_port(port_str)?;
        return Ok((host, port));
    }

    Ok((input, DEFAULT_PORT))
}

fn parse_port(raw: &str) -> Result<u16> {
    let port: u16 = raw
        .parse()
        .map_err(|_| Error::InvalidTarget(format!("invalid port '{raw}'")))?;
    if port == 0 {
        return Err(Error::InvalidTarget("port must be 1..65535".into()));
    }
    Ok(port)
}
