import SheprdRemoteCore
import SheprdTerminal
import SwiftUI

/// Settings > Terminal: the theme and the font of every terminal, whatever
/// the app's appearance.
struct TerminalSettingsView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        let store = model.termLook
        List {
            Section {
                LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: Tokens.Space.m), count: 2), spacing: Tokens.Space.m) {
                    ForEach(TermTheme.all) { theme in
                        Button { store.theme = theme } label: {
                            TermThemeCard(theme: theme, font: store.look.font, selected: store.theme.id == theme.id)
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("theme-\(theme.id)")
                    }
                }
                // Clear of the section's rounded corners, which clip.
                .listRowInsets(EdgeInsets(top: Tokens.Space.s, leading: Tokens.Space.s, bottom: Tokens.Space.s, trailing: Tokens.Space.s))
                .listRowBackground(Color.clear)
            } header: {
                Text("Theme")
            } footer: {
                Text("Used in light and dark appearance. Colors a program sets itself stay.")
            }
            .haptic(.selection, trigger: store.theme.id)
            Section {
                Picker("Font", selection: Bindable(store).font) {
                    ForEach(TermFont.choices) { Text($0.title).tag($0) }
                }
                .accessibilityIdentifier("terminal-font")
            }
        }
        .navigationTitle("Terminal")
        .navigationBarTitleDisplayMode(.inline)
    }
}
