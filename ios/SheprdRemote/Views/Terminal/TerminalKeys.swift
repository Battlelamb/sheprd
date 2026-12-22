import SheprdRemoteCore
import SheprdTerminal
import SwiftUI
import UIKit

/// What was typed but is not on the screen yet, above the key rows: its
/// end, dotted, as the terminal never draws text.
struct TermEchoStrip: View {
    let text: String
    /// It has not left the phone: the computer is out of reach, or the
    /// person has yet to send it.
    var waiting = false

    var body: some View {
        HStack(spacing: 0) {
            if waiting {
                // Arrows and pastes show no text of their own, so the
                // words also say that something waits.
                Label("Waiting", systemImage: "clock").font(.footnote).padding(.trailing, 8)
                    .fixedSize()
            }
            Text(text).underline(pattern: .dot)
            Text("▏").foregroundStyle(.tint)
        }
        .font(.system(.footnote, design: .monospaced))
        .foregroundStyle(.secondary)
        .lineLimit(1)
        .truncationMode(.head)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 12).padding(.vertical, 6)
        // Part of the key rows below, not the terminal above: its own
        // background keeps it legible over a light themed program.
        .background(.bar)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(waiting ? "Waiting to be sent: \(text)" : "Typed, not on the screen yet: \(text)")
    }
}

/// Terminal B's two key rows: the modifiers, then the person's keys, set
/// in Settings (`TermKeyLayout`): the keys a phone keyboard lacks, ^C,
/// dictation, and the keyboard toggle.
struct TermKeyRows: View {
    @Environment(AppModel.self) private var model
    @Bindable var typing: TermTyping
    @Binding var keyboard: Bool
    let dictation: Dictation
    let dictate: () -> Void

    var body: some View {
        let keys = model.termKeys.layout
        VStack(spacing: 6) {
            // What an input method composes takes the top row's place, so
            // it covers no terminal line and the terminal keeps its size.
            if typing.composing.isEmpty {
                row {
                    modifier("ctrl", .ctrl)
                    modifier("alt", .alt)
                    modifier("shift", .shift)
                    ForEach(keys.top) { key in termKey(key) }
                }
            } else {
                composing(typing.composing)
            }
            row {
                ForEach(keys.bottom) { key in termKey(key) }
            }
        }
        .padding(.horizontal, 8).padding(.vertical, 6)
        // Under the keyboard too: its rounded top corners would otherwise
        // show the window's light background beside the dark rows.
        .background { Rectangle().fill(.bar).ignoresSafeArea() }
        .haptic(.selection, trigger: typing.latch)
    }

    /// The keyboard's own mic cannot reach a terminal, which has no text
    /// for it to edit, so the row offers the composer's dictation.
    private var dictationButton: some View {
        Button(action: dictate) {
            Image(systemName: dictation.active ? "stop.circle.fill" : "mic.fill")
                .font(.callout.weight(.medium))
                .foregroundStyle(dictation.active ? AnyShapeStyle(.red) : AnyShapeStyle(.primary))
                .symbolEffect(.pulse, isActive: dictation.phase == .listening)
                .termKeyFace()
        }
        .buttonStyle(.plain)
        .disabled(dictation.phase == .preparing)
        .accessibilityLabel(dictation.active ? "Stop dictating" : "Dictate")
    }

    private func row(@ViewBuilder _ content: () -> some View) -> some View {
        TermKeyRow { content() }
    }

    /// Its keys go out together; a held ctrl or alt is for the first,
    /// a locked one for them all.
    @ViewBuilder
    private func termKey(_ key: TermKey) -> some View {
        switch key.special {
        case .dictation:
            dictationButton
        case .joystick:
            TermJoystickControl(typing: typing)
        case .keyboard:
            keyButton(keyboard ? "⌨︎↓" : "⌨︎", repeats: false) { keyboard.toggle() }
                .accessibilityLabel(keyboard ? "Hide keyboard" : "Show keyboard")
        case nil:
            keyButton(key.label(symbols: model.termKeys.symbols), tint: key.keys == ["ctrl+c"] ? .red : nil, repeats: key.repeats) {
                for name in key.keys { typing.press(name) }
            }
            .accessibilityLabel(key.spoken)
        }
    }

    private func keyButton(_ label: String, tint: Color? = nil, repeats: Bool = true, action: @escaping () -> Void) -> some View {
        Button {
            Feedback.shared.touch(.tap)
            action()
        } label: {
            TermKeyCap(label: label, tint: tint)
        }
            .buttonStyle(.plain)
            .buttonRepeatBehavior(repeats ? .enabled : .disabled)
    }

    private func composing(_ text: String) -> some View {
        HStack(spacing: 0) {
            Text(text).underline(pattern: .dot)
            Text("▏").foregroundStyle(.tint)
        }
        .font(.system(.callout, design: .monospaced))
        .lineLimit(1)
        .truncationMode(.head)
        .frame(maxWidth: .infinity, minHeight: 34, alignment: .leading)
        .padding(.horizontal, 4)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Composing: \(text)")
    }

