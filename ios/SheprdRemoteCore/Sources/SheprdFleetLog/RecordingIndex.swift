import Foundation
import SheprdRemoteCore

/// Only the sample table crosses the bridge. Screen pixels stay in the local file.
public enum RecordingIndex {
    private struct Request: Encodable {
        let call = "recording_index"
        let width: Int
        let height: Int
        let end: Int
        let samples: [[Int]]
    }

    private struct Answer: Decodable {
        let header: String
        let index: String
    }

    public static func finish(_ output: FileHandle, width: Int, height: Int, end: Int, samples: [[Int]]) throws {
        let request = Request(width: width, height: height, end: end, samples: samples)
        let answer = try JSONDecoder().decode(Answer.self, from: FleetLogFFI.call(request))
        guard let header = Base64URL.decode(answer.header), header.count == 40,
              let index = Base64URL.decode(answer.index) else { throw FleetLogError.call }
        try output.write(contentsOf: index)
        try output.seek(toOffset: 0)
        try output.write(contentsOf: header)
    }
}
