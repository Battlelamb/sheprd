//! The `[chat]` table: what chats started from the app run with.
//!
//! ```toml
//! [chat]
//! agents = ["pi"] # offer only these installed agents locally; left out, all of them
//! auto_accept = false # opt in to allow permission requests in attached chats
//! auto_convert = false
//! auto_rename_spaces = false
//! device_view = "button" # "button", "auto", or "off"
//! glide = true
//! launcher = "plus"
//! layout = "cards"
//! max_width = 800 # logical pixels; 0 uses the full available width
//! rail_starts_open = true # false keeps the right-hand pane closed until opened
//! pi_program = "pi" # the pi-family program a Pi chat starts: "pi", "pi-bolt", or "pig"
//! code_line_numbers = false
//! code_stripes = false
//! link_previews = true # fetch the social card of links an agent shares, for the rail
//! component_look = "auto" # or "quiet", "card", "tiles", "instrument" for every agent card
//! render_html = "always" # "always", "never", or "default" (a card)
//! usage_suggestions = true
//! wrap_code = false
//! wizz_shake = 30 # percent; 0 holds the chat still when an agent asks for attention
//! long_paste_as_file = true
//! long_paste_chars = 800
//! long_paste_lines = 11
//! long_message_as_file = true
//! long_message_chars = 2048
//! long_message_lines = 12
//!
//! [chat.env]
//! GH_HOST = "mycompany.ghe.com"
//! ANTHROPIC_BASE_URL = "https://llm.example.com"
//! ```
//!
//! `env` goes into the environment of the tab a chat starts in, on this
//! machine or an SSH host, so an agent reaches a company endpoint that the
//! pane's shell does not set up. Values sit in the config file as written,
//! so a token belongs in the shell or the agent's own sign-in instead.
//! `auto_convert` moves each terminal agent started after the window
//! connected into a chat once it has settled, as `chat convert` does; see
//! `chat::auto_convert`. Off, the default, agents stay in their terminals.
//! `launcher` picks where tab strips offer a one-click chat with each
//! installed agent. `layout` picks how a chat view draws its entries and composer. `glide`
//! scrolls smoothly to a streaming reply's new text; off, the default, the
//! view jumps to it as each chunk lands.
//!
//! `pi_program` picks which pi-family program a Pi chat starts: `pi` itself,
//! Pi-Bolt, or pig. The choice rides in each chat's environment, and a chat
//! falls back to the other programs when one is not installed.
//!
//! The code keys set how every code block starts out; each block's own
//! buttons still change that block alone. `wrap_code` wraps long lines,
//! `code_line_numbers` numbers them, and `code_stripes` alternates their
//! background. `render_html` picks how an agent's HTML fence starts:
//! `always` with the page loaded, `default` as a card that loads the page
//! on a click, `never` as code.
//!
//! `wizz_shake` sets how far a chat shakes when an agent's reply asks for
//! attention with `::wizz`, as a percentage of the widest shake. Zero keeps
//! the chat still; its dimming, and a paired phone's buzz, still come.
//!
//! The long-text keys each set a [`LongText`] rule, which a text meets with
//! at least its characters or at least its lines. `long_paste_*` attaches
//! such a paste into the composer as a `.txt` file; `long_message_*` shows
//! such a sent message in the transcript as a button that opens it.

mod agents;
mod html;
mod launcher;
mod look;
mod rail;

use std::collections::BTreeMap;

use serde::Deserialize;

pub use agents::ChatAgents;
pub(crate) use agents::{host_key, route_host_key};
pub use html::HtmlRender;
pub use launcher::ChatLauncher;
pub use look::ComponentLook;
pub use rail::ChatRailMode;
pub use sheprd_chat_protocol::PiProgram;

/// How desktop chats offer a live screen after detecting device commands.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DeviceView {
    #[default]
    Button,
    Auto,
    Off,
}

impl DeviceView {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Button => "button",
            Self::Auto => "auto",
            Self::Off => "off",
        }
    }
}