    private func modifier(_ label: String, _ flag: TermInput.Modifiers) -> some View {
        let held = typing.latch.active.contains(flag)
        let locked = typing.latch.locked.contains(flag)
        return TermKeyCap(label: TermKey.modifier(label, symbols: model.termKeys.symbols), modifier: true, held: held, locked: locked)
            .contentShape(.rect)
            .gesture(TermQuickTap { typing.latch.tap(flag, at: .now) })
            .accessibilityElement(children: .ignore)
            .accessibilityAddTraits(.isButton)
            .accessibilityAction { typing.latch.tap(flag, at: .now) }
            .accessibilityLabel(label)
            .accessibilityValue(locked ? Text("Locked") : Text(verbatim: ""))
            .accessibilityAddTraits(held ? .isSelected : [])
    }
}

/// Each tap as it comes: a SwiftUI button drops the second of two quick
/// ones, which is the one that locks.
private struct TermQuickTap: UIGestureRecognizerRepresentable {
    let action: () -> Void

    func makeUIGestureRecognizer(context: Context) -> UITapGestureRecognizer { UITapGestureRecognizer() }

    func handleUIGestureRecognizerAction(_ recognizer: UITapGestureRecognizer, context: Context) {
        if recognizer.state == .ended { action() }
    }
}

/// One key row, shared by the terminal and the preview in Settings: its
/// keys share the row's width when they all fit, as a keyboard's do, and
/// scroll when they do not.
struct TermKeyRow<Keys: View>: View {
    @ViewBuilder let keys: Keys

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 6) { keys }
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) { keys }
            }
        }
    }
}

/// A key row key's face, shared by the rows and their preview in Settings.
struct TermKeyCap: View {
    let label: String
    var tint: Color?
    /// The modifiers are bolder, and filled while held.
    var modifier = false
    var held = false
    /// Held until tapped again: underlined, as Shift's caps lock is.
    var locked = false

    var body: some View {
        Text(label).font(.system(.callout, design: .monospaced).weight(modifier ? .semibold : .medium))
            .foregroundStyle(held ? AnyShapeStyle(.white) : AnyShapeStyle(tint ?? .primary))
            .termKeyFace(held: held)
            .overlay(alignment: .bottom) {
                if locked {
                    Capsule().fill(.white).frame(width: Tokens.Space.xl, height: Tokens.Space.xxs).padding(.bottom, Tokens.Space.xs)
                }
            }
    }
}

/// The arrow joystick at work (`TermJoystick`): it takes the touch at once,
/// so a drag from it moves neither the key row nor anything else, and sends
/// arrows as keys pressed one by one. A tap alone does nothing.
private struct TermJoystickControl: View {
    let typing: TermTyping
    @State private var driver = TermJoystickDriver()

    var body: some View {
        TermJoystickKey(direction: driver.direction, held: driver.held)
            .gesture(TermLongPress(duration: 0) { state, point in driver.touch(state, at: point, typing: typing) })
            .onDisappear { driver.stop() }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("Arrow Joystick")
            .accessibilityActions {
                Button("Up") { typing.press("up") }
                Button("Down") { typing.press("down") }
                Button("Left") { typing.press("left") }
                Button("Right") { typing.press("right") }
            }
    }
}

@MainActor
@Observable
final class TermJoystickDriver {
    private(set) var direction: TermJoystick.Direction?
    private(set) var held = false
    @ObservationIgnored private var stick = TermJoystick()
    @ObservationIgnored private var from: CGPoint?
    @ObservationIgnored private var sending: Task<Void, Never>?

    func touch(_ state: UIGestureRecognizer.State, at point: CGPoint, typing: TermTyping) {
        switch state {
        case .began:
            stop()
            from = point
            held = true
        case .changed:
            guard let from else { return }
            if stick.move(to: CGSize(width: point.x - from.x, height: point.y - from.y)) { Feedback.shared.touch(.select) }
            if direction != stick.direction { direction = stick.direction }
            send(to: typing)
        default:
            stop()
        }
    }

    /// The finger lifted, the touch was taken away, or the terminal left.
    func stop() {
        sending?.cancel()
        sending = nil
        stick.end()
        from = nil
        direction = nil
        held = false
    }

    private func send(to typing: TermTyping) {
        guard sending == nil, stick.direction != nil else { return }
        sending = Task { [weak self] in
            while !Task.isCancelled, let self, let due = stick.due(at: .now) {
                if let arrow = stick.arrow(at: .now, unsent: typing.pendingKeys) { typing.press(arrow.key) }
                // Looks again soon: the finger may move further meanwhile.
                let now = ContinuousClock.now
                try? await Task.sleep(until: min(max(due, now.advanced(by: .milliseconds(5))), now.advanced(by: .milliseconds(15))), clock: .continuous)
            }
            if !Task.isCancelled { self?.sending = nil }
        }
    }
}

