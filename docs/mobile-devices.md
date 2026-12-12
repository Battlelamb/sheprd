# Watching a simulator or emulator from a chat

On iOS or Android, open **Devices** in the chat toolbar (under **More** on compact iPhones). Select the iOS Simulator or Android Emulator and check the paired computer. **Request live view** asks the person at the computer to allow this phone to see the entire virtual display, including notifications. The request appears in the chat’s desktop window without bringing it forward. The agent can continue using the device while you watch.

**Take control** requires another **Allow once** on that computer. Only managed devices show this button. One phone can visit one virtual device at a time. While the request is pending and during control, Sheprd refuses managed agent input to that device. Other agent work continues. The desktop can choose **Stop** at any time.

- Tap or swipe within the picture at fit size. Zoom and pan stay local. Return to **Fit** for swipes.
- Tap a field, check the screen, choose **Type**, and insert a short line. The target is the focused field in the guest. Avoid secrets and use a dedicated test account. Image-based controls cannot reliably identify private fields. Android accepts ASCII letters, digits, spaces and `. _ - @` only. Both platforms cap text at 512 UTF-8 bytes.
- **Rotate** changes the guest orientation. Android uses a locked user rotation. Apps can reject orientation changes. Wait for a new frame.
- **Hand back** returns to watching. **Done** ends the visit. Neither closes the agent’s device.

A changed frame cancels the gesture. A slow or animated screen can require a deliberate retry. If the connection fails, verify the last action before repeating it. Backgrounding or leaving clears the viewer and releases access. A lost heartbeat expires after eight seconds. Return with a fresh viewing request and request control separately. A restarted device needs a new attachment.

## Host setup and the agent boundary

Sheprd works with already-running **local** virtual devices. There is no launch, shutdown, install, pairing or physical-device control operation. Use a host with the relevant tools on the desktop app’s PATH. iOS needs a Mac with Xcode and, for managed input, [AXe](https://github.com/cameroncooke/AXe) with `displays`, `tap`, `swipe`, `type --stdin` and `rotate`. Android needs Android SDK Platform Tools and an emulator reporting a QEMU flag and a boot UUID. Both mobile clients can view either platform.

From the agent’s pane, attach the specific running target using [display device](cli.md#remote-host--android-displays-display). A chat can have several attachments. Each target belongs to one chat. Explicit attachment is required. Running arbitrary ADB or Xcode commands does not grant a phone access.

**Watch-only is the default.** Only an operator who has isolated the device from direct agent and competing tool access should provision managed input. For example, run the agent in a sandbox with no ADB connection, simulator services, host shell or access to the operator directory. Expose only the mediated display operations to that agent. An ordinary unrestricted shell can bypass a cooperative lock. Leave such sessions watch-only.

1. Give the desktop process an absolute `SHEPRD_ISOLATED_DEVICE_LOCKS` directory private to the operator. Leave it unset for normal development machines.
2. For each isolated device, provision a regular read/write file named for the uppercase Simulator UDID or Android serial (for example `emulator-5554`). Put only its current boot identity in the file. Use the exact `lastBootedAt` from the matching booted iOS entry in `xcrun simctl list devices booted --json` or the guest's `/proc/sys/kernel/random/boot_id` on Android. A chat cannot enable management by passing a flag.
3. Sheprd tries an exclusive OS file lock when the agent attaches. A missing, stale or busy file leaves that attachment watch-only. Never replace a lock file while attached. Detach before reprovisioning. The host also checks the virtual device and boot identity again on capture and before dispatch.
4. Use only `sheprd display device … --input` for managed agent actions. A refused action is never queued. Check status and wait for handback. The lock coordinates participating Sheprd instances. It does not impose OS sandboxing on unrelated processes.

While attached, a local emulator is omitted from the legacy display list to avoid bypassing approval. Other VM and display frame routes retain their existing viewing behavior. A browser preview on the phone and a [shared desktop tab](mobile-browser.md) remain separate. No session here grants access to the host desktop, arbitrary shell, clipboard, cookies or chat input queue.

## Wire and verification

The optional `simulators` array in Home contains opaque attachment IDs, pane IDs, labels, platform and managed flags. Older clients ignore it and absent data offers no new controls. The paired daemon authenticates `POST /api/v2/simulators/{id}/live`, checks the active boot and exact chat, and passes bounded requests to the desktop. Visits use a new UUID each time. The first request uses frame zero.

```json
{"session":"2a9c9059-1054-42da-8542-d77396337d65","pane":"p1","frame":0,"action":{"kind":"watch"}}
```

Use `frame` while waiting and after every change. The reply includes a bounded JPEG or acknowledges an unchanged image. `claim`, `release` and `stop` implement handoff. Input consumes a short-lived frame token. The host accepts input for two seconds after completing a capture. It then allows up to four seconds for a separate verification capture and target checks. The image must still match and the grant must remain valid before dispatch. The viewer keeps one request in flight and backs off on unchanged screens. The desktop never puts frames or input in the transcript. On iOS Simulator hosts, each capture uses an owner-only temporary directory removed before decoding. The guest app, keyboard and platform tools can retain content independently.

Synthetic coverage includes the paired API, watch-only denial, frame stamps, approvals, contention, boot identity, lifecycle expiry, command validation and gesture mapping. Paired-device QA should check both phone platforms against both drivers, interrupted gestures, two viewers, cancellation while requesting, backgrounding, rotating, old hosts, keyboard focus and host-side revocation. Use disposable fixtures and no personal accounts.