/// Variables kept, and the bytes their names and values take together, so
/// a `tab.create` request stays small.
pub(crate) const MAX_ENV: usize = 64;
pub(crate) const MAX_ENV_BYTES: usize = 16 * 1024;
/// The centered reading column, unless the user chooses full width with zero.
pub(crate) const DEFAULT_MAX_WIDTH: u16 = 800;
pub(crate) const MAX_WIDTH_RANGE: std::ops::RangeInclusive<u16> = 320..=4_000;
/// The characters and lines a [`LongText`] rule may ask for.
pub(crate) const LONG_TEXT_CHARS: std::ops::RangeInclusive<u32> = 1..=99_999;
pub(crate) const LONG_TEXT_LINES: std::ops::RangeInclusive<u32> = 1..=999;
/// The strongest wizz shake, in percent; a larger value is refused.
pub(crate) const MAX_WIZZ_SHAKE: u8 = 100;
/// A nudge that reads at a glance without throwing the text around.
pub(crate) const DEFAULT_WIZZ_SHAKE: u8 = 30;
/// Names the app sets itself, which the table may not replace.
const RESERVED: [&str; 4] = [
    sheprd_chat_protocol::EndpointId::CREATOR_ENV,
    sheprd_chat_protocol::EndpointId::TASK_ENV,
    crate::chat::PROGRAM_ENV,
    sheprd_chat_protocol::PI_PROGRAM_ENV,
];

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct ChatConfig {
    /// Show persistent in-window modals, runbooks, diffs, and spotlights triggered by agents.
    pub agent_modals: bool,
    /// The installed agents local chats are offered with.
    pub agents: ChatAgents,
    /// Per-host chat agent allowlists for remote hosts, keyed by machine route
    /// (e.g. `"ssh:dev-box"`). Hosts absent here offer every installed agent.
    pub host_agents: BTreeMap<String, ChatAgents>,
    pub auto_accept: bool,
    /// Newly started terminal agents move into chats once settled.
    pub auto_convert: bool,
    /// Automatically rename unnamed spaces in the background after an agent round trip
    /// (waiting up to 3 round trips when context is not yet sufficient).
    pub auto_rename_spaces: bool,
    /// Code blocks number their lines unless a block's own button says otherwise.
    pub code_line_numbers: bool,
    /// Code blocks alternate their lines' background.
    pub code_stripes: bool,
    /// The rail's Shared here fetches the social card (`og:image`) of the
    /// links a chat shares, from public sites only.
    pub link_previews: bool,
    /// Which look the cards agents draw in messages take.
    pub component_look: ComponentLook,
    pub device_view: DeviceView,
    pub env: BTreeMap<String, String>,
    pub glide: bool,
    /// Allow urgent agent alerts (such as YubiKey prompts) to float above all apps and Spaces.
    pub global_modals: bool,
    /// Play message effects and offer replay controls in desktop chats.
    pub message_effects: bool,
    pub launcher: ChatLauncher,
    pub layout: ChatLayoutMode,
    /// Maximum reading-column width in logical pixels; zero uses all available space.
    #[serde(deserialize_with = "deserialize_max_width")]
    pub max_width: u16,
    /// Explicit transcript sidecars. Never starts or replaces the pane's agent.
    pub mirrors: Vec<TranscriptMirror>,
    /// Which pi-family program a Pi chat starts; `pi`, Pi-Bolt, or pig.
    pub pi_program: PiProgram,
    /// Show the floating always-on-top Dynamic Progress Pill during long agent runs.
    pub progress_pill: bool,
    /// What draws the right-hand pane beside a native ACP chat (`"luau"`, `"classic"`, or a mod name).
    pub rail: ChatRailMode,
    /// Whether a chat's right-hand pane starts open; false keeps it closed
    /// until its header button opens it.
    pub rail_starts_open: bool,
    /// Show running Codex/Claude conversations over their existing terminal.
    /// Discovery is opt-in and never starts or resumes an agent.
    pub render_existing: bool,
    /// How an agent's HTML fence starts out.
    pub render_html: HtmlRender,
    /// Use plan usage to pick a new chat's agent and suggest switches in the composer.
    pub usage_suggestions: bool,
    /// Code blocks wrap long lines unless a block's own button says otherwise.
    pub wrap_code: bool,
    /// How far a `::wizz` shakes the chat, in percent of the widest shake.
    #[serde(deserialize_with = "deserialize_wizz_shake")]
    pub wizz_shake: u8,
    /// A long paste attaches as a `.txt` file; see [`Self::long_paste`].
    pub long_paste_as_file: bool,
    #[serde(deserialize_with = "deserialize_long_chars")]
    pub long_paste_chars: u32,
    #[serde(deserialize_with = "deserialize_long_lines")]
    pub long_paste_lines: u32,
    /// A long sent message shows as a file; see [`Self::long_message`].
    pub long_message_as_file: bool,
    #[serde(deserialize_with = "deserialize_long_chars")]
    pub long_message_chars: u32,
    #[serde(deserialize_with = "deserialize_long_lines")]
    pub long_message_lines: u32,
}

