import SheprdRemoteCore
import SwiftUI

/// Native scrollable, selectable viewer for UTF-8 text files opened from chat
/// links or the Library, following Dynamic Type and the active color scheme.
struct TextFilePreview: View {
    let text: String
    let filename: String

    var body: some View {
        ScrollView {
            Text(verbatim: text)
                .font(TextFile.isProse(filename) ? .body : .system(.callout, design: .monospaced))
                .foregroundStyle(.primary)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, Tokens.Space.xl)
                .padding(.vertical, Tokens.Space.l)
        }
        .background(Color(uiColor: .systemBackground))
    }

    /// Reads and validates a downloaded file off the main thread, rejecting
    /// files larger than `TextFile.maxPreviewBytes` before allocating memory.
    static func load(_ url: URL) async -> TextFile.Decoded {
        await Task.detached(priority: .userInitiated) {
            if let size = try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize,
               size > TextFile.maxPreviewBytes {
                return .tooLarge
            }
            guard let data = try? Data(contentsOf: url) else { return .binary }
            return TextFile.decode(data)
        }.value
    }
}
