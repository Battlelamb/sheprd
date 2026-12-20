# Switching providers after a Codex usage limit

Failover is off by default. To request a switch for a live chat through the
running desktop app, use the pane ID from `sheprd chat status`. For example,
with Claude installed on the chat's host, run

```sh
sheprd chat inbox failover claude --pane PANE_ID
```

Open that chat and choose **Switch and share with Claude** or **Stay on Codex**.
The command only asks. Its JSON response includes `failover_requested` with
the provider name. Success means the chat accepted the request for confirmation.
Auto-accept must be off. There is no unattended confirmation flag.

**Review progress before sending another prompt.** The fallback starts in
the same folder with its own settings. As with an ordinary
[agent switch](../crates/sheprd-acp/README.md#choosing-the-agent), it can
access the workspace and the chat's configured tools, including thread access
when available. The next prompt carries bounded quoted conversation context,
which may include private text and tool output. The failed request, attachments,
tool calls and permission answers are never automatically resubmitted.
A launch failure leaves the normal agent picker available.

When Codex reports a usage limit, queued follow-ups stay on hold in order.
Review them before using **Send Now**. Failover requires an empty queue.
Copy any follow-ups you want to keep before removing them from the queue.

Choose **Stay on Codex** to keep the [inbox reset options](mobile-inbox.md#usage-limits).
A scheduled resume must be cancelled first and a deferred chat must be woken.
A switch starts a new inbox session and leaves no reset job behind.

## Eligibility and lifetime

- The Codex bridge must report a failed turn with `usageLimitExceeded` and
  matching thread and turn IDs. A reset time can be unknown. Text in errors,
  network failures, sign-in prompts, other providers and rate-limit updates
  alone do not qualify.
- The host requires a quiet writable chat, a different available built-in
  provider, no pending settings or switch, and no drafts, queued prompts,
  running activities or approvals. A stop or unresolved approval at turn end
  rules out failover, as does a limit following the one-time reset continuation.
- Each qualifying failure permits one proposal. Declining, a changed reset,
  new input or changed settings while confirmation is pending spends it.
  Restarting or switching discards the offer. There is no retry chain.
- The shared inbox edit uses the current session UUID and revision,
  `"action": {"request_failover":"claude"}` and no deadline. The chat asks
  through its regular permission UI. Only the answer for that exact proposal
  can switch. Older hosts may reject the new edit. Existing inbox actions
  and their wire forms are unchanged.
