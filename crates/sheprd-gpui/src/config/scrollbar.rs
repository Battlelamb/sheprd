//! Config-only width of vertical scrollbar thumbs, in logical pixels.
use crate::i18n::fl;
use serde::{Deserialize, Deserializer, de::Error as _};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ScrollbarWidth(u8);

impl Default for ScrollbarWidth {
    fn default() -> Self {
        Self(6)
    }
}

impl ScrollbarWidth {
    // The 16 px grip leaves 2 px on each side at full width.
    const MAX: u8 = 12;

    pub(crate) fn rest(self) -> f32 {
        f32::from(self.0)
    }

    pub(crate) fn hover(self) -> f32 {
        f32::from((self.0 * 2).min(Self::MAX))
    }
}

impl<'de> Deserialize<'de> for ScrollbarWidth {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let width = u8::deserialize(d)?;
        if (2..=Self::MAX).contains(&width) {
            Ok(Self(width))
        } else {
            Err(D::Error::custom(fl!(
                "error-config-invalid-scrollbar-width"
            )))
        }
    }
}
