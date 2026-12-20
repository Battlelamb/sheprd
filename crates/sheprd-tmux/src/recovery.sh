# Runs on the terminal host. The caller validates the pane ID and passes the
# serialized recipe as one literal argument. Only Sheprd's managed panes call it.
#
# A recipe's first line stamps when it may run again: the host boot, and for
# a recipe written from inside its pane, the PID of the tmux server running
# it. A recipe reopens on a new boot, or on the same boot once that server
# has stopped. A live server still runs the pane or ended it on purpose.
set -eu
# As `sheprd_chat_protocol::state_layout::CHATS` resolves it.
root=${XDG_STATE_HOME:-"${HOME:?}/.local/state"}
dir=$root/sheprd/chats
if [ ! -d "$dir" ] && [ -d "$root/herdr/acp" ]; then dir=$root/herdr/acp; fi
dir=$dir/restore/tmux
file=$dir/$2
case $1 in
    # An explicit close, just before its session is killed: nothing will
    # reopen this pane, so its chat's lock and agent record go too.
    forget) rm -f "$file.chat" "$file.shell" "$file.agent" "$file.lock"; exit ;;
    close-chat) rm -f "$file.chat"; exit ;;
    read|claim)
        if [ -f "$file.chat" ]; then file=$file.chat
        elif [ -f "$file.shell" ]; then file=$file.shell
        elif [ "$1" = read ]; then exit 0
        else exit 1; fi ;;
    shell|chat) file=$file.$1 ;;
    # A shell that moved keeps its new folder; a chat or a closed pane has no
    # shell recipe to update.
    cwd) file=$file.shell; [ -f "$file" ] || exit 0 ;;
    *) exit 1 ;;
esac
if [ -r /proc/sys/kernel/random/boot_id ]; then
    IFS= read -r boot < /proc/sys/kernel/random/boot_id
else
    boot=$(/usr/sbin/sysctl -n kern.bootsessionuuid)
fi
[ -n "$boot" ]
stamp=$boot
case $1 in
    # Only these run inside the pane, where tmux sets TMUX to its own
    # socket, server PID and session. A desktop's TMUX may name another
    # server, so other actions never read it.
    shell|chat)
        server=${TMUX:-}
        server=${server#*,}
        server=${server%%,*}
        case $server in
            ''|*[!0-9]*) ;;
            *) stamp="$boot $server" ;;
        esac ;;
    read|claim)
        [ "$(wc -c < "$file")" -le 16384 ]
        exec 3< "$file"
        IFS= read -r saved <&3
        if [ "${saved%% *}" = "$boot" ]; then
            server=
            [ "$saved" = "$boot" ] || server=${saved#* }
            case $server in
                ''|*[!0-9]*) [ "$1" = read ]; exit ;;
            esac
            # A PID that is not this user's process is not that server.
            if kill -0 "$server" 2>/dev/null; then [ "$1" = read ]; exit; fi
        fi
        if [ "$1" = read ]; then head -c 16385 <&3; exit; fi
        # A concurrent close or provider switch invalidates this launch.
        [ "$(head -c 16385 <&3)" = "$3" ] ;;
    cwd)
        # A moved shell keeps the server stamp its pane wrote.
        if IFS= read -r saved < "$file" && [ "${saved%% *}" = "$boot" ]; then
            stamp=$saved
        fi ;;
esac
# An attempted recovery is stamped with the boot alone before exec. A
# provider that fails to resume must not be restarted repeatedly by a
# reconnecting view; a chat that opens its session writes a new recipe.
umask 077
mkdir -p "$dir"
tmp=$(mktemp "$file.XXXXXXXX")
trap 'rm -f "$tmp"' EXIT
printf '%s\n%s\n' "$stamp" "$3" > "$tmp"
mv -f "$tmp" "$file"
