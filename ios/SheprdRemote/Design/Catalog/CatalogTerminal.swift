#if DEBUG
import SheprdTerminal
import SwiftUI

/// The terminal's own parts, on the dark chrome terminals always have.
struct CatalogTerminal: View {
    @State private var theme = TermTheme.named(nil).id

    var body: some View {
        CatalogPageScroll {
            CatalogSection(title: "TermKeyCap", note: "At rest, held for the next key, and locked until tapped again.") {
                TermKeyRow {
                    TermKeyCap(label: "ctrl", modifier: true)
                    TermKeyCap(label: "ctrl", modifier: true, held: true)
                    TermKeyCap(label: "ctrl", modifier: true, held: true, locked: true)
                    TermKeyCap(label: "^C", tint: .red)
                }
            }
            CatalogSection(title: "TermJoystickKey", note: "At rest, pressed, and sending each arrow. Further from the key repeats faster.") {
                TermKeyRow {
                    TermJoystickKey()
                    TermJoystickKey(held: true)
                    ForEach(TermJoystick.Direction.allCases, id: \.self) { TermJoystickKey(direction: $0, held: true) }
                }
            }
            CatalogSection(title: "TermSizePill", note: "During a pinch and for 1.2 seconds after.") {
                TermSizePill(columns: 52, rows: 38, points: 12)
            }
            CatalogSection(title: "TermPaneDots", note: "The panes of a tab with several, while swiping and for 1.5 seconds after.") {
                HStack(spacing: Tokens.Space.xl) {
                    TermPaneDots(count: 3, index: 0)
                    TermPaneDots(count: 3, index: 2)
                }
            }
            CatalogSection(title: "TermThemeCard", note: "The theme's own colors. The selected one is outlined and marked.") {
                LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: Tokens.Space.m), count: 2), spacing: Tokens.Space.m) {
                    ForEach(["sheprd-dark", "catppuccin-frappe", "gruvbox-dark", "github-light-default"], id: \.self) { id in
                        Button { theme = id } label: { TermThemeCard(theme: .named(id), selected: theme == id) }
                            .buttonStyle(.plain)
                    }
                }
            }
        }
        .environment(\.colorScheme, .dark)
    }
}
#endif
