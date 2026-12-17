//! Every Settings row, in page order, so search can find it from any page.
//! Ids are the rows' own selectors; a test renders each page and checks they
//! still exist. Titles and descriptions are message IDs in `settings.ftl`,
//! which the pages show the rows by too.
// i18n: migrated
use super::{Section, ui};
use crate::{config::Feature, i18n};

#[derive(Clone, Copy)]
pub(super) struct Entry {
    pub section: Section,
    pub id: &'static str,
    /// The message naming the row.
    pub title: &'static str,
    /// The message describing it, or empty when it has none.
    pub description: &'static str,
    /// Which config file stores this setting (for Herdr/Sheprd scope filters).
    pub source: ui::Source,
    /// When the page renders this row; search offers it only then.
    pub availability: Availability,
}

/// The state a row needs to be rendered at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Availability {
    Always,
    /// Only while the drafted theme follows the system as a light/dark pair.
    FollowingSystemTheme,
    /// Only on platforms with launch-at-login support (Windows and Linux).
    LaunchAtLogin,
    /// Only while chats play message effects; Settings > Chat hides the
    /// rows that tune them otherwise.
    MessageEffects,
    /// Only while a cloud provider is turned on; Settings > Cloud devices
    /// shows nothing else otherwise.
    #[cfg(feature = "cloud")]
    CloudProviders,
    /// Only while the review services feature flag is enabled.
    #[cfg(feature = "reviews")]
    ReviewServices,
}

impl Entry {
    pub(super) fn title(&self) -> String {
        i18n::message(self.title, &[])
    }

    /// The description in the current locale, empty when the row has none.
    pub(super) fn description(&self) -> String {
        if self.description.is_empty() {
            return String::new();
        }
        i18n::message(self.description, &[])
    }

    const fn only(self, availability: Availability) -> Self {
        Self {
            availability,
            ..self
        }
    }

    const fn herdr(self) -> Self {
        Self {
            source: ui::Source::Herdr,
            ..self
        }
    }
}

const fn entry(
    section: Section,
    id: &'static str,
    title: &'static str,
    description: &'static str,
) -> Entry {
    Entry {
        section,
        id,
        title,
        description,
        source: ui::Source::Sheprd,
        availability: Availability::Always,
    }
}

/// A `[features]` flag's row: cloud toggles live in Cloud devices, other flags
/// live in Labs.
const fn feature(feature: Feature) -> Entry {
    let section = if feature.is_cloud() {
        #[cfg(feature = "cloud")]
        {
            Section::CloudDevices
        }
        #[cfg(not(feature = "cloud"))]
        {
            Section::Labs
        }
    } else {
        Section::Labs
    };
    entry(
        section,
        feature.setting_id(),
        feature.message(),
        feature.description_message(),
    )
}

mod entries;

pub(super) use entries::CATALOG;

/// Indices into [`CATALOG`] of the entries whose title, description, page, or
/// owning pane name contains `query`, ignoring case, in catalog order. Each is
/// matched in the current locale and in English, as the palette matches commands.
pub(super) fn search(query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    CATALOG
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            [
                entry.title,
                entry.description,
                entry.section.message(),
                entry.section.pane().message(),
            ]
            .iter()
            .filter(|id| !id.is_empty())
            .flat_map(|id| [i18n::message(id, &[]), i18n::english(id, &[])])
            .any(|text| text.to_lowercase().contains(&query))
        })
        .map(|(index, _)| index)
        .collect()
}
