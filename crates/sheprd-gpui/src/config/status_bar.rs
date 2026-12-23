//! What the status bar shows and how much room each item takes. Whether
//! usage, CPU/memory, the GPU and disk space appear at all stays with
//! `[usage] show`, `show_system_load`, `show_gpu_load` and `show_disk_space`,
//! which also gate their sampling.
use serde::Deserialize;

/// How much of a reading an item spells out.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Detail {
    /// Meters and every figure.
    #[default]
    Detailed,
    /// One number per item.
    Compact,
}

/// What the cup keeps awake.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AwakeScope {
    /// The display and the system, so the screen never locks.
    #[default]
    Display,
    /// Only the system, like `caffeinate -i`; the display may sleep and lock.
    System,
}

impl AwakeScope {
    fn name(self) -> &'static str {
        match self {
            Self::Display => "display",
            Self::System => "system",
        }
    }
}

/// How a status bar button appears.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Button {
    /// Icon and name.
    #[default]
    Label,
    /// Icon alone, named by its tooltip.
    Icon,
    Hidden,
}

impl Button {
    pub(crate) fn shown(self) -> bool {
        self != Self::Hidden
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Label => "label",
            Self::Icon => "icon",
            Self::Hidden => "hidden",
        }
    }
}

/// What a full bar does with the items that no longer fit.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Overflow {
    /// The least important items leave the bar for a shelf behind a "+N"
    /// button, which lists them grouped by what they are about.
    #[default]
    Shelf,
    /// Every item stays: labelled buttons shrink and the bar clips the rest.
    Shrink,
}

impl Overflow {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Shelf => "shelf",
            Self::Shrink => "shrink",
        }
    }
}

impl Detail {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Detailed => "detailed",
            Self::Compact => "compact",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct StatusBar {
    /// The bar at all; `toggle_status_bar` hides or shows it for the session.
    pub show: bool,
    pub usage: Detail,
    pub system_load: Detail,
    /// The selected host's GPU and video memory, while `show_gpu_load` is on.
    pub gpu_detail: Detail,
    /// The selected host's home disk space, while `show_disk_space` is on.
    pub disk_detail: Detail,
    /// Every other device's link as a dot, with how many are connected,
    /// while the window lists two or more.
    pub hosts: bool,
    /// The suggestions chip, while suggestions wait.
    pub suggestions: bool,
    /// How device tags stand with paired phones ("Tags synced · 2 phones").
    pub device_tags: bool,
    pub keep_awake: bool,
    pub keep_awake_scope: AwakeScope,
    /// Idle minutes before the cup's lit displays dim until the next input;
    /// 0 never dims. macOS only, and not with the `system` scope.
    pub keep_awake_dim_minutes: u16,
    /// Start an indefinite keep-awake hold when the personal app launches.
    pub keep_awake_on_launch: bool,
    /// Hidden by default to keep the bar short; Settings > Status bar shows it.
    pub theme: Button,
    /// Hidden by default to keep the bar short; Settings > Status bar shows it.
    pub shortcuts: Button,
    pub report_issue: Button,
    pub overflow: Overflow,
}

impl Default for StatusBar {
    fn default() -> Self {
        Self {
            show: true,
            usage: Detail::default(),
            system_load: Detail::default(),
            gpu_detail: Detail::default(),
            disk_detail: Detail::default(),
            hosts: true,
            suggestions: true,
            device_tags: true,
            keep_awake: true,
            keep_awake_scope: AwakeScope::default(),
            keep_awake_dim_minutes: 10,
            keep_awake_on_launch: false,
            theme: Button::Hidden,
            shortcuts: Button::Hidden,
            report_issue: Button::default(),
            overflow: Overflow::default(),
        }
    }
}

/// One `[status_bar]` key, as the Settings window saves it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Edit {
    Usage(Detail),
    SystemLoad(Detail),
    GpuDetail(Detail),
    DiskDetail(Detail),
    Hosts(bool),
    Suggestions(bool),
    DeviceTags(bool),
    KeepAwake(bool),
    KeepAwakeScope(AwakeScope),
    KeepAwakeDimMinutes(u16),
    KeepAwakeOnLaunch(bool),
    Theme(Button),
    Shortcuts(Button),
    ReportIssue(Button),
    Overflow(Overflow),
}

impl Edit {
    pub(super) fn entry(self) -> (&'static str, toml_edit::Value) {
        match self {
            Self::Usage(detail) => ("usage", detail.name().into()),
            Self::SystemLoad(detail) => ("system_load", detail.name().into()),
            Self::GpuDetail(detail) => ("gpu_detail", detail.name().into()),
            Self::DiskDetail(detail) => ("disk_detail", detail.name().into()),
            Self::Hosts(shown) => ("hosts", shown.into()),
            Self::Suggestions(shown) => ("suggestions", shown.into()),
            Self::DeviceTags(shown) => ("device_tags", shown.into()),
            Self::KeepAwake(shown) => ("keep_awake", shown.into()),
            Self::KeepAwakeScope(scope) => ("keep_awake_scope", scope.name().into()),
            Self::KeepAwakeDimMinutes(minutes) => {
                ("keep_awake_dim_minutes", i64::from(minutes).into())
            }
            Self::KeepAwakeOnLaunch(enabled) => ("keep_awake_on_launch", enabled.into()),
            Self::Theme(button) => ("theme", button.name().into()),
            Self::Shortcuts(button) => ("shortcuts", button.name().into()),
            Self::ReportIssue(button) => ("report_issue", button.name().into()),
            Self::Overflow(overflow) => ("overflow", overflow.name().into()),
        }
    }
}
