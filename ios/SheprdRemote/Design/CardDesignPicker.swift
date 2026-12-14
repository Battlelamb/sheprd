import SheprdRemoteCore
import SwiftUI
import UIKit

/// Where a card preview stands: being read, ready, failed with why, or
/// not drawn by this computer at all, with what to do about it.
enum CardPreviewPhase {
    case loading
    case ready(UIImage, png: Data)
    case failed(String)
    case unavailable(String)

    var image: UIImage? {
        if case let .ready(image, _) = self { image } else { nil }
    }

    /// Why this card cannot be shared, when it never will be as things stand.
    var unavailableReason: String? {
        if case let .unavailable(reason) = self { reason } else { nil }
    }
}

/// Compare every design together. Tapping a thumbnail picks the card,
/// and only the Share button sends it to the system share sheet.
struct CardDesignPicker<Design: ShareCardDesign>: View {
    @Binding var selection: Design
    let phase: (Design) -> CardPreviewPhase
    /// While true, the button shows progress and takes no second tap.
    var preparing = false
    /// A line over the button: what is still read, or what went wrong.
    var note: String?
    var shareTitle = "Share"
    var copyImage: () -> Void = {}
    var saveImage: () -> Void = {}
    var saving = false
    let share: () -> Void

    var body: some View {
        let compact = Design.allCases.count > 4
        let actionTitle = selection.isVideo ? "Share Video" : shareTitle
        VStack(spacing: Tokens.Space.xl) {
            LazyVGrid(
                columns: Array(repeating: GridItem(.flexible(), spacing: Tokens.Space.l), count: compact ? 3 : 2),
                spacing: Tokens.Space.l
            ) {
                ForEach(Design.allCases) { design in
                    Button { selection = design } label: {
                        CardPreview(design: design, phase: phase(design), selected: design == selection, compact: compact)
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(design == selection ? .isSelected : [])
                }
            }
            .disabled(preparing || saving)
            VStack(spacing: Tokens.Space.m) {
                if compact {
                    Text(phase(selection).unavailableReason ?? selection.blurb)
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
                if let note {
                    Text(note)
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                }
                HStack(spacing: Tokens.Space.m) {
                    Button(action: copyImage) {
                        Text(selection.isVideo ? "Copy Cover" : "Copy Image").frame(maxWidth: .infinity)
                    }
                    Button(action: saveImage) {
                        if saving && !selection.isVideo {
                            ProgressView("Saving…").frame(maxWidth: .infinity)
                        } else {
                            Text(selection.isVideo ? "Save Video" : "Save Image").frame(maxWidth: .infinity)
                        }
                    }
                }
                .buttonKind(.secondary)
                .disabled(preparing || saving || phase(selection).image == nil)
                Button(action: share) {
                    HStack(spacing: Tokens.Space.s) {
                        if preparing || (saving && selection.isVideo) {
                            ProgressView().controlSize(.small)
                        } else {
                            Image(systemName: "square.and.arrow.up")
                        }
                        Text(preparing ? "Preparing card…" : actionTitle)
                    }
                    .font(.body.weight(.semibold))
                    .frame(maxWidth: .infinity, minHeight: Tokens.Size.tapTargetIOS)
                }
                .buttonKind(.prominent)
                .disabled(preparing || saving || phase(selection).unavailableReason != nil)
                .accessibilityLabel(preparing ? "Preparing card…" : actionTitle)
                .accessibilityHint("Shares the \(selection.title) card")
            }
        }
        .padding(.horizontal, Tokens.Space.xl)
        .haptic(.selection, trigger: selection)
    }
}

/// The common preview area aligns the titles across landscape and portrait cards.
private struct CardPreview<Design: ShareCardDesign>: View {
    let design: Design
    let phase: CardPreviewPhase
    let selected: Bool
    let compact: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: Tokens.Space.xs) {
            Color.clear.aspectRatio(compact ? 0.88 : 1.4, contentMode: .fit)
                .overlay {
                    Color(uiColor: .tertiarySystemFill)
                        .aspectRatio(design.aspectRatio, contentMode: .fit)
                        .overlay { preview }
                        .clipShape(.rect(cornerRadius: Tokens.Radius.xs))
                }
            HStack(spacing: Tokens.Space.xs) {
                Text(design.title).font(.subheadline.weight(.semibold)).minimumScaleFactor(0.8)
                Spacer(minLength: 0)
                if selected {
                    Image(systemName: "checkmark.circle.fill").foregroundStyle(.tint)
                }
            }
            if !compact {
                Text(description)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .multilineTextAlignment(.leading)
        .padding(Tokens.Space.m)
        .background(
            selected ? Color.accentColor.opacity(Tokens.Opacity.selected) : Color(uiColor: .secondarySystemGroupedBackground),
            in: .rect(cornerRadius: Tokens.Radius.md)
        )
        .overlay {
            RoundedRectangle(cornerRadius: Tokens.Radius.md)
                .strokeBorder(selected ? Color.accentColor : Color(uiColor: .separator), lineWidth: selected ? 2 : 1)
        }
        .contentShape(.rect(cornerRadius: Tokens.Radius.md))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(design.title) card")
        .accessibilityValue(isLoading ? "Loading" : description)
    }

    @ViewBuilder
    private var preview: some View {
        switch phase {
        case let .ready(image, _):
            Image(uiImage: image).resizable().scaledToFit()
        case .loading:
            ProgressView()
        case .failed, .unavailable:
            Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.secondary)
        }
    }

    private var isLoading: Bool {
        if case .loading = phase { true } else { false }
    }

    private var description: String {
        switch phase {
        case .loading, .ready: design.blurb
        case let .failed(reason), let .unavailable(reason): reason
        }
    }
}
