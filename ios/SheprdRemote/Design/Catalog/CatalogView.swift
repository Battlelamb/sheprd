#if DEBUG
import SheprdRemoteCore
import SwiftUI

/// A page of the Design Catalog (docs/mobile-design-system.md). Its raw
/// value is what `-catalogPage` takes and what a screenshot is named.
enum CatalogPage: String, CaseIterable, Identifiable, Hashable {
    case foundations
    case identity
    case lists
    case controls
    case surfaces
    case agentViews = "agent-views"
    case terminal
    case specimenHome = "specimen-home"
    case specimenSettings = "specimen-settings"
    case specimenChat = "specimen-chat"
    case specimenSheet = "specimen-sheet"

    var id: String { rawValue }

    var title: String {
        switch self {
        case .foundations: "Foundations"
        case .identity: "Status & Identity"
        case .lists: "Lists"
        case .controls: "Controls"
        case .surfaces: "Surfaces & Feedback"
        case .agentViews: "Agent Views"
        case .terminal: "Terminal"
        case .specimenHome: "Home"
        case .specimenSettings: "Settings"
        case .specimenChat: "Chat"
        case .specimenSheet: "New Workspace"
        }
    }

    var symbol: String {
        switch self {
        case .foundations: "paintpalette.fill"
        case .identity: "person.crop.square.fill"
        case .lists: "list.bullet.rectangle.fill"
        case .controls: "slider.horizontal.3"
        case .surfaces: "rectangle.stack.fill"
        case .agentViews: "puzzlepiece.extension.fill"
        case .terminal: "apple.terminal.fill"
        case .specimenHome: "house.fill"
        case .specimenSettings: "gearshape.fill"
        case .specimenChat: "bubble.left.and.bubble.right.fill"
        case .specimenSheet: "plus.rectangle.on.rectangle"
        }
    }

    var specimen: Bool { rawValue.hasPrefix("specimen") }

    @MainActor @ViewBuilder
    var screen: some View {
        switch self {
        case .foundations: CatalogFoundations()
        case .identity: CatalogIdentity()
        case .lists: CatalogLists()
        case .controls: CatalogControls()
        case .surfaces: CatalogSurfaces()
        case .agentViews: CatalogComponentViews()
        case .terminal: CatalogTerminal()
        case .specimenHome: SpecimenHome()
        case .specimenSettings: SpecimenSettings()
        case .specimenChat: SpecimenChat()
        case .specimenSheet: SpecimenSheetPage()
        }
    }
}

/// Every shared component in every state, and screens built only from
/// them, drawn with the person's own font, text size, and appearance. A
/// debug build opens it from Settings, or with `-catalog YES` (and
/// `-catalogPage ID` for one page, as `ios/tools/catalog-shots.sh` does).
struct CatalogView: View {
    @State private var path: [CatalogPage]

    init(page: CatalogPage? = nil) {
        _path = State(initialValue: page.map { [$0] } ?? [])
    }

    var body: some View {
        NavigationStack(path: $path) {
            CatalogIndex()
                .navigationDestination(for: CatalogPage.self) { page in
                    page.screen.navigationTitle(page.title).navigationBarTitleDisplayMode(.inline)
                }
        }
    }
}

/// The catalog's pages, as Settings lists its own.
struct CatalogIndex: View {
    var body: some View {
        List {
            Section {
                ForEach(CatalogPage.allCases.filter { !$0.specimen }) { link($0) }
            } footer: {
                Text("Colors, sizes, and motion come from design/mobile-tokens.json, shared with Android.")
            }
            Section("Specimen screens") {
                ForEach(CatalogPage.allCases.filter(\.specimen)) { link($0) }
            }
        }
        .navigationTitle("Design Catalog")
        .navigationBarTitleDisplayMode(.inline)
    }

    // A link that carries its page rather than a value: Settings' stack only
    // takes settings pages, so a value link pushed from there does nothing.
    private func link(_ page: CatalogPage) -> some View {
        NavigationLink {
            page.screen.navigationTitle(page.title).navigationBarTitleDisplayMode(.inline)
        } label: {
            Label { Text(page.title) } icon: { SettingsIcon(symbol: page.symbol, color: page.specimen ? .indigo : .pink) }
        }
    }
}

/// A titled group of examples on a catalog page.
struct CatalogSection<Content: View>: View {
    let title: String
    var note: String?
    @ViewBuilder let content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: Tokens.Space.m) {
            Text(title.uppercased()).font(.footnote.weight(.semibold)).foregroundStyle(.secondary)
            content
            if let note { Text(note).font(.footnote).foregroundStyle(.secondary) }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// A scrolling page of `CatalogSection`s.
struct CatalogPageScroll<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Tokens.Space.xxxl) { content }
                .padding(Tokens.Space.xl)
        }
        .background(Color(.systemGroupedBackground))
    }
}

/// A color with its name under it.
struct CatalogSwatch: View {
    let color: Color
    let name: String
    var symbol: String?

    var body: some View {
        VStack(spacing: Tokens.Space.xs) {
            RoundedRectangle(cornerRadius: Tokens.Radius.xs).fill(color)
                .frame(width: 44, height: 44)
                .overlay {
                    if let symbol {
                        Image(systemName: symbol).font(.system(size: Tokens.Icon.md, weight: .semibold)).foregroundStyle(.white)
                    }
                }
            Text(name).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
        }
        .frame(width: 64)
    }
}

extension View {
    /// Opens the Design Catalog over the window when launched with
    /// `-catalog YES`, at `-catalogPage ID` when given, and in
    /// `-catalogAppearance dark|light` when given, whatever Settings saved.
    func catalogOnLaunch() -> some View {
        modifier(CatalogOnLaunch())
    }
}

private struct CatalogOnLaunch: ViewModifier {
    /// The scheme `-catalogAppearance` names, so screenshots show the
    /// appearance they are named for.
    static var forcedScheme: ColorScheme? {
        switch UserDefaults.standard.string(forKey: "catalogAppearance")?.lowercased() {
        case "dark": .dark
        case "light": .light
        default: nil
        }
    }

    @Environment(AppModel.self) private var model
    @State private var shown = UserDefaults.standard.bool(forKey: "catalog")

    func body(content: Content) -> some View {
        content.fullScreenCover(isPresented: $shown) {
            CatalogView(page: UserDefaults.standard.string(forKey: "catalogPage").flatMap(CatalogPage.init))
                .environment(model)
                .modifier(Appearance(forced: Self.forcedScheme))
        }
    }
}
#endif
