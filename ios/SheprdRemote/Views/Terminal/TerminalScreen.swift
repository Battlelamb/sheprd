import SheprdRemoteCore
import SheprdTerminal
import PhotosUI
import SwiftUI
import UIKit

/// Terminal A: the pane's screen full bleed, fit to the width and pinched
/// to another text size, with the two key rows docked above the keyboard,
/// paste, long text, pictures, and files in the header, the tab's other panes as chips, and
/// the Sheprd action sheet. `TerminalScreen` holds it and swipes to the next.
struct TerminalPane: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @Environment(\.workspaceDestination) private var workspaceDestination
    @Environment(\.displayScale) private var displayScale
    let key: PaneKey
    /// The terminal the screen was opened for, which a swipe may have left.
    let route: PaneKey
    let title: String
    let neighbors: TermPaneNeighbors
    @Binding var keyboard: Bool
    let go: (TermPaneSwipe.Step) -> Void
    /// The pane's screens, or its raw output with the Labs renderer on.
    @State private var source: TermPaneSource?
    private var store: TermStore? { source?.store }
    @State private var typing: TermTyping?
    @State private var dictation = Dictation()
    @State private var dictationPaste: TermDictationPaste?
    /// Pinch zoom over the size that fits the width, for a terminal that is
    /// not held at the phone's size; others are resized (`TermSizing`).
    @State private var zoom: CGFloat = 1
    @GestureState private var pinch: CGFloat?
    @State private var sizing = TermSizing()
    @State private var swipeState = TermSwipeState()
    @State private var picks: [PhotosPickerItem] = []
    @State private var choosingPhotos = false
    @State private var choosingFiles = false
    @State private var writing = false
    /// What Write Text holds, kept when it is cancelled.
    @State private var draft = ""
    /// The file or picture on its way, shown until it is typed.
    @State private var uploading: String?
    @State private var problem: String?
    @State private var clipboardHasText = UIPasteboard.general.hasStrings
    @State private var renaming = false
    /// A move of the tab's agent into a chat is under way.
    @State private var converting = false
    /// Whether this screen is shown, so a move that ends after the person
    /// left it does not pull them back to its chat.
    @State private var shown = false
    @State private var newName = ""
    /// Lines a swipe in progress has scrolled the terminal so far.
    @State private var swiped = 0
    /// The coast after a swipe lets go, sending what remains.
    @State private var coasting: Task<Void, Never>?
    /// The room the screen has, which sets the terminal's size.
    @State private var space: CGSize = .zero
    /// What a long press or the handles selected, by cell, as terminals
    /// select (`TermSelecting`).
    @State private var selection: TermSelection?

    private var look: TermLook { model.termLook.look }

    var body: some View {
        GeometryReader { geometry in
            if let live = source?.live {
                ZStack {
                    TermLiveSurface(session: live, look: look, scale: sizing.scale(for: live.grid.cols), zoom: zoom,
                                    resizes: resizes, resets: resets, onTap: { keyboard.toggle() }, onReset: resetSize,
                                    onPaste: { typing?.paste($0) }, onPinch: pinched) {
                        model.fleet.scrollTerm(key, lines: $0 * TermWheelSwipe.notchLines)
                    }
                    if live.phase != .live {
                        waiting(TermWaitingView(store: live.store, retry: live.retry))
                    }
                }
            } else if let screen = store?.screen {
                let look = look
                // In cells: the computer counts a wide character as one.
                // A pinch draws the screen it began on at the size under the
                // fingers, until the terminal has its new size.
                let scale = sizing.scale(for: screen.columns)
                let columns = screen.fitColumns(held: scale == nil ? store?.size : nil)
                let fitted = look.font.fit(columns: columns, width: geometry.size.width - TermLook.inset,
                                           most: resizes ? TermLook.largest : 14)
                let size = min(TermLook.largest, max(4, fitted * (scale ?? zoom * (sizing.pinch == nil ? pinch ?? 1 : 1))))
                let line = look.font.lineHeight(size)
                let paper = look.paper(screen)
                // Held at the phone's size and all on screen: a swipe
                // scrolls the terminal's own history instead of this view.
                let fits = store?.size.map { columns <= $0.cols } == true
                    && CGFloat(screen.rows.count) * line + TermLook.inset <= geometry.size.height + 1
                ScrollView(.vertical) {
                    // Sideways only once pinched wider than the screen.
                    ScrollView(.horizontal, showsIndicators: false) {
                        VStack(alignment: .leading, spacing: 0) {
                            ForEach(Array(screen.rows.enumerated()), id: \.offset) { index, row in
                                // The text is drawn cell by cell behind
                                // (`cells`), as terminals draw it; this
                                // copy keeps the line's height and is what
                                // VoiceOver reads.
                                Text(verbatim: row.map(TermLook.shown).joined())
                                    .font(Font(look.font.font(size)))
                                    .foregroundStyle(.clear)
                                    .lineLimit(1)
                                    .fixedSize(horizontal: true, vertical: false)
                                    // The cell's own height, whatever a
                                    // font's leading or a fallback adds.
                                    .frame(minWidth: CGFloat(TermLook.span(row)) * look.font.ratio.width * size, alignment: .leading)
                                    .frame(height: line)
                                    // Backgrounds are cells painted the full
                                    // line height, so blocks have no seams.
                                    .background(alignment: .leading) {
                                        look.cells(row, size: size, selected: selection?.columns(in: index, last: TermLook.span(row) - 1))
                                    }
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                    .background(look.rowBackground(row) ?? paper)
                            }
                        }
                        // A long press selects by cell and keeps the
                        // keyboard, as SwiftTerm does; SwiftUI's text
                        // selection would take the keyboard and select
                        // text laid out off the cell grid.
                        .modifier(TermSelecting(screen: screen, cell: CGSize(width: look.font.ratio.width * size, height: line),
                                                selection: $selection) {
                            if let text = UIPasteboard.general.string { typing?.paste(text) }
                        })
                        // Down to the foot of the screen, so the scroll view
                        // passes a touch below the last row to its handle.
                        .frame(minHeight: max(0, geometry.size.height - 16), alignment: .top)
                        .padding(8)
                    }
                    .scrollDisabled(size <= fitted || scale != nil)
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                // A screen that fits starts at the top; a taller one opens
                // on its last line.
                .defaultScrollAnchor(.top, for: .alignment)
                .defaultScrollAnchor(.bottom, for: .initialOffset)
                .scrollDisabled(fits || scale != nil)
                .simultaneousGesture(swipe(line: line), including: fits ? .all : .subviews)
                // The bars around it keep their own dark.
                .background(paper, ignoresSafeAreaEdges: .horizontal)
                .gesture(
                    MagnifyGesture()
                        .updating($pinch) { value, state, _ in state = value.magnification }
                        .onChanged { pinched($0.magnification, ended: false) }
                        .onEnded { pinched($0.magnification, ended: true) }
                )
                // A pinch taken away does not end.
                .onChange(of: pinch == nil) { _, over in if over { finishPinch() } }
                // Only with a size to go back from: a tap otherwise need
                // not wait to see whether a second comes.
                .gesture(TapGesture(count: 2).onEnded(resetSize), including: resets ? .all : .subviews)
                // A tap types: it brings the keyboard up, and takes it
                // down; with a selection, it clears it first.
                .onTapGesture { if selection != nil { selection = nil } else { keyboard.toggle() } }
            } else {
                waiting(TermWaitingView(store: store))
            }
        }
        .modifier(TermPaneSwiping(neighbors: neighbors, look: look, state: swipeState, blocked: { swipeBlocked },
                                  holds: { typing?.waits == true || typing?.composing.isEmpty == false || dictation.active }, go: go))
        .overlay(alignment: .top) {
            if let reading = sizing.reading {
                TermSizePill(columns: reading.size.cols, rows: reading.size.rows, points: reading.points)
                    .padding(.top, Tokens.Space.m)
                    .transition(.opacity)
                    .allowsHitTesting(false)
            }
        }
        .animation(.easeOut(duration: Tokens.Motion.leave), value: sizing.reading == nil)
        // Measured here, inside the key rows and the bars, so the rows
        // asked for fit what is left.
        .onGeometryChange(for: CGSize.self) { $0.size } action: { space = $0 }
        // Over the terminal's last lines, not above the keys, so showing
        // them never changes the room the terminal is sized to.
        .overlay(alignment: .bottom) {
            if let typing {
                VStack(spacing: 0) {
                    if let uploading {
                        Text("Uploading \(uploading)…").font(.footnote).foregroundStyle(.secondary).padding(6)
                            .frame(maxWidth: .infinity).background(.bar)
                    }
                    if let reason = problem ?? typing.problem {
                        Text(reason).font(.footnote).foregroundStyle(.orange).padding(6)
                            .frame(maxWidth: .infinity).background(.bar)
                    }
                    if case let .failed(reason) = dictation.phase {
                        Text(reason).font(.footnote).foregroundStyle(.orange).padding(6)
                            .frame(maxWidth: .infinity).background(.bar)
                    }
                    if case let .held(hold) = typing.phase {
                        TermHeldBanner(typing: typing, hold: hold, online: online)
                    }
                    let echo = typing.echo.text
                    if dictation.active {
                        TermEchoStrip(text: dictation.text)
                    } else if typing.waits {
                        TermEchoStrip(text: typing.echo.waitingText, waiting: true)
                    } else if !echo.isEmpty {
                        TermEchoStrip(text: echo)
                    }
                }
            }
        }
        .background(Self.background)
        .background { if let typing { TermKeyboard(typing: typing, cell: dragCell, shown: $keyboard).frame(width: 1, height: 1).opacity(0) } }
        .safeAreaInset(edge: .top, spacing: 0) { paneChips }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            if let typing {
                TermKeyRows(typing: typing, keyboard: $keyboard, dictation: dictation) { dictate(into: typing) }
            }
        }
        .environment(\.colorScheme, .dark)
        .toolbarColorScheme(.dark, for: .navigationBar)
        // Window titles show in Stage Manager and the app switcher.
        .navigationTitle(LockState.shared.hidesNames ? "Sheprd" : name)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(.hidden, for: .tabBar)
        .hidesConnectionToast()
        .toolbar {
            if workspaceDestination == .pending, let workspace = item?.workspace {
                ToolbarItem(placement: .topBarLeading) {
                    Button { model.pendingWorkspace = WorkspaceKey(device: key.device, workspace: workspace.id) } label: {
                        Image(systemName: "square.stack.3d.up")
                    }
                    .accessibilityLabel("Go to \(workspace.label)")
                }
            }
            // `PasteButton` draws its own tinted fill and greys out with
            // nothing to paste, so it stands apart from the glass group and
            // only while the clipboard holds text.
            if clipboardHasText {
                ToolbarItem(placement: .topBarTrailing) {
                    PasteButton(payloadType: String.self) { strings in
                        typing?.paste(strings.joined(separator: "\n"))
                    }
                    .labelStyle(.iconOnly)
                    .buttonBorderShape(.circle)
                }
                .sharedBackgroundVisibility(.hidden)
                ToolbarSpacer(.fixed, placement: .topBarTrailing)
            }
            ToolbarItemGroup(placement: .topBarTrailing) {
                // Each drops into the terminal as typing would: text as a
                // paste, a picture or file as its path on the computer.
                Menu {
                    Button("Write Text…", systemImage: "square.and.pencil") { writing = true }
                    Button("Photo Library", systemImage: "photo.on.rectangle") { choosingPhotos = true }
                    Button("Choose File…", systemImage: "folder") { choosingFiles = true }
                } label: {
                    Image(systemName: "plus")
                }
                .disabled(uploading != nil)
                .accessibilityLabel("Send text, a picture, or a file")
                // A menu grows out of the button it opens from; a
                // confirmation dialog would float in the middle instead.
                Menu {
                    // A Herdr desktop space's tab keeps its layout and
                    // names there; the computer says what it would refuse.
                    Section {
                        if offers(.split) {
                            Button("Split Right", systemImage: "rectangle.split.2x1") { run(.splitRight) }
                            Button("Split Down", systemImage: "rectangle.split.1x2") { run(.splitDown) }
                        }
                        if offers(.zoom) {
                            if item?.terminal.zoomed == true {
                                Button("Unzoom", systemImage: "arrow.down.right.and.arrow.up.left") { run(.zoom) }
                            } else {
                                Button("Zoom", systemImage: "arrow.up.left.and.arrow.down.right") { run(.zoom) }
                            }
                        }
                    }
                    if let offer = item?.terminal.convert {
                        Section {
                            Button(
                                converting ? "Moving into Chat…" : "Move Agent into Chat",
                                systemImage: "bubble.left.and.text.bubble.right"
                            ) { convert(offer) }
                            .disabled(converting)
                        }
                    }
                    if offers(.rename) {
                        Section {
                            Button("Rename Tab…", systemImage: "pencil") {
                                newName = item?.terminal.label ?? title
                                renaming = true
                            }
                        }
                    }
                    Section {
                        Button("Close Pane", systemImage: "xmark.square", role: .destructive) { run(.closePane) }
                        Button("Close Tab", systemImage: "xmark", role: .destructive) { run(.closeTab) }
                    }
                } label: {
                    Image(systemName: "diamond.fill")
                }
                .accessibilityLabel("Sheprd actions")
            }
        }
        .selectsAllOnEdit(while: renaming)
        .alert("Rename Tab", isPresented: $renaming) {
            TextField("Name", text: $newName)
                .textInputAutocapitalization(.never)
            Button("Cancel", role: .cancel) {}
            Button("Rename") { rename(newName) }
                .disabled(newName.trimmingCharacters(in: .whitespaces).isEmpty)
        } message: {
            Text("The name shows in Sheprd and in your lists.")
        }
        .photosPicker(isPresented: $choosingPhotos, selection: $picks, maxSelectionCount: 1, matching: .images)
        .sheet(isPresented: $writing) {
            TermWriteSheet(draft: $draft) { text, done in typing?.paste(text, done: done) }
                .environment(\.colorScheme, .dark)
        }
        .fileImporter(isPresented: $choosingFiles, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
            switch result {
            case let .success(urls): Task { await upload(files: urls) }
            case let .failure(error): problem = error.localizedDescription
            }
        }
        .onChange(of: picks) { _, chosen in
            guard let item = chosen.first else { return }
            picks = []
            Task { await upload(item) }
        }
        .onDisappear { shown = false }
        .onAppear {
            shown = true
            if source == nil { source = TermPaneSource(key: key, fleet: model.fleet, look: model.termLook) }
            source?.open(scale: displayScale)
            model.recentDevice = key.device
            if typing == nil { typing = TermTyping(key: key, fleet: model.fleet) }
            typing?.enter()
            #if DEBUG
            // The simulator loop's `-type TEXT` types into the terminal.
            if let text = UserDefaults.standard.string(forKey: "type") { typing?.type(text) }
            #endif
        }
        .task(id: Room(space: space, points: model.termLook.points, font: look.font)) {
            // Settles first, so a keyboard sliding in resizes once; a
            // terminal followed as bytes attaches at its first size at once.
            if source?.wantsSizeNow != true { try? await Task.sleep(for: .milliseconds(250)) }
            guard !Task.isCancelled else { return }
            source?.size(to: space)
        }
        .modifier(TermPaneSourceFollowing(source: source))
        .modifier(TermTypingFollowing(typing: typing, ended: source?.live?.phase == .ended))
        .onReceive(NotificationCenter.default.publisher(for: UIPasteboard.changedNotification)) { _ in
            clipboardHasText = UIPasteboard.general.hasStrings
        }
        .onReceive(NotificationCenter.default.publisher(for: UIApplication.didBecomeActiveNotification)) { _ in
            clipboardHasText = UIPasteboard.general.hasStrings
        }
        .onDisappear {
            typing?.leave()
            dictationPaste?.cancel()
            let dictation = dictation
            // A pending paste already owns stopping and resetting. Do not
            // finalize the same speech analyzer twice concurrently.
            if dictationPaste == nil {
                Task {
                    await dictation.stop()
                    dictation.reset()
                }
            }
            source?.close()
        }
        .readsPane(key)
    }

    /// Starts dictating, or stops and pastes what was heard, leaving Return
    /// to the person so a misheard command never runs.
    private func dictate(into typing: TermTyping) {
        guard dictationPaste == nil else { return }
        guard dictation.active else {
            Task { await dictation.start() }
            return
        }
        let pending = TermDictationPaste()
        dictationPaste = pending
        Task {
            defer { dictationPaste = nil }
            await pending.finish(stop: {
                await dictation.stop()
                let text = dictation.text
                dictation.reset()
                return text
            }, paste: { typing.paste($0) })
        }
    }

    /// The tab's name as the computer last sent it, so a rename shows at
    /// once; the route's title until the home arrives.
    private var name: String { item?.terminal.label ?? title }

    /// The terminal tab this pane is in, from the computer's home.
    private var item: TerminalItem? {
        model.fleet.terminalItems.first { $0.computer.device == key.device && $0.terminal.panes.contains { $0.pane == key.pane } }
    }

    /// The tab's panes as chips, when it has more than one.
    @ViewBuilder
    private var paneChips: some View {
        if let item, item.terminal.panes.count > 1 {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    ForEach(Array(item.terminal.panes.enumerated()), id: \.element.pane) { index, pane in
                        let current = pane.pane == key.pane
                        Button {
                            guard !current else { return }
                            model.pendingRoute = .term(PaneKey(device: key.device, pane: pane.pane), title: name)
                        } label: {
                            Text(pane.label ?? "Pane \(index + 1)").font(.caption.weight(.medium)).lineLimit(1)
                                .padding(.horizontal, 10).padding(.vertical, 5)
                                .background(current ? AnyShapeStyle(.tint.opacity(0.3)) : AnyShapeStyle(.fill.tertiary), in: .capsule)
                        }
                        .buttonStyle(.plain)
                        .accessibilityAddTraits(current ? .isSelected : [])
                    }
                }
                .padding(.horizontal, 10).padding(.vertical, 6)
            }
            .background(Self.background)
        }
    }

    private var online: Bool { model.fleet.status(of: key.device).map(Fleet.isOnline) ?? false }

    /// What a cursor drag steps by: a cell at the readable size, or larger
    /// when zoomed in. A desktop-wide screen's tiny cells would race.
    private var dragCell: CGSize {
        let size = CGFloat(max(TermTextSize.standard, model.termLook.points)) * max(1, zoom)
        return CGSize(width: look.font.ratio.width * size, height: look.font.lineHeight(size))
    }

    static let background = Color(red: 0.07, green: 0.07, blue: 0.09)

    /// The waiting view on the theme's own background, readable on it.
    private func waiting(_ view: TermWaitingView) -> some View {
        view.background(look.paper, ignoresSafeAreaEdges: .horizontal).environment(\.colorScheme, look.scheme)
    }

    // MARK: Text size

    /// What the terminal is sized for, asked again once it settles.
    private struct Room: Equatable {
        var space: CGSize
        var points: Int
        var font: TermFont
    }

    /// The columns on screen now.
    private var columns: Int? { source?.live?.grid.cols ?? store?.screen?.columns }

    /// Whether a pinch resizes the terminal: it is held at the phone's size,
    /// or about to be.
    private var resizes: Bool { sizing.pinch != nil || sizing.asked != nil || source?.isHeld == true }

    /// Whether a double tap has a size to go back from.
    private var resets: Bool { zoom != 1 || resizes && model.termLook.points != TermTextSize.standard }

    private var swipeBlocked: Bool {
        selection != nil || zoom > 1 || pinch != nil || sizing.pinch != nil || source?.live?.emulator.selection != nil
    }

    private func pinched(_ magnification: CGFloat, ended: Bool) {
        if resizes, let source, let columns {
            zoom = 1
            sizing.follow(magnification, columns: columns, look: model.termLook, fitting: source.size)
            if ended { finishPinch() }
        } else if ended {
            // Below the size that fits, the Labs view would only show less.
            zoom = min(3, max(source?.live == nil ? 0.5 : 1, zoom * magnification))
        }
    }

    private func finishPinch() {
        guard let source else { return }
        sizing.finish(look: model.termLook, fitting: source.size)
    }

    private func resetSize() {
        withAnimation(.snappy) { zoom = 1 }
        guard resizes, let source, let columns else { return }
        sizing.reset(columns: columns, look: model.termLook, fitting: source.size)
    }

    // MARK: Actions

    /// Dragging down goes back into the history a line per line height;
    /// letting go coasts on as far as iOS predicts the content would.
    private func swipe(line: CGFloat) -> some Gesture {
        DragGesture(minimumDistance: 8)
            .onChanged { value in
                // While a selection shows, a drag extends it instead; two
                // fingers pinch, and a sideways swipe leaves.
                guard selection == nil, pinch == nil, !swipeState.swiping else { return }
                coasting?.cancel()
                let target = Int((value.translation.height / line).rounded(.towardZero))
                notches(target - swiped)
                swiped = target
            }
            .onEnded { value in
                let rest = (value.predictedEndTranslation.height - value.translation.height) / line
                swiped = 0
                guard selection == nil, pinch == nil, !swipeState.swiping else { return }
                coast(max(-Self.coastLimit, min(Self.coastLimit, Int(rest.rounded(.towardZero)))))
            }
    }

    /// Lines one wheel notch moves. A program that reads the mouse takes
    /// each scroll as one notch whatever its count, so the phone sends a
    /// notch at a time, one per line of finger travel: a short swipe goes
    /// a long way, as a trackpad's scroll does.
    private static let notch = 3.0
    /// The most notches one fling coasts.
    private static let coastLimit = 40

    /// Sends `count` notches one by one, quickly then slowing, like
    /// momentum.
    private func coast(_ count: Int) {
        guard count != 0 else { return }
        coasting = Task {
            // A selection stops it, so the text stays under the cells selected.
            for step in 0..<abs(count) where !Task.isCancelled && selection == nil {
                notches(count.signum())
                try? await Task.sleep(for: .milliseconds(25 + step * 6))
            }
        }
    }

    /// Sends `count` notches as separate scrolls, above zero going back.
    private func notches(_ count: Int) {
        for _ in 0..<abs(count) {
            model.fleet.scrollTerm(key, lines: count.signum() * Int(Self.notch))
        }
    }

    private func rename(_ label: String) {
        Task {
            do {
                try await model.fleet.rename(key, to: label)
                problem = nil
            } catch {
                problem = error.localizedDescription
            }
        }
    }

    /// Moves the tab's agent into a chat in the same pane, as Sheprd's Move
    /// Agent into Chat does, and opens the chat in this terminal's place
    /// once it is up, unless the person has left this screen meanwhile. The
    /// computer refuses a busy agent, one Herdr reports no session for, or
    /// one replaced since the offer, and says why; the agent then keeps
    /// running here.
    private func convert(_ offer: Home.TerminalRow.ConvertOffer) {
        converting = true
        Task {
            defer { converting = false }
            do {
                let chat = try await model.fleet.call(key.device) { client, token in
                    try await client.convertToChat(offer, bearer: token)
                }
                if let chat {
                    problem = nil
                    guard shown else { return }
                    model.pendingRouteReplaces = route
                    model.pendingRoute = .chat(PaneKey(device: key.device, pane: chat), title: name)
                } else {
                    problem = "The chat is still starting; it shows in your list once it is up."
                }
            } catch {
                problem = error.localizedDescription
            }
        }
    }

    /// Whether the computer would do `action` with this tab; one that has
    /// not listed it yet allows them all.
    private func offers(_ action: Home.TerminalRow.Action) -> Bool {
        item?.terminal.offers(action) ?? true
    }

    private func run(_ action: TermAction) {
        let pane = key.pane
        Task {
            do {
                let next = try await model.fleet.call(key.device) { client, token in
                    try await client.termAction(action, pane: pane, bearer: token)
                }
                switch next {
                case nil: dismiss()
                case let next? where next != pane:
                    model.pendingRoute = .term(PaneKey(device: key.device, pane: next), title: name)
                default: break
                }
                problem = nil
            } catch {
                problem = error.localizedDescription
            }
        }
    }

    /// Uploads each file in turn, so their paths are typed in the order
    /// chosen; stops at the first that fails.
    private func upload(files urls: [URL]) async {
        let pane = key.pane
        defer { uploading = nil }
        for url in urls {
            uploading = url.lastPathComponent
            do {
                let file = try await TermFile.read(url)
                try await model.fleet.call(key.device) { client, token in
                    try await client.termFile(file.data, name: file.name, pane: pane, bearer: token)
                }
                problem = nil
            } catch {
                problem = error.localizedDescription
                return
            }
        }
    }

    private func upload(_ item: PhotosPickerItem) async {
        uploading = "picture"
        defer { uploading = nil }
        guard let data = try? await item.loadTransferable(type: Data.self), let image = UIImage(data: data),
              let prepared = PreparedImage(image)
        else {
            problem = "That picture could not be read."
            return
        }
        let pane = key.pane
        do {
            try await model.fleet.call(key.device) { client, token in
                try await client.termUpload(prepared.jpeg, pane: pane, bearer: token)
            }
            problem = nil
        } catch {
            problem = error.localizedDescription
        }
    }
}
