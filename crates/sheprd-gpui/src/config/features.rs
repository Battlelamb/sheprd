//! Optional behaviors under `[features]`. Each flag is declared once below,
//! which generates its config field, its `Feature` variant, and the messages
//! (`features.ftl`) Settings > General lists it with. An entry may carry
//! attributes, such as a `#[cfg]` naming the Cargo feature it needs: a
//! build without it has no field, variant, or row, and ignores the key.
use serde::Deserialize;

macro_rules! features {
    ($($(#[$attr:meta])* $field:ident: $variant:ident = $default:expr, $message:literal, $description:literal;)+) => {
        /// Optional behaviors the config file turns on or off. Each flag
        /// declares its own default, so a missing or empty `[features]` table
        /// is the shipped experience, and a table naming one flag leaves the
        /// others at theirs.
        #[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
        #[serde(default)]
        pub struct Features {
            $($(#[$attr])* #[doc = concat!("Described by the `", $description, "` message.")] pub $field: bool,)+
        }

        impl Default for Features {
            fn default() -> Self {
                Self {
                    $($(#[$attr])* $field: $default,)+
                }
            }
        }

        /// One `[features]` flag, for code that lists or edits them all.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Feature {
            $($(#[$attr])* $variant,)+
        }

        impl Feature {
            /// Every flag, alphabetical by key, as Settings lists them.
            pub const ALL: &[Self] = &[$($(#[$attr])* Self::$variant,)+];

            /// The key under `[features]`.
            pub const fn key(self) -> &'static str {
                match self {
                    $($(#[$attr])* Self::$variant => stringify!($field),)+
                }
            }

            /// The id of the flag's row in Settings > General, which its
            /// search entry and debug selector share.
            pub const fn setting_id(self) -> &'static str {
                match self {
                    $($(#[$attr])* Self::$variant => concat!("general-feature-", stringify!($field)),)+
                }
            }

            /// The message naming the flag.
            pub const fn message(self) -> &'static str {
                match self {
                    $($(#[$attr])* Self::$variant => $message,)+
                }
            }

            /// The message describing the flag.
            pub const fn description_message(self) -> &'static str {
                match self {
                    $($(#[$attr])* Self::$variant => $description,)+
                }
            }

            /// Whether this flag belongs to Cloud devices rather than Labs.
            pub const fn is_cloud(self) -> bool {
                matches!(
                    self.key().as_bytes(),
                    [b'c', b'l', b'o', b'u', b'd', b'_', ..]
                )
            }
        }

        impl Features {
            pub fn enabled(&self, feature: Feature) -> bool {
                match feature {
                    $($(#[$attr])* Feature::$variant => self.$field,)+
                }
            }
        }
    };
}

// Settings lists the flags in this order, alphabetical by key, so additions
// from parallel branches land on different lines.
features! {
    // keep-sorted start
    acp_chats: AcpChats = true, "features-acp-chats",
        "features-acp-chats-description";
    // Mermaid and DOT fences in chats drawn as diagrams (`chat::diagram`).
    // Off, each shows its source as a code block.
    #[cfg(feature = "diagram")]
    chat_diagrams: ChatDiagrams = true, "features-chat-diagrams",
        "features-chat-diagrams-description";
    // Each cloud provider built in, read once at startup (`crate::cloud::enabled`)
    // and only while `cloud_providers` is on. Off, the provider is offered
    // nowhere and its saved devices stay in the file, hidden until it is back.
    #[cfg(feature = "azure")]
    cloud_azure: CloudAzure = true, "features-cloud-azure",
        "features-cloud-azure-description";
    #[cfg(feature = "boat")]
    cloud_boat: CloudBoat = true, "features-cloud-boat",
        "features-cloud-boat-description";
    #[cfg(feature = "boxd")]
    cloud_boxd: CloudBoxd = true, "features-cloud-boxd",
        "features-cloud-boxd-description";
    #[cfg(feature = "coder")]
    cloud_coder: CloudCoder = true, "features-cloud-coder",
        "features-cloud-coder-description";
    #[cfg(feature = "container")]
    cloud_container: CloudContainer = true, "features-cloud-container",
        "features-cloud-container-description";
    #[cfg(feature = "daytona")]
    cloud_daytona: CloudDaytona = true, "features-cloud-daytona",
        "features-cloud-daytona-description";
    #[cfg(feature = "opensandbox")]
    cloud_opensandbox: CloudOpenSandbox = true, "features-cloud-opensandbox",
        "features-cloud-opensandbox-description";
    #[cfg(feature = "cloud")]
    cloud_providers: CloudProviders = true, "features-cloud-providers",
        "features-cloud-providers-description";
    #[cfg(feature = "railway")]
    cloud_railway: CloudRailway = true, "features-cloud-railway",
        "features-cloud-railway-description";
    #[cfg(feature = "sprites")]
    cloud_sprites: CloudSprites = true, "features-cloud-sprites",
        "features-cloud-sprites-description";
    // `sheprd mcp`, the MCP server agents and other clients start
    // (`docs/mcp-plan.md`). The app refuses its requests while this is off.
    #[cfg(feature = "mcp")]
    mcp: Mcp = false, "features-mcp",
        "features-mcp-description";
    // The `machine_*` tools of `sheprd mcp`, which let an MCP client see and,
    // later, drive a virtual machine. Needs `mcp` on too.
    #[cfg(feature = "mcp")]
    mcp_machines: McpMachines = false, "features-mcp-machines",
        "features-mcp-machines-description";
    moonframe_layouts: MoonframeLayouts = false, "features-moonframe-layouts",
        "features-moonframe-layouts-description";
    moonframe_tools: MoonframeTools = false, "features-moonframe-tools",
        "features-moonframe-tools-description";
    moonframe_window: MoonframeWindow = false, "features-moonframe-window",
        "features-moonframe-window-description";
    onboarding_tour: OnboardingTour = false, "features-onboarding-tour",
        "features-onboarding-tour-description";
    qa_menu: QaMenu = false, "features-qa-menu",
        "features-qa-menu-description";
    // Review services (Greptile, a self-hosted reviewer, or any compatible
    // server): findings in the chat's right pane. Was `greptile`.
    #[cfg(feature = "reviews")]
    review_services: ReviewServices = true, "features-review-services",
        "features-review-services-description";
    // Opt-in Rex terminal server backend and session-tree projection (`sheprd-rex`).
    #[cfg(feature = "rex")]
    rex: Rex = false, "features-rex",
        "features-rex-description";
    sidebar_hover_menu: SidebarHoverMenu = false, "features-sidebar-hover-menu",
        "features-sidebar-hover-menu-description";
    virtual_pods: VirtualPods = false, "features-virtual-pods",
        "features-virtual-pods-description";
    // keep-sorted end
}

/// `[features]` keys renamed since they shipped: `(old, new)`.
const RENAMED: &[(&str, &str)] = &[("greptile", "review_services")];

/// Moves each renamed `[features]` key to its new name, unless the file
/// already sets the new one, so a config written before the rename keeps
/// its choice.
pub(super) fn rename_legacy_keys(value: &mut toml::Value) {
    let Some(features) = value
        .get_mut("features")
        .and_then(toml::Value::as_table_mut)
    else {
        return;
    };
    for (old, new) in RENAMED {
        if let Some(choice) = features.remove(*old) {
            features.entry(*new).or_insert(choice);
        }
    }
}
