import PDFKit
import os

struct LiveFeed {
    var document: (path: String, changed: IndexSet)?
    var pages: [Int: Data] = [:]
    var provisional: IndexSet = []
    var reading: Task<Void, Never>?
    var follow: ForwardLoc?
    weak var shown: PDFDocument?
}

nonisolated struct LivePages {
    var pages: [Int: PDFPage] = [:]
    var count: Int?
    var covers: [Int: CGImage] = [:]

    mutating func take(_ page: PDFPage, from document: PDFDocument, at index: Int, into target: Int) {
        document.removePage(at: index)
        page.hideLinkBorders()
        _ = page.string // Prime PDFKit's text cache before insertion on the main thread.
        pages[target] = page
    }
}

extension PDFController {
    /// Past this many changed pages, showing the whole new document is cheaper: a swap costs 7–15 ms on the main thread
    /// and replacing a page 1–2 ms.
    static let changedInPlace = 8

    func showLive(_ live: LiveDocument) {
        var changed = feed.document?.changed ?? []
        for range in live.changed { changed.insert(integersIn: range.first...range.last) }
        // An undo can leave a provisional page out of the changes since the previous full PDF. Read it from this PDF
        // whether its individual update is queued, loading or already shown.
        changed.formUnion(feed.provisional)
        feed.document = (live.path, changed)
        feed.pages = [:]
        feed.provisional = []
        readLive()
    }

    func showLive(_ live: LivePage) {
        feed.pages[live.page] = live.pdf
        feed.provisional.insert(live.page)
        readLive()
    }

    func stopLive() {
        feed.reading?.cancel()
        feed = LiveFeed()
    }

    private func readLive() {
        guard feed.reading == nil else { return }
        feed.reading = Task { [weak self] in
            while let self, !Task.isCancelled {
                if let document = feed.document.take() {
                    await readLive(URL(filePath: document.path), changed: document.changed)
                } else if !feed.pages.isEmpty {
                    let pages = feed.pages
                    feed.pages = [:]
                    if let live = await Self.loadPages(pages, covering: view.coverPages), !Task.isCancelled { replace(live) }
                } else {
                    break
                }
                // A read stopped while it loaded leaves the feed alone, as it belongs to the next read by then.
                guard !Task.isCancelled else { return }
                if feed.document == nil, feed.pages.isEmpty, let loc = feed.follow.take() { follow(loc, later: false) }
            }
            if !Task.isCancelled { self?.feed.reading = nil }
        }
    }

    private func readLive(_ url: URL, changed: IndexSet) async {
        let shown = view.document, wanted = view.coverPages
        if shown != nil, shown === feed.shown, changed.count <= Self.changedInPlace {
            let live = await Self.loadPages(changed, of: url, covering: wanted)
            guard !Task.isCancelled else { return }
            guard let live else { return feed.shown = nil }
            replace(live)
        } else {
            let loaded = await Self.loadDocument(url, covering: wanted)
            guard !Task.isCancelled else { return }
            guard let loaded else { return feed.shown = nil }
            signposts.withIntervalSignpost("live.document") { show(loaded.document, covers: loaded.covers) }
            feed.shown = loaded.document
        }
    }

    func replace(_ live: LivePages) {
        let interval = signposts.beginInterval("live.page")
        defer { signposts.endInterval("live.page", interval) }
        guard let document = view.document else { return }
        var removed: [PDFPage] = []
        view.covering(live.covers) {
            for (index, page) in live.pages.sorted(by: { $0.key < $1.key }) {
                if let old = document.page(ifAt: index) {
                    document.insert(page, at: index)
                    document.removePage(at: index + 1)
                    removed.append(old)
                } else if live.count != nil, index == document.pageCount {
                    document.insert(page, at: index)
                }
            }
            while let count = live.count, document.pageCount > count, let last = document.page(at: document.pageCount - 1) {
                document.removePage(at: document.pageCount - 1)
                removed.append(last)
            }
        }
        if let mark = view.mark, removed.contains(mark.page) { view.removeMark() }
        if view.currentSelection?.pages.contains(where: removed.contains) == true { view.clearSelection() }
        pageChanged()
        view.find.pagesChanged()
    }

    @concurrent private static func loadPages(_ changed: IndexSet, of url: URL, covering wanted: CoverPages) async -> sending LivePages? {
        guard let data = try? Data(contentsOf: url), let document = PDFDocument(data: data), document.pageCount > 0 else { return nil }
        var live = LivePages(count: document.pageCount)
        live.covers = SyncPDFView.covers(CoverPages(indices: wanted.indices.filter(changed.contains), scale: wanted.scale, space: wanted.space), of: document)
        for index in changed.reversed() {
            guard let page = document.page(ifAt: index) else { continue }
            live.take(page, from: document, at: index, into: index)
        }
        return live
    }

    @concurrent static func loadPages(_ pdfs: [Int: Data], covering wanted: CoverPages) async -> sending LivePages? {
        var live = LivePages()
        for (index, pdf) in pdfs {
            guard let document = PDFDocument(data: pdf), let page = document.page(at: 0) else { continue }
            if wanted.indices.contains(index) {
                live.covers[index] = SyncPDFView.covers(CoverPages(indices: [0], scale: wanted.scale, space: wanted.space), of: document)[0]
            }
            live.take(page, from: document, at: 0, into: index)
        }
        return live
    }
}
