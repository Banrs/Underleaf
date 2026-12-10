import Foundation
import Observation
import os
import TeXLocalCore

nonisolated extension CoreError: LocalizedError {
    var errorDescription: String? { message.text }
}

nonisolated extension Answered {
    func get() throws -> Payload {
        switch self {
        case .ok(let value): value
        case .error(let error): throw error
        }
    }
}

nonisolated extension WireRequest {
    func json() throws -> String { String(decoding: try JSONEncoder().encode(self), as: UTF8.self) }
}

nonisolated extension Lifecycle {
    var stopped: Stopped? { if case .stopped(let stopped) = self { stopped } else { nil } }
}

nonisolated extension LogLevel {
    var type: OSLogType {
        switch self {
        case .error: .error
        case .fault: .fault
        }
    }
}

nonisolated struct AppFailure: LocalizedError {
    static let wentWrong = AppFailure(String(localized: "Something went wrong inside TeXLocal. Try again, or quit TeXLocal and open it again."))

    let errorDescription: String?

    init(_ text: String) { errorDescription = text }
}

final class Core {
    static let shared = Core()

    static let libraryFolder = folder(
        "TEXLOCAL_DATA",
        else: (ProcessInfo.processInfo.environment["HOME"].map { URL(filePath: $0, directoryHint: .isDirectory) } ?? .homeDirectory)
            .appending(path: "TeXLocal", directoryHint: .isDirectory))

    static let stateFolder = folder(
        "TEXLOCAL_STATE",
        else: URL.applicationSupportDirectory.appending(path: Bundle.main.bundleIdentifier ?? "TeXLocal", directoryHint: .isDirectory))

    private static func folder(_ variable: String, else fallback: @autoclosure () -> URL) -> URL {
        guard let dir = ProcessInfo.processInfo.environment[variable], !dir.isEmpty else { return fallback() }
        return URL(filePath: dir, directoryHint: .isDirectory)
    }

    static let helpersFolder = Bundle.main.bundleURL.appending(path: "Contents/Helpers", directoryHint: .isDirectory)

    private var handle: OpaquePointer? = Core.open()
    var isOpen: Bool { handle != nil }
    let library = LibraryStore()
    /// Set by the app to open a project’s window when an agent asks for one.
    var agentOpened: (String) -> Void = { _ in }

    static let libraryPath = shown(libraryFolder)
    private static var unavailable: AppFailure { AppFailure("TeXLocal can’t open its folders. \(advice())") }

    static func advice(_ folders: [URL] = [Core.libraryFolder, Core.stateFolder]) -> String {
        let unwritable = folders.first { !FileManager.default.isWritableFile(atPath: $0.path(percentEncoded: false)) }
        return "Make sure you can create and write to \(shown(unwritable ?? folders[0])), then try again."
    }

    private static func shown(_ folder: URL) -> String {
        (folder.path(percentEncoded: false) as NSString).abbreviatingWithTildeInPath
    }

    private init() {
        Task {
            for await (heard, json) in Self.heard.stream {
                switch heard {
                case .reply(let id): pending.removeValue(forKey: id)?(json)
                case .said(.event(let event)): observers[event.session]?(event.event)
                case .said(.library(let section)): library.apply(section)
                case .said(.log(let log)): Self.log.log(level: log.level.type, "\(log.text, privacy: .public)")
                case .said(.agentOpen(let open)): agentOpened(open.id)
                case .said(.reply): break
                }
            }
        }
    }

    private static func open() -> OpaquePointer? {
        libraryFolder.withUnsafeFileSystemRepresentation { data in
            stateFolder.withUnsafeFileSystemRepresentation { state in
                helpersFolder.withUnsafeFileSystemRepresentation { tl_open(data, state, $0, listener, nil) }
            }
        }
    }

    func reopen() { if handle == nil { handle = Self.open() } }

    private func prepared<R: WireRequest>(_ request: R) throws -> (OpaquePointer, String) {
        guard let handle else { throw Self.unavailable }
        return (handle, try request.json())
    }

    private var pending: [UInt64: (Data) -> Void] = [:]
    private var asked: UInt64 = 0

    private func ask(_ sent: (UInt64) -> Void, _ answered: @escaping (Data) -> Void) {
        asked += 1
        pending[asked] = answered
        sent(asked)
    }

    nonisolated static func decoded<T: Decodable & Sendable>(_ command: String, _ read: () throws -> Answered<T>) throws -> T {
        let answer: Answered<T>
        do {
            answer = try read()
        } catch {
            throw fault(command, String(describing: error))
        }
        return try answer.get()
    }

    private nonisolated static func replied<T: Decodable & Sendable>(_ command: String, _ said: Data) throws -> T {
        try decoded(command) {
            guard case .reply(let reply) = try JSONDecoder().decode(Said<T>.self, from: said) else {
                throw DecodingError.dataCorrupted(.init(codingPath: [], debugDescription: "Not a reply"))
            }
            return reply.answer
        }
    }

    private nonisolated static let log = Logger(subsystem: logSubsystem, category: "core")

    private nonisolated static func fault(_ command: String, _ problem: String) -> AppFailure {
        log.error("\(command, privacy: .public): \(problem, privacy: .public)")
        return .wentWrong
    }

