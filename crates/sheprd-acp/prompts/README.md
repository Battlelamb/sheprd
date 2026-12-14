# Chat prompt templates

The built-in texts `sheprd-acp` sends an agent ahead of the person's words
(see `docs/rich-chat.md`, What the agent is told). To change one, copy it to
`~/.config/sheprd/chat-prompts/` (under `XDG_CONFIG_HOME` when set,
`%APPDATA%\sheprd\chat-prompts\` on Windows) on the machine the agent runs on
and edit the copy. Existing copies under `herdr/chat-prompts/` are migrated
automatically. `instructions.md` there, which has no built-in text, holds
your instructions for every chat.

| File | Sent when the person is typing |
| --- | --- |
| `intro.md` | Always first: says the note comes from Sheprd |
| `desktop.md` | In the desktop app on the agent's computer |
| `terminal.md` | In the chat view of the agent's terminal pane |
| `remote.md` | Anywhere else that cannot open the agent's files, such as the desktop app over SSH |
| `phone.md` | In the iPhone and iPad app or the phone web app |
| `phone-app.md` | In the iPhone and iPad app, after `phone.md`: the text sizes and message effects it draws, which the phone web app does not |
| `suggest.md` | With each message from an app that shows a suggested next message as a button (`suggests` in the prompt's origin): asks for a `::next` line when the next message is obvious |
| `spoken.md` | Last, with each message the person said aloud: the answer is read aloud to them, so it is written for the ear |
| `space-name.md` | Used by the desktop app's background naming (Claude, or Codex for a Codex chat) (including `[chat] auto_rename_spaces`); built-in copy in `crates/sheprd-chat-protocol/prompts/space-name.md`, accepts `{{ context }}` |

`remote.md` and `phone.md` also tell the agent the person cannot reach a
hardware key, Touch ID, or a prompt on the agent's computer, so it pushes
over HTTPS with the GitHub CLI's credentials and never turns signing off.
`phone-app.md` only adds to `phone.md`, so it does not repeat this.

Where a paired device signs for this computer (Commit Signing in the app's
Settings), a short note follows the place's text and replaces that part of
it: commit as usual, waiting up to 10 minutes. It is `GUIDE` in
`crates/sheprd-acp/src/signing.rs`, not a template, as it has to match what
the signing helper does.

`{{ name }}` is replaced by its value; an unknown name stays as written
and the chat warns about it. See `docs/rich-chat.md` for the variables.
