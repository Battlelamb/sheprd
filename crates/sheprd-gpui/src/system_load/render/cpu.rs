//! A host's busy CPU time expressed in equivalent logical CPUs.
#[derive(Clone, Copy)]
pub(super) struct CpuRatio {
    busy: u32,
    total: u32,
    pub(super) width: f32,
}

impl CpuRatio {
    pub(super) fn fitting(
        cpu: Option<f32>,
        cores: Option<u32>,
        glyph: f32,
        room: f32,
    ) -> Option<Self> {
        let total = cores.filter(|n| *n > 0)?;
        let percent = cpu.filter(|p| p.is_finite())?;
        // Reserve the widest suffix (e.g. " · 32/32") so later columns stay still.
        let digits = total.ilog10() + 1;
        let width = (4 + 2 * digits) as f32 * glyph;
        if width > room {
            return None;
        }
        let busy = (f64::from(percent.clamp(0., 100.)) * f64::from(total) / 100.).round() as u32;
        Some(Self { busy, total, width })
    }

    pub(super) fn label(self) -> String {
        format!(" · {}/{}", self.busy, self.total)
    }
}

#[cfg(test)]
mod tests;