extension View {
    /// A key's size and fill: about as narrow as a keyboard's letter key,
    /// so a row holds about ten, and wider to fill a row that holds them.
    func termKeyFace(held: Bool = false, in shape: some Shape = .rect(cornerRadius: 8)) -> some View {
        frame(minWidth: 24, minHeight: 34)
            // Never narrower than its label, so a filled row shares only
            // the room left over and `shift` stays on one line.
            .fixedSize(horizontal: true, vertical: false)
            .frame(maxWidth: .infinity)
            .padding(.horizontal, 4)
            .background(held ? AnyShapeStyle(.tint) : AnyShapeStyle(.fill.tertiary), in: shape)
    }
}

/// An invisible text input that owns the keyboard: software keys arrive as
/// text, and a hardware keyboard's arrows, Escape, Tab, and Control or
/// Option combinations as key presses. Input methods compose in marked
/// text (`TermInputView+TextInput.swift`) and type what they commit.
struct TermKeyboard: UIViewRepresentable {
    let typing: TermTyping
    /// The terminal's cell on screen, which a cursor drag steps by.
    let cell: CGSize
    @Binding var shown: Bool

    func makeUIView(context: Context) -> TermInputView {
        let view = TermInputView()
        view.typing = typing
        view.cell = cell
        return view
    }

    func updateUIView(_ view: TermInputView, context: Context) {
        view.typing = typing
        view.cell = cell
        if shown, !view.isFirstResponder {
            DispatchQueue.main.async { view.becomeFirstResponder() }
        } else if !shown, view.isFirstResponder {
            DispatchQueue.main.async { view.resignFirstResponder() }
        }
    }
}

final class TermInputView: UIView {
    var typing: TermTyping?
    var composition = TermComposition() {
        didSet { typing?.composing = composition.marked }
    }
    var cell = CGSize(width: 8, height: 16)
    /// Holding the spacebar moves the cursor (`updateFloatingCursor`).
    var drag = TermCursorDrag()
    var markedTextStyle: [NSAttributedString.Key: Any]?
    weak var inputDelegate: (any UITextInputDelegate)?
    lazy var tokenizer: any UITextInputTokenizer = UITextInputStringTokenizer(textInput: self)

    override var canBecomeFirstResponder: Bool { true }
    var hasText: Bool { true }

    // Hiding the keyboard drops what is still being composed.
    override func resignFirstResponder() -> Bool {
        composition.mark("")
        return super.resignFirstResponder()
    }

    // A terminal wants what was typed, not what autocorrect guessed.
    var autocorrectionType: UITextAutocorrectionType = .no
    var autocapitalizationType: UITextAutocapitalizationType = .none
    var spellCheckingType: UITextSpellCheckingType = .no
    var smartQuotesType: UITextSmartQuotesType = .no
    var smartDashesType: UITextSmartDashesType = .no
    var smartInsertDeleteType: UITextSmartInsertDeleteType = .no
    // `.asciiCapable` would leave out the Chinese, Japanese, and Korean
    // keyboards.
    var keyboardType: UIKeyboardType = .default
    var returnKeyType: UIReturnKeyType = .default

    func insertText(_ text: String) {
        if let text = composition.insert(text) { typing?.type(text) }
    }

    func deleteBackward() {
        if composition.deleteBackward() { typing?.press("backspace") }
    }

    // ⌘V from a hardware keyboard, and Paste from the edit menu.
    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        action == #selector(paste(_:)) ? UIPasteboard.general.hasStrings : super.canPerformAction(action, withSender: sender)
    }

    override func paste(_ sender: Any?) {
        if let text = UIPasteboard.general.string { typing?.paste(text) }
    }

    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        var unhandled = Set<UIPress>()
        for press in presses {
            // While composing, plain arrows, Tab, and Escape pick candidates;
            // Control and Option combinations (^C) still reach the pane.
            guard let key = press.key, composition.marked.isEmpty || !key.modifierFlags.isDisjoint(with: [.control, .alternate]),
                  let name = Self.name(for: key)
            else {
                unhandled.insert(press)
                continue
            }
            typing?.press(name)
        }
        if !unhandled.isEmpty { super.pressesBegan(unhandled, with: event) }
    }

    /// The Herdr key for a hardware press this view handles itself, or
    /// `nil` to let it arrive as text.
    static func name(for key: UIKey) -> String? {
        var modifiers: TermInput.Modifiers = []
        if key.modifierFlags.contains(.control) { modifiers.insert(.ctrl) }
        if key.modifierFlags.contains(.alternate) { modifiers.insert(.alt) }
        let named: String? = switch key.keyCode {
        case .keyboardUpArrow: "up"
        case .keyboardDownArrow: "down"
        case .keyboardLeftArrow: "left"
        case .keyboardRightArrow: "right"
        case .keyboardEscape: "esc"
        case .keyboardTab: "tab"
        default: nil
        }
        if let named {
            if key.modifierFlags.contains(.shift) { modifiers.insert(.shift) }
            return TermInput.named(named, modifiers: modifiers)
        }
        // ⌘ shortcuts (paste) stay with the system; plain typing is text.
        guard !modifiers.isEmpty, !key.modifierFlags.contains(.command),
              let character = key.charactersIgnoringModifiers.first
        else { return nil }
        return TermInput.key(for: character, modifiers: modifiers)
    }
}