    @discardableResult
    func call<R: LibraryRequest>(_ request: R) async throws -> R.Reply {
        let (handle, json) = try prepared(request)
        return try await answer(R.self) { tl_send(handle, $0, R.command, json) }
    }

    @discardableResult
    func call<R: SessionRequest>(_ request: R, in session: UInt64) async throws -> R.Reply {
        let (handle, json) = try prepared(request)
        return try await answer(R.self) { tl_session_send(handle, $0, session, R.command, json) }
    }

    private func answer<R: WireRequest>(_: R.Type, _ sent: (UInt64) -> Void) async throws -> R.Reply {
        try await withCheckedThrowingContinuation { done in
            ask(sent) { said in
                done.resume(with: Result { try Self.replied(R.command, said) })
            }
        }
    }

    func send<R: SessionRequest>(_ request: R, in session: UInt64, failed: @escaping (any Error) -> Void) {
        let failed = { (error: any Error) in
            Self.log.error("\(R.command, privacy: .public): \(error.localizedDescription, privacy: .public)")
            failed(error)
        }
        do {
            let (handle, json) = try prepared(request)
            ask({ tl_session_send(handle, $0, session, R.command, json) }) { said in
                do { let _: R.Reply = try Self.replied(R.command, said) } catch { failed(error) }
            }
        } catch {
            failed(error)
        }
    }

    func source(session: UInt64, path: String) -> OpaquePointer? { handle.flatMap { tl_session_source($0, session, path) } }

    nonisolated struct Unread: Decodable, Sendable {
        init(from decoder: any Decoder) {}
    }

    nonisolated enum Heard: Sendable {
        case reply(UInt64)
        case said(Said<Unread>)
    }

    private nonisolated struct Replying: Decodable {
        struct Reply: Decodable { let id: UInt64 }
        let type: String, value: Reply
    }

    /// Only a reply's id is read here and its caller decodes the body, so a reply the app can't read fails the caller
    /// instead of leaving it waiting.
    nonisolated static func heard(_ said: Data) throws -> Heard {
        let decoder = JSONDecoder()
        do {
            let heard = try decoder.decode(Said<Unread>.self, from: said)
            if case .reply(let reply) = heard { return .reply(reply.id) }
            return .said(heard)
        } catch {
            guard let replying = try? decoder.decode(Replying.self, from: said), replying.type == "reply" else { throw error }
            return .reply(replying.value.id)
        }
    }

    private nonisolated static let heard = AsyncStream.makeStream(of: (Heard, Data).self)

    private nonisolated static let listener: TlCallback = { _, json in
        let said = Data(bytes: json, count: strlen(json))
        do {
            Core.heard.continuation.yield((try heard(said), said))
        } catch {
            Core.log.error("Something from the core the app can't read: \(String(describing: error), privacy: .public)")
        }
    }

    private var observers: [UInt64: (Event) -> Void] = [:]
    private var numbered: UInt64 = 0

    func session() -> UInt64 {
        numbered += 1
        return numbered
    }

    func observe(_ session: UInt64, _ observer: @escaping (Event) -> Void) { observers[session] = observer }

    func forget(_ session: UInt64) { observers[session] = nil }
}

@Observable
final class SessionClient {
    let id: UInt64
    private(set) var closed = false
    @ObservationIgnored private var lifecycle: Lifecycle?
    @ObservationIgnored var heard: (Event) -> Void
    @ObservationIgnored private let core: Core
    @ObservationIgnored private var tasks: [Int: Task<Void, Never>] = [:]
    @ObservationIgnored private var started = 0

    init(core: Core, _ heard: @escaping (Event) -> Void = { _ in }) {
        (self.core, self.heard, id) = (core, heard, core.session())
        core.observe(id) { [weak self] in self?.hear($0) }
    }

    private func hear(_ event: Event) {
        if case .section(.lifecycle(let now)) = event { lifecycle = now }
        heard(event)
    }

    @discardableResult
    func call<R: SessionRequest>(_ request: R) async throws -> R.Reply {
        guard !closed else { throw CancellationError() }
        do {
            let reply = try await core.call(request, in: id)
            guard !closed else { throw CancellationError() }
            return reply
        } catch {
            throw ending ? CancellationError() : error
        }
    }

    func send<R: SessionRequest>(_ request: R, else failed: @escaping (any Error) -> Void = { _ in }) {
        guard !closed else { return }
        core.send(request, in: id) { [weak self] in if self?.ending == false { failed($0) } }
    }

    private var ending: Bool { closed || lifecycle == .closing || lifecycle == .closed }

    func source(_ path: String) -> OpaquePointer? { closed ? nil : core.source(session: id, path: path) }

    func task(_ work: @escaping @MainActor () async -> Void) {
        guard !closed else { return }
        started += 1
        let number = started
        tasks[number] = Task { [weak self] in
            await work()
            self?.tasks[number] = nil
        }
    }

    func close(discarding: Bool = false) async throws -> Bool {
        do {
            guard try await call(CloseProject(discard: discarding)) else { return false }
        } catch let error where error is CancellationError || lifecycle?.stopped != nil {}
        end()
        return true
    }

    func discard() {
        send(CloseProject(discard: true))
        end()
    }

    private func end() {
        closed = true
        core.forget(id)
        tasks.values.forEach { $0.cancel() }
        tasks = [:]
    }
}
