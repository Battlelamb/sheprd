//! How the app saves power: decorative motion held still on battery.
use serde::Deserialize;

/// `[power]` in `config-gpui.toml`.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(default)]
pub struct Power {
    pub still_motion: StillMotion,
}

/// When the working spinners, pulses and the edge light stand still, as
/// under the system's Reduce Motion. Each of their frames redraws the
/// window, which costs as much as the rest of an idle app.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum StillMotion {
    /// On battery, or while macOS Low Power Mode is on.
    #[default]
    Auto,
    /// Always, plugged in too.
    Always,
    /// Never for power; the system's Reduce Motion still applies.
    Never,
}

impl StillMotion {
    /// The name `still_motion` takes in the config.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Always => "always",
            Self::Never => "never",
        }
    }

    /// Whether motion stands still on this power.
    pub(crate) fn applies(self, on_battery: bool, low_power: bool) -> bool {
        match self {
            Self::Auto => on_battery || low_power,
            Self::Always => true,
            Self::Never => false,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Test fixtures only.
mod tests {
    use super::*;

    #[test]
    fn auto_stills_motion_on_battery_or_low_power_only() {
        assert!(!StillMotion::Auto.applies(false, false));
        assert!(StillMotion::Auto.applies(true, false));
        assert!(StillMotion::Auto.applies(false, true));
        assert!(StillMotion::Always.applies(false, false));
        assert!(!StillMotion::Never.applies(true, true));
    }

    #[test]
    fn parses_from_its_section() {
        let power: Power = toml::from_str("still_motion = \"always\"").unwrap();
        assert_eq!(power.still_motion, StillMotion::Always);
        assert_eq!(Power::default().still_motion, StillMotion::Auto);
        for value in [StillMotion::Auto, StillMotion::Always, StillMotion::Never] {
            let power: Power =
                toml::from_str(&format!("still_motion = \"{}\"", value.as_str())).unwrap();
            assert_eq!(power.still_motion, value);
        }
    }
}