/// When a text counts as long: at least `chars` characters, or at least
/// `lines` lines, as [`str::lines`] counts them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LongText {
    pub chars: u32,
    pub lines: u32,
}

impl LongText {
    pub fn matches(self, text: &str) -> bool {
        // A rule of zero, which config validation refuses, matches everything.
        self.lines == 0
            || text.lines().nth(self.lines as usize - 1).is_some()
            || self.chars == 0
            || text.chars().nth(self.chars as usize - 1).is_some()
    }
}

impl Default for ChatConfig {
    fn default() -> Self {
        Self {
            agent_modals: true,
            agents: ChatAgents::default(),
            host_agents: BTreeMap::new(),
            auto_accept: false,
            auto_convert: false,
            auto_rename_spaces: false,
            code_line_numbers: false,
            code_stripes: false,
            link_previews: true,
            component_look: ComponentLook::default(),
            device_view: DeviceView::default(),
            env: BTreeMap::new(),
            glide: false,
            global_modals: true,
            message_effects: true,
            launcher: ChatLauncher::default(),
            layout: ChatLayoutMode::default(),
            max_width: DEFAULT_MAX_WIDTH,
            mirrors: Vec::new(),
            pi_program: PiProgram::default(),
            progress_pill: true,
            rail: ChatRailMode::default(),
            rail_starts_open: true,
            render_existing: false,
            render_html: HtmlRender::default(),
            usage_suggestions: true,
            wrap_code: false,
            wizz_shake: DEFAULT_WIZZ_SHAKE,
            long_paste_as_file: true,
            long_paste_chars: 800,
            long_paste_lines: 11,
            long_message_as_file: true,
            long_message_chars: 2048,
            long_message_lines: 12,
        }
    }
}

impl ChatConfig {
    /// The agent allowlist for `host`: `None` selects this machine (`[chat]
    /// agents`); `Some(key)` selects a remote host (`[chat.host_agents]`),
    /// defaulting to every agent installed there.
    pub fn agents_for_host(&self, host: Option<&str>) -> &ChatAgents {
        match host {
            None => &self.agents,
            Some(key) => self.host_agents.get(key).unwrap_or(&ChatAgents::All),
        }
    }

    /// The rule a paste into the composer must meet to attach as a file,
    /// or `None` when pastes always go in as text.
    pub fn long_paste(&self) -> Option<LongText> {
        self.long_paste_as_file.then_some(LongText {
            chars: self.long_paste_chars,
            lines: self.long_paste_lines,
        })
    }

    /// The rule a sent message must meet to show as a file, or `None` when
    /// messages always show as text.
    pub fn long_message(&self) -> Option<LongText> {
        self.long_message_as_file.then_some(LongText {
            chars: self.long_message_chars,
            lines: self.long_message_lines,
        })
    }
}

fn deserialize_long_chars<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u32, D::Error> {
    let chars = u32::deserialize(deserializer)?;
    check_long_text(&LONG_TEXT_CHARS, chars).map_err(serde::de::Error::custom)?;
    Ok(chars)
}

fn deserialize_long_lines<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u32, D::Error> {
    let lines = u32::deserialize(deserializer)?;
    check_long_text(&LONG_TEXT_LINES, lines).map_err(serde::de::Error::custom)?;
    Ok(lines)
}

