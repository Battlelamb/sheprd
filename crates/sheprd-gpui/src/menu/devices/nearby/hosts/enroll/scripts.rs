//! POSIX shell script builders run on the connected peer to inspect and enroll
//! a discovered target host over SSH.

use super::EnrollService;
use crate::menu::devices::nearby::hosts::target_relay_id;
use sheprd_client::{relay_host, shell_quote};

/// Wraps `target_script` in a peer-side SSH hop to `target`, using the peer's
/// `relay-connect` when `target` is itself a relay host.
fn hop_ssh_script(target: &str, target_script: &str) -> String {
    let remote_cmd = format!("/bin/sh -c {}", shell_quote(target_script));
    let q_target = shell_quote(target);
    let q_cmd = shell_quote(&remote_cmd);
    // i18n: data
    let ssh_agent_setup = "\
if [ -z \"${SSH_AUTH_SOCK:-}\" ] && command -v launchctl >/dev/null 2>&1; then
  sock=$(launchctl getenv SSH_AUTH_SOCK 2>/dev/null || true)
  if [ -n \"$sock\" ] && [ -S \"$sock\" ]; then SSH_AUTH_SOCK=\"$sock\"; export SSH_AUTH_SOCK; fi
fi
";
    if relay_host::is_relay_target(target) {
        let find = crate::remote::program::find_program!();
        format!(
            // i18n: data
            "{ssh_agent_setup}{find}\
if [ -z \"$program\" ] || [ ! -x \"$program\" ]; then
  cat >/dev/null
  printf '{{\"error\":\"peer_no_program\"}}\\n'
  exit 0
fi
root=\"${{XDG_STATE_HOME:-$HOME/.local/state}}\"
state=\"$root/sheprd/app\"
if [ ! -d \"$state\" ] && [ -d \"$root/herdr/gpui\" ]; then state=\"$root/herdr/gpui\"; fi
state=\"$state/remote\"
case \"$program$state\" in *'\"'*|*'$'*|*'`'*|*'\\'*|*'%'*)
  cat >/dev/null
  printf '{{\"error\":\"peer_no_program\"}}\\n'
  exit 0
  ;;
esac
errfile=$(mktemp)
if ssh -T -a -o BatchMode=yes \
  -o \"ProxyCommand=\\\"$program\\\" relay-connect --state-dir \\\"$state\\\" %h\" \
  -o \"IdentityFile=\\\"$state/desktop/id_ed25519\\\"\" \
  -o IdentitiesOnly=yes \
  -o IdentityAgent=none \
  -o AddKeysToAgent=no \
  -o \"UserKnownHostsFile=\\\"$state/desktop/known_hosts.d/%h\\\"\" \
  -o GlobalKnownHostsFile=/dev/null \
  -o StrictHostKeyChecking=yes \
  -o CheckHostIP=no \
  -o ProxyJump=none \
  -o ConnectTimeout=15 \
  -o ControlPersist=no \
  -- {q_target} {q_cmd} 2>\"$errfile\"; then
  rm -f \"$errfile\"
  exit 0
fi
err=$(head -c 512 \"$errfile\" | tr '\\r\\n\"\\\\' '    ')
rm -f \"$errfile\"
cat >/dev/null
printf '{{\"error\":\"ssh\",\"message\":\"%s\"}}\\n' \"$err\"
"
        )
    } else {
        format!(
            // i18n: data
            "{ssh_agent_setup}\
errfile=$(mktemp)
if ssh -T -a -o BatchMode=yes \
  -o ConnectTimeout=10 \
  -o StrictHostKeyChecking=yes \
  -- {q_target} {q_cmd} 2>\"$errfile\"; then
  rm -f \"$errfile\"
  exit 0
fi
err=$(head -c 512 \"$errfile\" | tr '\\r\\n\"\\\\' '    ')
rm -f \"$errfile\"
cat >/dev/null
printf '{{\"error\":\"ssh\",\"message\":\"%s\"}}\\n' \"$err\"
"
        )
    }
}

/// Phase 1 read-only inspection script run on the peer: reads only the target's
/// SSH host keys, user, hostname, installed daemon/agent capabilities, and (if
/// an agent state already exists on disk) the agent's route so Phase 2 selects
/// the service that owns the requested route. Modifies nothing and carries no
/// tokens or keys.
pub(in crate::menu::devices::nearby::hosts) fn hop_inspect_script(target: &str) -> String {
    let find = crate::remote::program::find_program!();
    let target_script = format!(
        // i18n: data
        "{find}\
daemon=\"none\"
if [ -n \"$program\" ] && [ -x \"$program\" ]; then
  usage=$(\"$program\" --help 2>&1 || true)
  case \"$usage\" in
    *'desktop-enroll'*) daemon=\"ready\" ;;
    *) daemon=\"outdated\" ;;
  esac
fi
agent_state=\"none\"
agent_route=\"\"
agent=\"$HOME/.local/bin/sheprd-relay-agent\"
if [ ! -x \"$agent\" ]; then
  agent=$(command -v sheprd-relay-agent || true)
fi
if [ -n \"$agent\" ] && [ -x \"$agent\" ]; then
  agent_usage=$(\"$agent\" --help 2>&1 || true)
  case \"$agent_usage\" in
    *'--ssh-key'*'--json'*) agent_state=\"ready\" ;;
    *) agent_state=\"outdated\" ;;
  esac
  for d in \"${{XDG_STATE_HOME:-$HOME/.local/state}}/sheprd-relay-agent\" \"$HOME/Library/Application Support/sheprd-relay-agent\"; do
    if [ -f \"$d/keys.bin\" ]; then
      st=$(\"$agent\" status --json 2>/dev/null || true)
      agent_route=$(printf '%s' \"$st\" | sed -n 's/.*\"route\"[[:space:]]*:[[:space:]]*\"\\([^\"]*\\)\".*/\\1/p' | head -n 1 | tr '\\r\\n\"\\\\' '    ')
      break
    fi
  done
fi
if [ \"$daemon\" = \"none\" ] && [ \"$agent_state\" = \"none\" ]; then
  printf '{{\"error\":\"no_relay\"}}\\n'
  exit 0
fi
if [ \"$daemon\" != \"ready\" ] && [ \"$agent_state\" != \"ready\" ]; then
  printf '{{\"error\":\"outdated\"}}\\n'
  exit 0
fi
user=$( (id -un 2>/dev/null || printf '%s' \"${{USER:-}}\") | tr '\\r\\n\"\\\\' '    ')
host=$( (hostname -s 2>/dev/null || hostname 2>/dev/null || true) | tr '\\r\\n\"\\\\' '    ')
keys=\"\"
for f in /etc/ssh/ssh_host_ed25519_key.pub /etc/ssh/ssh_host_ecdsa_key.pub /etc/ssh/ssh_host_rsa_key.pub; do
  if [ -r \"$f\" ]; then
    line=$(head -n 1 \"$f\" 2>/dev/null | awk '{{if (NF >= 2) print $1 \" \" $2}}' | tr '\\r\\n\"\\\\' '    ')
    if [ -n \"$line\" ]; then
      if [ -n \"$keys\" ]; then keys=\"$keys,\"; fi
      keys=\"$keys\\\"$line\\\"\"
    fi
  fi
done
printf '{{\"daemon\":\"%s\",\"agent\":\"%s\",\"agent_route\":\"%s\",\"user\":\"%s\",\"computer\":\"%s\",\"host_keys\":[%s]}}\\n' \"$daemon\" \"$agent_state\" \"$agent_route\" \"$user\" \"$host\" \"$keys\"
"
    );
    hop_ssh_script(target, &target_script)
}

/// Phase 2 script run on the peer after out-of-band fingerprint confirmation:
/// enrolls this desktop into the service (`service`) selected in Phase 1.
pub(in crate::menu::devices::nearby::hosts) fn hop_enroll_script(
    target: &str,
    service: EnrollService,
    dial: &str,
    tunnel: &str,
    ssh_key: &str,
    label: &str,
) -> String {
    let allow_agent_fallback =
        service == EnrollService::Daemon && target_relay_id(target).is_none();
    let target_script =
        target_enroll_script(service, allow_agent_fallback, dial, tunnel, ssh_key, label);
    hop_ssh_script(target, &target_script)
}

/// Script executed on the target host (`studio`): runs the service that owns
/// the requested route (`sheprd-remote-control desktop-enroll` for
/// [`EnrollService::Daemon`], or `sheprd-relay-agent authorize --ssh-key --json`
/// for [`EnrollService::Agent`]). For direct-SSH targets where the daemon
/// listens on no relay, `allow_agent_fallback` falls back to `sheprd-relay-agent`.
fn target_enroll_script(
    service: EnrollService,
    allow_agent_fallback: bool,
    dial: &str,
    tunnel: &str,
    ssh_key: &str,
    label: &str,
) -> String {
    let q_dial = shell_quote(dial);
    let q_tunnel = shell_quote(tunnel);
    let q_label = shell_quote(label);
    let q_ssh_key = shell_quote(ssh_key);
    let agent_block = format!(
        // i18n: data
        "agent=\"$HOME/.local/bin/sheprd-relay-agent\"
if [ ! -x \"$agent\" ]; then
  agent=$(command -v sheprd-relay-agent || true)
fi
if [ -n \"$agent\" ] && [ -x \"$agent\" ]; then
  usage=$(\"$agent\" --help 2>&1 || true)
  case \"$usage\" in
    *'--ssh-key'*'--json'*)
      errfile=$(mktemp)
      if out=$(\"$agent\" authorize {q_dial} {q_tunnel} {q_label} --ssh-key {q_ssh_key} --json 2>\"$errfile\"); then
        rm -f \"$errfile\"
        printf '%s\\n' \"$out\"
        exit 0
      fi
      err=$(head -c 512 \"$errfile\" | tr '\\r\\n\"\\\\' '    ')
      rm -f \"$errfile\"
      printf '{{\"error\":\"agent_authorize\",\"message\":\"%s\"}}\\n' \"$err\"
      exit 0
      ;;
    *)
      printf '{{\"error\":\"outdated\"}}\\n'
      exit 0
      ;;
  esac
fi
printf '{{\"error\":\"no_relay\"}}\\n'
exit 0
"
    );
    if service == EnrollService::Agent {
        // i18n: data
        return format!("cat >/dev/null\n{agent_block}");
    }
    let find = crate::remote::program::find_program!();
    let fallback = if allow_agent_fallback {
        format!(
            // i18n: data
            "case \"$err\" in *'listens on no relay'*) {agent_block} ;; esac\n\
             printf '{{\"error\":\"daemon\",\"message\":\"%s\"}}\\n' \"$err\"\n\
             exit 0\n"
        )
    } else {
        // i18n: data
        "printf '{\"error\":\"daemon\",\"message\":\"%s\"}\\n' \"$err\"\nexit 0\n".to_owned()
    };
    format!(
        // i18n: data
        "{find}\
if [ -n \"$program\" ] && [ -x \"$program\" ]; then
  usage=$(\"$program\" --help 2>&1 || true)
  case \"$usage\" in
    *'desktop-enroll'*)
      errfile=$(mktemp)
      if out=$(\"$program\" desktop-enroll 2>\"$errfile\"); then
        rm -f \"$errfile\"
        printf '%s\\n' \"$out\"
        exit 0
      fi
      err=$(head -c 512 \"$errfile\" | tr '\\r\\n\"\\\\' '    ')
      rm -f \"$errfile\"
      {fallback}\
      ;;
    *)
      cat >/dev/null
      printf '{{\"error\":\"outdated\"}}\\n'
      exit 0
      ;;
  esac
fi
cat >/dev/null
printf '{{\"error\":\"no_relay\"}}\\n'
"
    )
}
