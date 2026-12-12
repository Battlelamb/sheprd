import Photos
import SwiftUI
import UIKit

/// Saves pictures and videos to Photos, which asks the person first and
/// shows the app nothing that is there. Off the main actor, as Photos runs
/// its change block on a queue of its own.
enum LibrarySaver {
    struct Denied: Error, LocalizedError {
        var errorDescription: String? {
            String(localized: "Allow Sheprd to add to Photos in Settings > Privacy & Security > Photos.")
        }
    }

    private static func requestAccess() async throws {
        let status = await PHPhotoLibrary.requestAuthorization(for: .addOnly)
        guard status == .authorized || status == .limited else { throw Denied() }
    }

    static func saveImageToPhotos(_ png: Data) async throws {
        try await requestAccess()
        try await PHPhotoLibrary.shared().performChanges {
            PHAssetCreationRequest.forAsset().addResource(with: .photo, data: png, options: nil)
        }
    }

    static func saveToPhotos(_ file: URL, video: Bool) async throws {
        try await requestAccess()
        try await PHPhotoLibrary.shared().performChanges {
            PHAssetCreationRequest.forAsset().addResource(with: video ? .video : .photo, fileURL: file, options: nil)
        }
    }
}

/// The system's Save to Files sheet for one file, which it copies.
struct FileSavePicker: UIViewControllerRepresentable {
    let url: URL

    func makeUIViewController(context: Context) -> UIDocumentPickerViewController {
        UIDocumentPickerViewController(forExporting: [url], asCopy: true)
    }

    func updateUIViewController(_ controller: UIDocumentPickerViewController, context: Context) {}
}