pub(super) fn check_long_text(
    range: &std::ops::RangeInclusive<u32>,
    value: u32,
) -> crate::Result<()> {
    if range.contains(&value) {
        Ok(())
    } else {
        Err(super::Error::InvalidLongText.into())
    }
}

fn deserialize_max_width<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u16, D::Error> {
    let width = u16::deserialize(deserializer)?;
    check_max_width(width).map_err(serde::de::Error::custom)?;
    Ok(width)
}

pub(super) fn check_max_width(width: u16) -> crate::Result<()> {
    if width == 0 || MAX_WIDTH_RANGE.contains(&width) {
        Ok(())
    } else {
        Err(super::Error::InvalidChatWidth.into())
    }
}

fn deserialize_wizz_shake<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u8, D::Error> {
    let shake = u8::try_from(u64::deserialize(deserializer)?).unwrap_or(u8::MAX);
    check_wizz_shake(shake).map_err(serde::de::Error::custom)?;
    Ok(shake)
}

pub(super) fn check_wizz_shake(shake: u8) -> crate::Result<()> {
    if shake <= MAX_WIZZ_SHAKE {
        Ok(())
    } else {
        Err(super::Error::InvalidWizzShake.into())
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TranscriptMirror {
    pub pane: String,
    pub endpoint: String,
    /// Omit for a local daemon; otherwise the exact saved SSH target.
    pub host: Option<String>,
}

/// Declares each layout once: its variant, the config value that selects
/// it, and how the app titles it, in the order switchers list them.
macro_rules! chat_layouts {
    ($($(#[$doc:meta])* $variant:ident => $name:literal, $label:literal;)+) => {
        /// How a chat view draws its entries and composer. Each one is a
        /// `chat::view::layout::ChatLayout`; what a chat does is the same in
        /// all.
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
        pub enum ChatLayoutMode {
            $($(#[$doc])* $variant,)+
        }

        impl ChatLayoutMode {
            /// Every layout, in the order switchers list them.
            pub const ALL: &'static [Self] = &[$(Self::$variant,)+];

            /// `ALL`'s names, for errors that list what a config may say.
            const NAMES: &'static [&'static str] = &[$($name,)+];

            /// The config value that selects it.
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $name,)+
                }
            }

            /// How the app titles it.
            pub fn label(self) -> String {
                crate::i18n::message(self.message(), &[])
            }

            /// The message naming it.
            pub const fn message(self) -> &'static str {
                match self {
                    $(Self::$variant => $label,)+
                }
            }
        }
    };
}

chat_layouts! {
    /// Entries on a line down the left, an avatar where the speaker
    /// changes, and the settings inside the composer's card.
    #[default]
    Timeline => "timeline", "chat-layout-timeline";
    /// The user's messages in bubbles on the right and the agent's as
    /// plain text, with the settings under the composer, like Claude's app.
    Bubbles => "bubbles", "chat-layout-bubbles";
    /// The terminal's font throughout, prompts marked `›`, the agent and
    /// its tools `⏺`, and a status line under the prompt, like Claude
    /// Code's own screen.
    Terminal => "terminal", "chat-layout-terminal";
    /// Each prompt as a heading with an accent bar, the reply as prose
    /// under it, and a quiet rule closing each turn.
    Document => "document", "chat-layout-document";
    /// Each turn in one card: the prompt on top, the reply under a
    /// hairline, how it ended at its foot.
    Cards => "cards", "chat-layout-cards";
    /// Blue bubbles on the right for the user, gray ones on the left for
    /// the agent, each run ending in a tail, like Apple's Messages.
    IMessage => "imessage", "chat-layout-imessage";
    /// One column at a book's measure: prompts and steps as quiet notes
    /// hung from a gutter mark, the agent's prose in full ink, and earlier
    /// turns muted until pointed at, like iA Writer.
    IA => "ia", "chat-layout-ia";
    /// The terminal's font, prompts and open tool calls as tinted blocks
    /// behind a bar, finished calls folded to one line, and a status row
    /// under the composer, like OpenCode's own screen.
    OpenCode => "opencode", "chat-layout-opencode";
}

impl ChatLayoutMode {
    /// The layout after this one, for a switcher that steps through them.
    pub(crate) fn next(self) -> Self {
        let index = Self::ALL.iter().position(|&mode| mode == self).unwrap_or(0);
        Self::ALL[(index + 1) % Self::ALL.len()]
    }
}

impl<'de> Deserialize<'de> for ChatLayoutMode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        // `pill` was offered by builds before it was retired; a config that
        // saved it opens in its closest layout rather than failing to load.
        if name == "pill" {
            return Ok(Self::Bubbles);
        }
        Self::ALL
            .iter()
            .copied()
            .find(|mode| mode.name() == name)
            .ok_or_else(|| serde::de::Error::unknown_variant(&name, Self::NAMES))
    }
}

