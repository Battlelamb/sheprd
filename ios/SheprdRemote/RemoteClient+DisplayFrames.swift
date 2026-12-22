import Foundation
import SheprdRemoteCore

extension RemoteClient {
    /// Fetches one scaled live VM frame (`GET /api/v2/machines/{name}/frame`),
    /// returning `.unchanged` (0-byte `304 Not Modified`) when the screen matches `since`.
    func machineFrame(
        name: String,
        hostId: String? = nil,
        width: Int,
        quality: Int,
        since: String?,
        bearer: String
    ) async throws -> MachineFrameResult {
        var params = ["width": "\(width)", "quality": "\(quality)"]
        if let hostId, !hostId.isEmpty {
            params["host"] = hostId
        }
        if let since, !since.isEmpty {
            params["since"] = since
        }
        return try await fetchFrame(
            path: "/api/v2/machines/\(Self.segment(name))/frame",
            params: params,
            since: since,
            bearer: bearer
        )
    }

    /// Fetches one scaled live remote host or Android display frame (`GET /api/v2/displays/{id}/frame`).
    func displayFrame(
        id: String,
        width: Int,
        quality: Int,
        since: String?,
        bearer: String
    ) async throws -> MachineFrameResult {
        var params = ["width": "\(width)", "quality": "\(quality)"]
        if let since, !since.isEmpty {
            params["since"] = since
        }
        return try await fetchFrame(
            path: "/api/v2/displays/\(Self.segment(id))/frame",
            params: params,
            since: since,
            bearer: bearer
        )
    }

    func sharedMacFrame(id: UUID, since: String?, bearer: String) async throws -> MachineFrameResult {
        var params = ["id": id.uuidString]
        if let since { params["since"] = since }
        return try await fetchFrame(path: "/api/v2/host-sharing/frame", params: params, since: since, bearer: bearer)
    }

    private func fetchFrame(
        path: String,
        params: [String: String],
        since: String?,
        bearer: String
    ) async throws -> MachineFrameResult {
        guard let url = URL(string: origin + "\(path)?\(Self.query(params))") else {
            throw RemoteError.unreachable
        }
        var request = URLRequest(url: url)
        request.timeoutInterval = 15
        request.setValue("Bearer \(bearer)", forHTTPHeaderField: "Authorization")
        if let since, !since.isEmpty {
            request.setValue("\"\(since)\"", forHTTPHeaderField: "If-None-Match")
        }
        let (data, response) = try await session.data(for: Self.tagged(request))
        guard let http = response as? HTTPURLResponse else {
            throw RemoteError.unreachable
        }
        let etag = (http.value(forHTTPHeaderField: "ETag") ?? since ?? "")
            .trimmingCharacters(in: CharacterSet(charactersIn: "\" "))
        let screenWidth = Int(http.value(forHTTPHeaderField: "X-Sheprd-Screen-Width") ?? "") ?? 0
        let screenHeight = Int(http.value(forHTTPHeaderField: "X-Sheprd-Screen-Height") ?? "") ?? 0
        if http.statusCode == 304 {
            return .unchanged(hash: etag, screenWidth: screenWidth, screenHeight: screenHeight)
        }
        if http.statusCode == 200, !data.isEmpty {
            return .image(data: data, hash: etag, screenWidth: screenWidth, screenHeight: screenHeight)
        }
        if http.statusCode == 401 || http.statusCode == 403 {
            throw LinkError.unauthorized
        }
        let message = (try? JSONDecoder().decode([String: String].self, from: data))?["error"]
            ?? "Couldn't load virtual machine frame (HTTP \(http.statusCode))."
        throw RemoteError.status(http.statusCode, message)
    }
}
