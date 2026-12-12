import PDFKit
import os
import SwiftUI

@Observable
final class PDFController: NSObject {
    private static let minScale: CGFloat = 0.1
    private static let maxScale: CGFloat = 8
    private static func label(_ scale: CGFloat) -> String { Double(scale).formatted(.percent.precision(.fractionLength(0))) }

    @ObservationIgnored let view = SyncPDFView()
    private(set) var page = 0
    private(set) var pageCount = 0
    private(set) var isLoading = false
    private(set) var scale: CGFloat = 1
    var zoom = Zoom.fitWidth
    var zoomLabel: String { Self.label(scale) }
    var widestZoomLabel: String { Self.label(Self.maxScale) }
    var canZoomIn: Bool { scale < Self.maxScale }
    var canZoomOut: Bool { scale > Self.minScale }

    @ObservationIgnored var restore: (zoom: Zoom, place: PdfPlace?)?
    @ObservationIgnored var onVisiblePages: (ClosedRange<Int>) -> Void = { _ in }
    @ObservationIgnored private var toldPages: ClosedRange<Int>?
    @ObservationIgnored private(set) var loading: Task<Void, Never>?
    @ObservationIgnored private var magnification: NSKeyValueObservation?
    @ObservationIgnored private weak var watched: NSScrollView?

    @ObservationIgnored var pendingReveal: (loc: ForwardLoc, source: SyncSource?)?
    @ObservationIgnored var revealing: Task<Void, Never>?
    @ObservationIgnored var feed = LiveFeed()