impl ChatConfig {
    /// Refuses a table a tab's environment cannot take.
    pub(super) fn check(&self) -> Result<(), crate::chat::Error> {
        check_env(&self.env)?;
        if self.mirrors.len() > 16
            || self.mirrors.iter().any(|mirror| {
                mirror.pane.is_empty()
                    || mirror.pane.len() > 256
                    || mirror
                        .endpoint
                        .parse::<sheprd_chat_protocol::EndpointId>()
                        .is_err()
                    || mirror
                        .host
                        .as_ref()
                        .is_some_and(|host| host.is_empty() || host.len() > 1024)
            })
        {
            return Err(crate::chat::Error::MirrorConfig);
        }
        Ok(())
    }
}

/// Every name a valid variable name and not one the app sets, every value
/// free of NUL, and the whole within [`MAX_ENV`] and [`MAX_ENV_BYTES`].
pub(crate) fn check_env(env: &BTreeMap<String, String>) -> Result<(), crate::chat::Error> {
    use crate::chat::Error;
    if env.len() > MAX_ENV {
        return Err(Error::EnvironmentSize);
    }
    let bytes: usize = env
        .iter()
        .map(|(name, value)| name.len() + value.len())
        .sum();
    if bytes > MAX_ENV_BYTES {
        return Err(Error::EnvironmentSize);
    }
    for (name, value) in env {
        let valid = name
            .chars()
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
            && name
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_');
        if !valid || RESERVED.contains(&name.as_str()) || value.contains('\0') {
            return Err(Error::EnvironmentName { name: name.clone() });
        }
    }
    Ok(())
}

/// The table as the Settings field shows it: `NAME=value` pairs separated
/// by spaces, a value with spaces or quotes in double quotes.
pub(crate) fn env_text(env: &BTreeMap<String, String>) -> String {
    env.iter()
        .map(|(name, value)| {
            if value.is_empty() || value.contains([' ', '"', '\\', '\t']) {
                let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
                format!("{name}=\"{escaped}\"")
            } else {
                format!("{name}={value}")
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The pairs the Settings field holds, or `None` when one is malformed.
pub(crate) fn parse_env(text: &str) -> Option<BTreeMap<String, String>> {
    let mut env = BTreeMap::new();
    let mut chars = text.chars().peekable();
    loop {
        while chars.next_if(|ch| ch.is_whitespace()).is_some() {}
        if chars.peek().is_none() {
            break;
        }
        let mut name = String::new();
        while let Some(ch) = chars.next_if(|ch| *ch != '=' && !ch.is_whitespace()) {
            name.push(ch);
        }
        chars.next_if_eq(&'=')?;
        let mut value = String::new();
        if chars.next_if_eq(&'"').is_some() {
            loop {
                match chars.next()? {
                    '"' => break,
                    '\\' => value.push(chars.next()?),
                    ch => value.push(ch),
                }
            }
            if chars.peek().is_some_and(|ch| !ch.is_whitespace()) {
                return None;
            }
        } else {
            while let Some(ch) = chars.next_if(|ch| !ch.is_whitespace()) {
                value.push(ch);
            }
        }
        env.insert(name, value);
    }
    check_env(&env).ok().map(|()| env)
}

#[cfg(test)]
mod tests;
