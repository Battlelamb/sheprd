import Foundation
import SheprdRemoteCore

/// Draw one preview at a time, off the UI thread, with the same Rust
/// renderer as the desktop. No pairing or network connection is needed.
public actor UsageCardRenderer {
    public static let shared = UsageCardRenderer()

    public func draw(_ summary: UsageSummary, design: CostCardDesign) throws -> Data {
        try render(Request(call: "cost_card", design: design.rawValue, summary: summary))
    }

    public func draw(_ summary: YouSummary, design: YouCardDesign) throws -> Data {
        try render(Request(call: "you_card", design: design.rawValue, summary: summary))
    }

    public func replayFrame(_ summary: YouSummary, frame: Int, thumbnail: Bool = false) throws -> Data {
        try render(Request(call: "you_card", design: YouCardDesign.replay.rawValue, summary: summary, frame: frame, thumbnail: thumbnail))
    }

    private struct Request<Summary: Encodable>: Encodable {
        let call: String
        let design: String
        let summary: Summary
        var frame: Int?
        var thumbnail: Bool?
    }

    private struct Answer: Decodable {
        let png: Data
    }

    private func render(_ request: some Encodable) throws -> Data {
        try Task.checkCancellation()
        let answer = try FleetLogFFI.call(request)
        return try JSONDecoder().decode(Answer.self, from: answer).png
    }
}
