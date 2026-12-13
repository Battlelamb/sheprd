import SheprdRemoteCore
import UIKit

/// The Library's previews: in memory, then on disk, then from a computer
/// that listed the item. An id names one picture for good.
@MainActor
final class LibraryPreviews {
    static let shared = LibraryPreviews()

    private let images: NSCache<NSString, UIImage> = {
        let cache = NSCache<NSString, UIImage>()
        cache.countLimit = 200
        return cache
    }()

    /// The preview if it was drawn lately, so a row scrolled back shows it
    /// at once.
    func known(_ id: String) -> UIImage? { images.object(forKey: id as NSString) }

    func image(_ entry: LibraryEntry, fleet: Fleet) async -> UIImage? {
        if let image = known(entry.id) { return image }
        guard entry.item.hasThumb else { return nil }
        if entry.sources.contains(where: DemoFleet.owns) {
            let image = DemoLibrary.picture(entry.item, side: 480)
            images.setObject(image, forKey: entry.id as NSString)
            return image
        }
        let cache = fleet.cache
        let id = entry.id
        let sources = entry.sources
        let kept = await Task.detached(priority: .userInitiated) { () -> UIImage? in
            for device in sources {
                if let data = cache.libraryPreview(id, device: device), let image = UIImage(data: data) {
                    return image.preparingForDisplay() ?? image
                }
            }
            return nil
        }.value
        if let kept {
            images.setObject(kept, forKey: id as NSString)
            return kept
        }
        guard !Task.isCancelled, let (device, jpeg) = await fleet.libraryPreview(entry) else { return nil }
        let read = await Task.detached(priority: .userInitiated) { () -> UIImage? in
            UIImage(data: jpeg).map { $0.preparingForDisplay() ?? $0 }
        }.value
        guard let drawn = read else { return nil }
        cache.save(libraryPreview: jpeg, id: id, device: device)
        images.setObject(drawn, forKey: id as NSString)
        return drawn
    }
}

/// Files owned by the open viewer. Releasing a PreviewFile removes its temporary copy.
@MainActor
@Observable
final class LibraryDownloads {
    enum Step {
        case loading
        case ready(PreviewFile)
        case purged
        case failed(String)
    }

    private(set) var steps: [String: Step] = [:]

    func file(_ id: String) -> PreviewFile? {
        if case let .ready(file)? = steps[id] { file } else { nil }
    }

    /// A long swipe through the Library should not keep every full-size picture.
    func keepPictures(_ near: Set<String>) {
        steps = steps.filter { id, step in
            if case .ready = step { return near.contains(id) }
            return true
        }
    }

    func isPurged(_ entry: LibraryEntry) -> Bool {
        if case .purged? = steps[entry.id] { true } else { !entry.item.kept }
    }

    func problem(_ id: String) -> String? {
        if case let .failed(problem)? = steps[id] { problem } else { nil }
    }

    func load(_ entry: LibraryEntry, fleet: Fleet) async {
        let id = entry.id
        switch steps[id] {
        case .ready?, .purged?: return
        case .loading?, .failed?, nil: break
        }
        guard entry.item.kept else {
            steps[id] = .purged
            return
        }
        steps[id] = .loading
        do {
            let file = try await fleet.libraryFile(entry)
            steps[id] = .ready(file)
        } catch LibraryFileError.purged {
            steps[id] = .purged
        } catch {
            if LibraryFeed.isCancelled(error) {
                steps[id] = nil
            } else {
                steps[id] = .failed(error.localizedDescription)
            }
        }
    }
}
