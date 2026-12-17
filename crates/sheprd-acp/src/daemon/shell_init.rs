//! Opt-in shell integration snippets emitting OSC 7 (`cwd`) and OSC 133
//! (semantic prompt boundaries) for PowerShell, Bash (including Git Bash),
//! Zsh, and Fish.
//!
//! Pure and platform-independent so every shell script is unit-tested on CI.

use std::fmt;

/// Supported shells for `sheprd-acp daemon shell-init <SHELL>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShellKind {
    Bash,
    Fish,
    PowerShell,
    Zsh,
}

impl ShellKind {
    pub(crate) const NAMES: &'static str = "powershell|bash|zsh|fish";

    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "powershell" | "pwsh" => Some(Self::PowerShell),
            "bash" => Some(Self::Bash),
            "zsh" => Some(Self::Zsh),
            "fish" => Some(Self::Fish),
            _ => None,
        }
    }
}

impl fmt::Display for ShellKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PowerShell => f.write_str("powershell"),
            Self::Bash => f.write_str("bash"),
            Self::Zsh => f.write_str("zsh"),
            Self::Fish => f.write_str("fish"),
        }
    }
}

/// Returns the opt-in shell integration script for `shell`.
pub(crate) fn render(shell: ShellKind) -> &'static str {
    match shell {
        ShellKind::PowerShell => POWERSHELL_INIT,
        ShellKind::Bash => BASH_INIT,
        ShellKind::Zsh => ZSH_INIT,
        ShellKind::Fish => FISH_INIT,
    }
}

const POWERSHELL_INIT: &str = r#"# Sheprd native daemon shell integration for PowerShell (5.1 and 7+/pwsh).
# Add to your $PROFILE:
#   Invoke-Expression (& sheprd-acp daemon shell-init powershell | Out-String)

if (-not $global:__SheprdShellInitLoaded) {
    $global:__SheprdShellInitLoaded = $true
    $global:__SheprdPromptSeen = $false
    $global:__SheprdOriginalPrompt = $function:prompt

    function global:__Sheprd_FormatOsc7 {
        $loc = $executionContext.SessionState.Path.CurrentLocation
        if ($loc.Provider.Name -ne 'FileSystem') {
            return ''
        }
        $providerPath = $loc.ProviderPath -replace '\\', '/'
        $segments = $providerPath.Split('/')
        $encoded = ($segments | ForEach-Object {
            if ($_ -match '^[A-Za-z]:$') { $_ } else { [System.Uri]::EscapeDataString($_) }
        }) -join '/'
        if (-not $encoded.StartsWith('/')) {
            $encoded = "/$encoded"
        }
        $hostName = if ($env:COMPUTERNAME) { $env:COMPUTERNAME } else { 'localhost' }
        $esc = [char]27
        $bel = [char]7
        return "${esc}]7;file://${hostName}${encoded}${bel}"
    }

    function global:prompt {
        $lastSuccess = $?
        $lastExit = $global:LASTEXITCODE
        $esc = [char]27
        $bel = [char]7
        $seq = ''
        if ($global:__SheprdPromptSeen) {
            $code = if ($lastSuccess) { 0 } elseif ($null -ne $lastExit -and $lastExit -ne 0) { $lastExit } else { 1 }
            $seq += "${esc}]133;D;${code}${bel}"
        } else {
            $global:__SheprdPromptSeen = $true
        }
        $seq += __Sheprd_FormatOsc7
        $seq += "${esc}]133;A${bel}"
        $body = if ($global:__SheprdOriginalPrompt) {
            & $global:__SheprdOriginalPrompt
        } else {
            "PS $($executionContext.SessionState.Path.CurrentLocation)$('>' * ($nestedPromptLevel + 1)) "
        }
        $global:LASTEXITCODE = $lastExit
        return "${seq}${body}${esc}]133;B${bel}"
    }

    if (Get-Module -Name PSReadLine -ErrorAction SilentlyContinue) {
        Set-PSReadLineKeyHandler -Chord Enter -ScriptBlock {
            [Console]::Write("$([char]27)]133;C$([char]7)")
            [Microsoft.PowerShell.PSConsoleReadLine]::AcceptLine()
        }
    }
}
"#;

