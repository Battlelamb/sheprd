// Only the app edits labels. The share extension also builds RemoteClient.swift.
extension RemoteClient {
    func saveLabels(_ edit: LabelEdit, bearer: String) async throws {
        let _: EmptyAnswer = try await send("POST", "/api/v2/labels", body: edit, bearer: bearer)
    }
}
