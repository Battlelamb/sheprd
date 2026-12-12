import SheprdFleetLog
import SwiftUI
import UIKit
import WebKit

/// An agent's closed ```` ```mermaid ```` or DOT fence drawn as the desktop
/// draws it (`FenceDiagram`), with a Diagram | Source switch and Copy as
/// the desktop's card has. Tapping the picture opens it full screen to
/// zoom. It keeps the diagram's proportions at the column's width, at most
/// `maxHeight` points tall, so it never grows once shown. Callers route
/// here fences `FenceDiagram.draws` accepts; the drawing runs off the main
/// thread, the fence showing as code until it is ready, and for good when
/// the library refuses it. The palette follows the light or dark appearance.
struct DiagramFenceCard: View {
    static let maxHeight: CGFloat = 480
    @Environment(\.colorScheme) private var colorScheme
    let language: String
    let text: String
    @State private var drawn: Drawn?

    /// What one fence in one palette drew; nil `diagram` stays code.
    private struct Drawn: Equatable {
        let text: String
        let dark: Bool
        let diagram: FenceDiagram?
    }

    var body: some View {
        let dark = colorScheme == .dark
        let diagram = shown(dark: dark)
        Group {
            if let diagram {
                DiagramCard(language: language, text: text, diagram: diagram)
            } else {
                CodeBlock(language: language, text: text)
            }
        }
        .task(id: "\(dark)\n\(text)") { await draw(dark: dark) }
    }

    /// The diagram drawn for this text and palette, by this card or kept
    /// from an earlier one, so a row scrolled back draws at once.
    private func shown(dark: Bool) -> FenceDiagram? {
        if let drawn, drawn.text == text, drawn.dark == dark { return drawn.diagram }
        return FenceDiagram.kept(language: language, source: text, dark: dark) ?? nil
    }

    private func draw(dark: Bool) async {
        if let kept = FenceDiagram.kept(language: language, source: text, dark: dark) {
            drawn = Drawn(text: text, dark: dark, diagram: kept)
            return
        }
        let (language, text) = (language, text)
        let diagram = await Task.detached(priority: .userInitiated) {
            FenceDiagram.render(language: language, source: text, dark: dark)
        }.value
        guard !Task.isCancelled else { return }
        drawn = Drawn(text: text, dark: dark, diagram: diagram)
    }
}

private struct DiagramCard: View {
    @Environment(\.appFont) private var appFont
    let language: String
    let text: String
    let diagram: FenceDiagram
    @State private var source = false
    @State private var zoomed = false
    @State private var copied = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Picker("View", selection: $source) {
                    Text("Diagram").tag(false)
                    Text("Source").tag(true)
                }
                .pickerStyle(.segmented).fixedSize().controlSize(.small)
                Text(verbatim: language).font(appFont.codeFont(size: 12, relativeTo: .caption)).foregroundStyle(.secondary)
                Spacer()
                Button(copied ? "Copied" : "Copy", systemImage: copied ? "checkmark" : "doc.on.doc") {
                    UIPasteboard.general.string = text
                    copied = true
                    Task {
                        try? await Task.sleep(for: .seconds(1.5))
                        copied = false
                    }
                }
                .font(.caption).labelStyle(.titleAndIcon)
                .haptic(.success, trigger: copied) { _, now in now }
            }
            .padding(.horizontal, 12).padding(.top, 8).padding(.bottom, 6)
            if source {
                ScrollView(.horizontal, showsIndicators: false) {
                    Text(text).font(appFont.codeFont(size: 13, relativeTo: .footnote)).textSelection(.enabled)
                        .fixedSize(horizontal: true, vertical: false)
                        .padding(.horizontal, 12).padding(.bottom, 10)
                }
            } else {
                Button { zoomed = true } label: {
                    DiagramPicture(svg: diagram.svg, zoomable: false)
                        .aspectRatio(diagram.width / diagram.height, contentMode: .fit)
                        .frame(maxWidth: diagram.width, maxHeight: min(DiagramFenceCard.maxHeight, diagram.height))
                        .frame(maxWidth: .infinity)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .padding(.horizontal, 8).padding(.bottom, 8)
                .accessibilityLabel(Text("\(language) diagram"))
                .accessibilityHint("Opens it full screen")
            }
        }
        .background(.fill.quinary, in: .rect(cornerRadius: 12))
        .fullScreenCover(isPresented: $zoomed) {
            DiagramViewer(language: language, text: text, diagram: diagram)
        }
    }
}

/// The diagram full screen, pinched to zoom.
private struct DiagramViewer: View {
    @Environment(\.dismiss) private var dismiss
    let language: String
    let text: String
    let diagram: FenceDiagram

    var body: some View {
        NavigationStack {
            DiagramPicture(svg: diagram.svg, zoomable: true)
                .ignoresSafeArea(edges: .bottom)
                .navigationTitle(Text(verbatim: language))
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("Close", systemImage: "xmark") { dismiss() }
                    }
                    ToolbarItem(placement: .primaryAction) {
                        Button("Copy", systemImage: "doc.on.doc") {
                            UIPasteboard.general.string = text
                            UINotificationFeedbackGenerator().notificationOccurred(.success)
                        }
                    }
                }
        }
    }
}

/// The SVG in a web view with no scripts, network, or storage, on a clear
/// background. In the chat it takes no touches, so the chat scrolls through
/// it; full screen it pans and zooms.
private struct DiagramPicture: UIViewRepresentable {
    let svg: String
    let zoomable: Bool

    func makeUIView(context: Context) -> WKWebView {
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        configuration.defaultWebpagePreferences.allowsContentJavaScript = false
        let view = WKWebView(frame: .zero, configuration: configuration)
        view.isOpaque = false
        view.backgroundColor = .clear
        view.scrollView.backgroundColor = .clear
        view.isUserInteractionEnabled = zoomable
        view.scrollView.isScrollEnabled = zoomable
        view.scrollView.bounces = zoomable
        view.scrollView.contentInsetAdjustmentBehavior = .never
        return view
    }

    func updateUIView(_ view: WKWebView, context: Context) {
        guard context.coordinator.shown != svg else { return }
        context.coordinator.shown = svg
        view.loadHTMLString(Self.page(svg, zoomable: zoomable), baseURL: nil)
    }

    func makeCoordinator() -> Coordinator { Coordinator() }

    final class Coordinator {
        var shown: String?
    }

    /// The SVG scaled to the view's width, centered; zoomable lets the
    /// person pinch up to 5x.
    static func page(_ svg: String, zoomable: Bool) -> String {
        let scale = zoomable ? "maximum-scale=5, user-scalable=yes" : "maximum-scale=1, user-scalable=no"
        return """
        <!doctype html><html><head>
        <meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'">
        <meta name="viewport" content="width=device-width, initial-scale=1, \(scale)">
        <style>html,body{margin:0;height:100%;background:transparent}
        body{display:flex;align-items:center;justify-content:center}
        svg{width:100%;height:100%;max-width:100%;max-height:100%}</style>
        </head><body>\(svg)</body></html>
        """
    }
}
