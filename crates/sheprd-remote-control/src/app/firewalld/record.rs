//! What firewalld holds for remote control is remembered in a small record
//! file in the state directory, so a moved port removes the rule the record
//! names and a restart knows the port is already open. This module owns the
//! record's shape and its reading and writing; the plan and the change that
//! keep it true live beside it.

use super::{Bind, Error, RECORD, RECORD_TMP, Result};
use std::{fs, io, path::Path};

/// The prefix the newest record form carries, so a record an older Sheprd
/// wrote can never be mistaken for it: an address bind carries colons of
/// its own, and no field layout can tell an older `port:zones:bind` record
/// apart from the newer one by shape alone — `7443:work:2001:db8::1` would
/// read the address's halves as fields they were never written as.
const MARKER: &str = "v2:";

/// The rule firewalld last holds for remote control: the port, the
/// interfaces its traffic arrives on, the zones its rule stands in, and the
/// bind the settings had when the rule went up.
///
/// A record naming no interfaces is an older one, or one whose interfaces
/// cannot be told from it, and the plan cannot know whether the interfaces
/// its rule serves still carry the settings' traffic: it raises the rule
/// again rather than trust zones that may no longer serve it. A record
/// naming no zone is an older one, or one raised without `--zone`, and its
/// rule stands in firewalld's default zone. A record naming no bind is an
/// older one, or one whose change is unfinished — a rezone that has not
/// yet closed the old zones, or an add that gave up at its deadline and
/// may still be landing — and which interfaces its rule serves cannot be
/// told from it, so the plan raises the rule again rather than guess.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Recorded {
    pub(super) port: u16,
    pub(super) interfaces: Option<Vec<String>>,
    pub(super) zones: Vec<Option<String>>,
    pub(super) bind: Option<Bind>,
}

/// Reads the record, as the plan and the change read it: the marked newest
/// form `v2:port:ifaces:zones:bind`, then the forms an older Sheprd wrote —
/// `port:zones:bind`, `port:zones`, and the bare port. A record that names
/// no interface is returned with none named, and the plan raises the rule
/// again rather than trust a record that cannot say whose traffic it serves.
pub(super) fn read(state_dir: &Path) -> Result<Option<Recorded>> {
    let path = state_dir.join(RECORD);
    match fs::read_to_string(&path) {
        Ok(text) => {
            let text = text.trim();
            if text.is_empty() {
                return Ok(None);
            }
            let parsed = match text.strip_prefix(MARKER) {
                Some(rest) => read_marked(rest),
                None => read_older(text),
            };
            let Some((port, interfaces, zones_text, bind)) = parsed else {
                tracing::debug!(
                    path = %path.display(),
                    "The firewalld record does not read as a form this build knows"
                );
                return Ok(None);
            };
            Ok(Some(Recorded {
                port,
                interfaces,
                zones: parse_zones(zones_text),
                bind: bind.and_then(parse_bind),
            }))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(Error::Io {
            operation: "read",
            path,
            source,
        }),
    }
}

/// The four fields a read into: the port, the interfaces, the zones text,
/// and the bind.
type Parsed<'a> = (u16, Option<Vec<String>>, &'a str, Option<&'a str>);

/// Reads the marked form, `v2:port:ifaces:zones:bind`, without its prefix —
/// the interfaces, the zones, and the bind — or `None` when the text does
/// not read as this form. The interfaces and the zones never carry colons
/// of their own, and the bind stands last, as an address carries colons; a
/// field that names nothing stands for its empty self.
fn read_marked(rest: &str) -> Option<Parsed<'_>> {
    let (port, rest) = rest.split_once(':')?;
    let port = port.parse::<u16>().ok().filter(|port| *port > 0)?;
    let (interfaces, rest) = rest.split_once(':')?;
    let (zones, bind) = rest.split_once(':')?;
    if !interfaces.is_empty() && interfaces.split(',').any(|one| one.is_empty()) {
        return None;
    }
    Some((
        port,
        Some(parse_interfaces(interfaces)),
        zones.trim(),
        Some(bind.trim()),
    ))
}

