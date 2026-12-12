import SwiftUI

struct ReviewThreadLabel: View {
    let location: String
    let resolved: Bool
    let outdated: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: Tokens.Space.xs) {
            Text(location).font(.footnote.monospaced())
            Label(resolved ? "Resolved" : "Open", systemImage: resolved ? "checkmark.circle" : "bubble.left")
                .font(.subheadline.weight(.semibold))
            if outdated { Label("Outdated", systemImage: "clock").font(.caption).foregroundStyle(.secondary) }
        }
    }
}

struct ReviewDestination: View {
    let account: String
    let target: String
    let head: String

    var body: some View {
        VStack(alignment: .leading, spacing: Tokens.Space.xs) {
            Label("GitHub · @\(account)", systemImage: "person.crop.circle").font(.headline)
            Text(target).font(.subheadline)
            Text(head).font(.caption.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
        }
    }
}
