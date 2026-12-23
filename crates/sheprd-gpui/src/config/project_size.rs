//! The Details project-size pill's colour bands, in megabytes.
use serde::Deserialize;

pub(crate) const MAX_MB: u32 = 1_000_000;

/// Below `green` the pill is gray, then green, yellow, orange, and red from
/// `red` up.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ProjectSizeScale {
    pub green: u32,
    pub yellow: u32,
    pub orange: u32,
    pub red: u32,
}

impl Default for ProjectSizeScale {
    fn default() -> Self {
        Self {
            green: 100,
            yellow: 500,
            orange: 1_000,
            red: 2_000,
        }
    }
}

impl ProjectSizeScale {
    /// Keeps the bands strictly increasing, whatever the fields were set to.
    pub(crate) fn normalized(mut self) -> Self {
        self.green = self.green.clamp(1, MAX_MB - 3);
        self.yellow = self.yellow.clamp(self.green + 1, MAX_MB - 2);
        self.orange = self.orange.clamp(self.yellow + 1, MAX_MB - 1);
        self.red = self.red.clamp(self.orange + 1, MAX_MB);
        self
    }

    /// One band's lower bound, in megabytes.
    pub(crate) fn band(self, threshold: Band) -> u32 {
        match threshold {
            Band::Green => self.green,
            Band::Yellow => self.yellow,
            Band::Orange => self.orange,
            Band::Red => self.red,
        }
    }

    pub(crate) fn set(&mut self, threshold: Band, value: u32) {
        match threshold {
            Band::Green => self.green = value,
            Band::Yellow => self.yellow = value,
            Band::Orange => self.orange = value,
            Band::Red => self.red = value,
        }
    }
}

/// The four colour changes of the pill's scale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Band {
    Green,
    Yellow,
    Orange,
    Red,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bands_stay_strictly_increasing() {
        let scale = ProjectSizeScale {
            green: 900,
            yellow: 100,
            orange: 100,
            red: 50,
        }
        .normalized();
        assert!(scale.green < scale.yellow);
        assert!(scale.yellow < scale.orange);
        assert!(scale.orange < scale.red);
    }

    #[test]
    fn defaults_start_at_a_hundred_megabytes() {
        let scale = ProjectSizeScale::default();
        assert_eq!(
            (scale.green, scale.yellow, scale.orange, scale.red),
            (100, 500, 1_000, 2_000)
        );
    }
}