/// Reads the forms an older Sheprd wrote — `port:zones:bind`, `port:zones`,
/// and the bare port — or `None` when the text does not read as one. A
/// marked record never reaches this: the marker tells the forms apart.
fn read_older(text: &str) -> Option<Parsed<'_>> {
    let (port, rest) = match text.split_once(':') {
        Some((port, rest)) => (port, Some(rest)),
        None => (text, None),
    };
    let port = port.parse::<u16>().ok().filter(|port| *port > 0)?;
    match rest {
        Some(rest) => match rest.split_once(':') {
            Some((zones, bind)) => Some((port, None, zones.trim(), Some(bind.trim()))),
            None => Some((port, None, rest.trim(), None)),
        },
        None => Some((port, None, "", None)),
    }
}

/// The interfaces a record names: the comma-separated names between the
/// port and the zones. An empty field names none, as a record an older
/// Sheprd wrote names none too.
fn parse_interfaces(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    text.split(',').map(|name| name.to_owned()).collect()
}

/// The zones a record names: the list between the interfaces and the bind,
/// comma-separated, an empty field standing for firewalld's default zone.
/// A record naming no zones — the form the oldest Sheprd wrote — names the
/// default zone alone.
fn parse_zones(text: &str) -> Vec<Option<String>> {
    if text.is_empty() {
        return vec![None];
    }
    text.split(',')
        .map(|zone| (!zone.is_empty()).then(|| zone.to_owned()))
        .collect()
}

/// The bind a record names: as the config file writes it, `all` or an
/// address. A field that names no bind leaves the rule the record names
/// unverifiable against the settings, and the plan raises it again.
fn parse_bind(text: &str) -> Option<Bind> {
    if text == "all" {
        return Some(Bind::All);
    }
    text.parse().ok().map(Bind::Address)
}

/// Records `port`, the interfaces its traffic arrives on, the zones its rule
/// stands in, and the bind the settings had when the rule went up, as the
/// one firewalld holds open for remote control. The bind may be unnamed — a
/// record an older Sheprd wrote names none — and stands as an empty field.
pub(super) fn write(
    state_dir: &Path,
    port: u16,
    interfaces: &[String],
    zones: &[Option<String>],
    bind: Option<Bind>,
) -> Result<()> {
    let path = state_dir.join(RECORD);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| Error::Io {
            operation: "create",
            path: parent.to_owned(),
            source,
        })?;
    }
    // The marker comes first, then the interfaces and the zones are
    // comma-separated and the bind named last, as an address carries colons
    // of its own; an empty zone field stands for firewalld's default zone,
    // where the rule is raised without `--zone`.
    let list = |items: &[String]| items.join(",");
    let zones_text = zones
        .iter()
        .map(|zone| zone.as_deref().unwrap_or(""))
        .collect::<Vec<_>>()
        .join(",");
    let text = format!(
        "{MARKER}{port}:{}:{zones_text}:{}",
        list(interfaces),
        bind.map(|bind| bind.to_string()).unwrap_or_default()
    );
    // The record is written to its temporary file first and renamed over
    // the saved one: a plain write empties the file before its replacement
    // lands, and a write interrupted halfway — a full disk, a process killed
    // mid-write — would leave the record empty or incomplete while the rules
    // it names still stand, and the reader takes an empty or unreadable
    // record for no record at all. The rename replaces the saved record
    // only once the full text is on disk.
    let temp = state_dir.join(RECORD_TMP);
    fs::write(&temp, &text).map_err(|source| Error::Io {
        operation: "write",
        path: temp.clone(),
        source,
    })?;
    fs::rename(&temp, &path).map_err(|source| Error::Io {
        operation: "replace",
        path,
        source,
    })
}

/// Forgets the record, as after closing its port.
pub(super) fn remove(state_dir: &Path) -> Result<()> {
    let path = state_dir.join(RECORD);
    match fs::remove_file(&path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(Error::Io {
            operation: "remove",
            path,
            source: error,
        }),
        _ => Ok(()),
    }
}