    override init() {
        super.init()
        view.backgroundColor = .untintedTextBackground
        view.pageBreakMargins.top = 0
        view.autoScales = true
        view.onResize = { [weak self] in
            guard let self else { return false }
            let refitsPage = zoom == .fitPage
            if refitsPage { fitPage() }
            restoreIfReady()
            if let pending = pendingReveal { reveal(pending.loc, from: pending.source) }
            return refitsPage
        }
        NotificationCenter.default.addObserver(self, selector: #selector(pageChanged), name: .PDFViewPageChanged, object: view)
        NotificationCenter.default.addObserver(self, selector: #selector(visiblePagesChanged), name: .PDFViewVisiblePagesChanged, object: view)
        NotificationCenter.default.addObserver(self, selector: #selector(scaleChanged), name: .PDFViewScaleChanged, object: view)
    }

    @objc func pageChanged() {
        guard let document = view.document else { return }
        pageCount = document.pageCount
        if let page = view.currentPage, let number = document.number(of: page) { self.page = number }
    }

    private var visiblePages: ClosedRange<Int>? {
        guard let document = view.document, view.hasShownArea else { return nil }
        let shown = view.visiblePages.compactMap(document.pageIndex)
        return shown.min().flatMap { first in shown.max().map { first...$0 } }
    }

    @objc func visiblePagesChanged() {
        guard let pages = visiblePages, pages != toldPages else { return }
        toldPages = pages
        onVisiblePages(pages)
    }

    private func watchScrollView() {
        guard let scrollView = view.pageScrollView, scrollView !== watched else { return }
        watched = scrollView
        scrollView.setAccessibilityLabel("PDF")
        view.matchScroller()
        // PDFViewScaleChanged comes only as a pinch ends; the scroll view's magnification follows each step.
        magnification = scrollView.observe(\.magnification, options: .initial) { [weak self] _, _ in
            MainActor.assumeIsolated { self?.scaleChanged() }
        }
    }

    @objc private func scaleChanged() {
        guard view.document != nil, view.hasShownArea else { return }
        scale = view.scaleFactor
        // A pinch keeps autoScales on until it ends: one back at the width fits again, one ending off it doesn't.
        if view.autoScales, abs(scale - view.scaleFactorForSizeToFit) < 0.001 {
            zoom = .fitWidth
        } else if zoom != .fitPage || abs(scale - pageScale) > 0.001 {
            zoom = .scale(Double(scale))
        }
    }

    private var pageScale: CGFloat {
        guard let page = view.currentPage else { return view.scaleFactor }
        let margins = view.pageBreakMargins, box = SyncPDFView.box
        let pageHeight = abs(page.bounds(for: box).size.applying(page.transform(for: box)).height)
        return min(view.shownHeight / (pageHeight + margins.top + margins.bottom), view.scaleFactorForSizeToFit)
    }

    func setScale(_ scale: CGFloat) {
        zoom = .scale(Double(scale))
        view.autoScales = false
        view.scaleFactor = scale
    }

    func zoom(in zoomIn: Bool) {
        zoom = .scale(Double(scale))
        if zoomIn { view.zoomIn(nil) } else { view.zoomOut(nil) }
    }

    func fitPage() {
        guard view.currentPage != nil, view.shownHeight > 0 else { return }
        if view.autoScales { view.autoScales = false }
        let scale = pageScale
        if view.scaleFactor != scale { view.scaleFactor = scale }
        zoom = .fitPage
    }

    func apply(_ zoom: Zoom) {
        switch zoom {
        case .fitWidth: fitWidth()
        case .fitPage: fitPage()
        case .scale(let scale): setScale(CGFloat(scale))
        }
    }

    func go(toPage number: Int) {
        if let document = view.document, let page = document.page(number: min(max(number, 1), document.pageCount)) { view.go(to: page) }
    }

    func fitWidth() {
        zoom = .fitWidth
        view.autoScales = true
    }

    private func restoreIfReady() {
        guard view.document != nil, view.hasShownArea, let restore = restore.take() else { return }
        apply(restore.zoom)
        if let place = restore.place { view.go(to: (place.page, CGPoint(x: place.x, y: place.y))) } else { view.goToStart() }
    }

    var keptZoom: Zoom { restore?.zoom ?? zoom }

    var keptPlace: PdfPlace? {
        if let restore { return restore.place }
        guard let place = view.hasShownArea ? view.shownPlace : view.lastPlace, view.document != nil else { return nil }
        return PdfPlace(page: place.index, x: place.point.x, y: place.point.y)
    }

    func load(_ url: URL?) -> Task<Void, Never> {
        let wanted = view.coverPages
        stopLive()
        isLoading = true
        return restart(&loading) { [self] in
            let loaded: LoadedPDF? = if let url { await Self.loadDocument(url, covering: wanted) } else { nil }
            guard !Task.isCancelled else { return }
            if let loaded { show(loaded.document, covers: loaded.covers) } else { clear() }
        }
    }

    /// Parses the PDF and touches every page here, off the main thread, so laying out the view doesn't have to. On 392
    /// pages that cut a swap's main-thread time from 23–28 ms to 7–8 ms.
    @concurrent static func loadDocument(_ url: URL, covering wanted: CoverPages = CoverPages()) async -> sending LoadedPDF? {
        signposts.withIntervalSignpost("pdf.load") {
            guard let data = try? Data(contentsOf: url), let document = PDFDocument(data: data), document.pageCount > 0 else { return nil }
            for index in 0..<document.pageCount { document.page(at: index)?.hideLinkBorders() }
            return LoadedPDF(document: document, covers: SyncPDFView.covers(wanted, of: document))
        }
    }

    func print(title: String, file: URL) {
        Task {
            guard let document = await Self.loadDocument(file)?.document,
                  let operation = document.printOperation(for: .shared, scalingMode: .pageScaleDownToFit, autoRotate: true),
                  let window = view.window else { return NSSound.beep() }
            operation.jobTitle = title
            operation.runModal(for: window, delegate: nil, didRun: nil, contextInfo: nil)
        }
    }

    func show(_ document: PDFDocument, covers: [Int: CGImage] = [:]) {
        let interval = signposts.beginInterval("pdf.show")
        defer { signposts.endInterval("pdf.show", interval) }
        isLoading = false
        loading?.cancel()
        revealing?.cancel()
        view.removeMark()
        view.clearBadBoxes()
        view.clearSelection()
        let place = view.document == nil ? nil : view.shownPlace
        let autoScales = view.autoScales
        view.covering(covers) {
            signposts.withIntervalSignpost("setDocument") { view.document = document }
            view.minScaleFactor = Self.minScale
            view.maxScaleFactor = Self.maxScale
            view.autoScales = autoScales
            if let place { view.go(to: place) }
            signposts.withIntervalSignpost("layout") { view.layoutDocumentView() }
        }
        watchScrollView()
        restoreIfReady()
        pageChanged()
        view.find.pagesChanged()
    }

    private func clear() {
        isLoading = false
        pendingReveal = nil
        revealing?.cancel()
        view.removeMark()
        view.clearBadBoxes()
        view.find.clear()
        view.document = nil
        (page, pageCount) = (0, 0)
    }
}

nonisolated struct LoadedPDF {
    let document: PDFDocument
    let covers: [Int: CGImage]
}

nonisolated extension PDFDocument {
    func page(ifAt index: Int) -> PDFPage? { (0..<pageCount).contains(index) ? page(at: index) : nil }

    func page(number: Int) -> PDFPage? { page(ifAt: number - 1) }

    /// PDFKit can still report pages from the previous document during a swap.
    func pageIndex(_ page: PDFPage) -> Int? {
        let index = index(for: page)
        return index == NSNotFound ? nil : index
    }

    func number(of page: PDFPage) -> Int? { pageIndex(page).map { $0 + 1 } }
}

nonisolated extension PDFPage {
    func hideLinkBorders() {
        for link in annotations where link.type == "Link" {
            let border = PDFBorder()
            border.lineWidth = 0
            link.border = border
        }
    }
}
