import SheprdFleetLog
import SheprdRemoteCore
import SwiftUI

/// Shares the You card of exactly the summary the You page shows: one
/// computer's, or every computer's added up. The summary is taken once it
/// is read and kept while the sheet is open, so the card and its text
/// always show the same numbers.
struct YouShareSheet: View {
    let source: YouSource
    let range: YouSummary.Range
    /// Only needed when the phone has no summary yet.
    let online: [String]

    @Environment(AppModel.self) private var model
    @State private var content: CardContent?
    @State private var summary: YouSummary?

    static let designKey = "youCardDesign"

    private var you: YouSummaryStore { YouSummaryStore.shared }

    var body: some View {
        let demo = source.devices.contains { DemoFleet.owns($0) }
        Group {
            if case .one(let device) = source, you.tooOld.contains(device), you.summary(source, range: range) == nil, summary == nil {
                EmptyState(
                    symbol: "arrow.down.circle",
                    title: "Update Sheprd",
                    message: "Update Sheprd on this computer to share your use of it."
                )
            } else {
                CardShareSheet(
                    store: ShareCards.you,
                    source: cardSource,
                    content: content,
                    readingSummary: you.loading(source, range: range),
                    summaryFailure: you.failure(source, range: range).map { "Could not read your history: \($0)" },
                    readingNote: "Reading your history…",
                    designKey: Self.designKey,
                    reload: { await read(force: true) },
                    previewFrame: { [summary] index in
                        guard let summary else { throw CancellationError() }
                        return try await UsageCardRenderer.shared.replayFrame(summary, frame: index, thumbnail: true)
                    },
                    makeVideo: { [summary] progress in
                        guard let summary else { throw CancellationError() }
                        return try await ReplayEncoder.movie(summary, progress: progress)
                    },
                    fetch: { [summary, demo] design in
                        guard let summary else { throw CancellationError() }
                        return try await UsageCardFetch.you(design, summary: summary, demo: demo)
                    }
                )
            }
        }
        .task(id: source) { await read(force: false) }
        .onChange(of: you.summary(source, range: range), initial: true) { _, shown in
            take(shown)
        }
        .onChange(of: you.loading(source, range: range)) { _, _ in
            take(you.summary(source, range: range))
        }
    }

    /// Who draws the card and of which range.
    private var cardSource: String {
        switch source {
        case .one(let device): "\(device)/\(range.rawValue)"
        case .all: "all/\(range.rawValue)"
        }
    }

    /// Keep what the tab already showed, even during a background refresh.
    /// For a first read, allow the individual computers to finish loading.
    private func take(_ shown: YouSummary?, cached: Bool = false) {
        guard summary == nil, let shown, cached || !you.loading(source, range: range) else { return }
        summary = shown
        content = CardContent(shown, text: YouFormat.shareText)
    }

    private func read(force: Bool) async {
        if !force, let cached = you.summary(source, range: range) {
            take(cached, cached: true)
            return
        }
        await you.load(source, range: range, online: online, model: model, force: force)
        take(you.summary(source, range: range))
    }
}