const BASH_INIT: &str = r#"# Sheprd native daemon shell integration for Bash (Linux, macOS, and Git Bash on Windows).
# Add to your ~/.bashrc:
#   eval "$(sheprd-acp daemon shell-init bash)"

if [[ -z "${__SHEPRD_SHELL_INIT:-}" ]]; then
    __SHEPRD_SHELL_INIT=1
    __SHEPRD_PROMPT_SEEN=0

    __sheprd_urlencode() {
        local raw="$1" out="" i ch hex
        local LC_ALL=C
        for (( i = 0; i < ${#raw}; i++ )); do
            ch="${raw:i:1}"
            case "$ch" in
                [a-zA-Z0-9.~_:/-]) out+="$ch" ;;
                *) printf -v hex '%%%02X' "'$ch"; out+="$hex" ;;
            esac
        done
        printf '%s' "$out"
    }

    __sheprd_emit_osc7() {
        local dir="$PWD"
        if command -v cygpath >/dev/null 2>&1; then
            dir="$(cygpath -m "$PWD")"
        fi
        local encoded
        encoded="$(__sheprd_urlencode "$dir")"
        [[ "$encoded" == /* ]] || encoded="/$encoded"
        local host="${HOSTNAME:-${COMPUTERNAME:-localhost}}"
        printf '\033]7;file://%s%s\007' "$host" "$encoded"
    }

    __sheprd_prompt_command() {
        local status=$?
        if [[ "$__SHEPRD_PROMPT_SEEN" -eq 1 ]]; then
            printf '\033]133;D;%d\007' "$status"
        else
            __SHEPRD_PROMPT_SEEN=1
        fi
        __sheprd_emit_osc7
        printf '\033]133;A\007'
        return "$status"
    }

    if [[ -n "${PROMPT_COMMAND:-}" ]]; then
        PROMPT_COMMAND="__sheprd_prompt_command; ${PROMPT_COMMAND}"
    else
        PROMPT_COMMAND="__sheprd_prompt_command"
    fi

    if [[ "${PS1:-}" != *'133;B'* ]]; then
        PS1="${PS1}\[\033]133;B\007\]"
    fi
    if [[ "${PS0:-}" != *'133;C'* ]]; then
        PS0="\[\033]133;C\007\]${PS0:-}"
    fi
fi
"#;

const ZSH_INIT: &str = r#"# Sheprd native daemon shell integration for Zsh.
# Add to your ~/.zshrc:
#   eval "$(sheprd-acp daemon shell-init zsh)"

if [[ -z "${__SHEPRD_SHELL_INIT:-}" ]]; then
    __SHEPRD_SHELL_INIT=1
    __SHEPRD_PROMPT_SEEN=0
    autoload -Uz add-zsh-hook

    __sheprd_urlencode() {
        local raw="$1" out="" i ch
        local LC_ALL=C
        for (( i = 1; i <= ${#raw}; i++ )); do
            ch="${raw[i]}"
            case "$ch" in
                [a-zA-Z0-9.~_:/-]) out+="$ch" ;;
                *) out+="$(printf '%%%02X' "'$ch")" ;;
            esac
        done
        print -rn -- "$out"
    }

    __sheprd_precmd() {
        local exit_code=$?
        if (( __SHEPRD_PROMPT_SEEN )); then
            print -Pn "\e]133;D;${exit_code}\a"
        else
            __SHEPRD_PROMPT_SEEN=1
        fi
        local encoded="$(__sheprd_urlencode "$PWD")"
        print -rn -- $'\e]7;file://'"${HOST:-localhost}${encoded}"$'\a'
        print -rn -- $'\e]133;A\a'
    }

    __sheprd_preexec() {
        print -rn -- $'\e]133;C\a'
    }

    add-zsh-hook precmd __sheprd_precmd
    add-zsh-hook preexec __sheprd_preexec
    if [[ "${PROMPT:-}" != *'133;B'* ]]; then
        PROMPT="${PROMPT}%{\e]133;B\a%}"
    fi
fi
"#;

const FISH_INIT: &str = r#"# Sheprd native daemon shell integration for Fish.
# Add to your ~/.config/fish/config.fish:
#   sheprd-acp daemon shell-init fish | source

if not set -q __sheprd_shell_init
    set -g __sheprd_shell_init 1
    set -g __sheprd_prompt_seen 0

    function __sheprd_on_prompt --on-event fish_prompt
        set -l last_status $status
        if test "$__sheprd_prompt_seen" = 1
            printf '\033]133;D;%d\007' $last_status
        else
            set -g __sheprd_prompt_seen 1
        end
        set -l encoded (string escape --style=url -- $PWD | string replace -a '%2F' '/')
        printf '\033]7;file://%s%s\007' (hostname) "$encoded"
        printf '\033]133;A\007'
    end

    function __sheprd_on_postprompt --on-event fish_postprompt
        printf '\033]133;B\007'
    end

    function __sheprd_on_preexec --on-event fish_preexec
        printf '\033]133;C\007'
    end
end
"#;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn shell_kind_parses_all_supported_names_case_insensitively() {
        assert_eq!(ShellKind::parse("powershell"), Some(ShellKind::PowerShell));
        assert_eq!(ShellKind::parse("pwsh"), Some(ShellKind::PowerShell));
        assert_eq!(ShellKind::parse("PWSH"), Some(ShellKind::PowerShell));
        assert_eq!(ShellKind::parse("bash"), Some(ShellKind::Bash));
        assert_eq!(ShellKind::parse("zsh"), Some(ShellKind::Zsh));
        assert_eq!(ShellKind::parse("fish"), Some(ShellKind::Fish));
        assert_eq!(ShellKind::parse("cmd"), None);
        assert_eq!(ShellKind::parse(""), None);
    }

    #[test]
    fn every_shell_snippet_emits_osc7_and_osc133_markers() {
        for shell in [
            ShellKind::PowerShell,
            ShellKind::Bash,
            ShellKind::Zsh,
            ShellKind::Fish,
        ] {
            let script = render(shell);
            assert!(
                script.contains("7;file://"),
                "{shell} snippet must emit OSC 7 file:// URI"
            );
            assert!(
                script.contains("133;A"),
                "{shell} snippet must emit OSC 133;A"
            );
            assert!(
                script.contains("133;B"),
                "{shell} snippet must emit OSC 133;B"
            );
            assert!(
                script.contains("133;C"),
                "{shell} snippet must emit OSC 133;C"
            );
            assert!(
                script.contains("133;D"),
                "{shell} snippet must emit OSC 133;D"
            );
        }
    }

    #[test]
    fn powershell_snippet_is_compatible_with_powershell_5_and_preserves_existing_prompt() {
        let ps = render(ShellKind::PowerShell);
        assert!(ps.contains("[char]27"));
        assert!(ps.contains("[char]7"));
        assert!(ps.contains("$global:__SheprdOriginalPrompt"));
        assert!(ps.contains("EscapeDataString"));
        // Avoid PowerShell 6+ only `` `e `` escape so Windows PowerShell 5.1 works.
        assert!(!ps.contains("`e"));
    }

    #[test]
    fn bash_snippet_handles_git_bash_cygpath_and_preserves_prompt_command() {
        let bash = render(ShellKind::Bash);
        assert!(bash.contains("cygpath -m"));
        assert!(bash.contains("PROMPT_COMMAND"));
        assert!(bash.contains("__SHEPRD_SHELL_INIT"));
    }

    #[test]
    fn zsh_snippet_avoids_readonly_status_parameter() {
        let zsh = render(ShellKind::Zsh);
        assert!(!zsh.contains("local status="));
        assert!(zsh.contains("local exit_code=$?"));
        assert!(zsh.contains("133;D;${exit_code}"));
    }
}
