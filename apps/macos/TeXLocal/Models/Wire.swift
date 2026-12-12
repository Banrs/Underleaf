import Foundation
import Observation

nonisolated protocol WireRequest: Encodable, Sendable {
    associatedtype Reply: Decodable & Sendable
    static var command: String { get }
}

nonisolated struct Done: Decodable, Hashable, Sendable {
    init() {}

    init(from decoder: any Decoder) throws {
        guard try decoder.singleValueContainer().decodeNil() else {
            throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Not null"))
        }
    }
}

nonisolated protocol LibraryRequest: WireRequest {}

nonisolated protocol SessionRequest: WireRequest {}

nonisolated protocol SourceRequest: WireRequest {}

nonisolated protocol SyntaxRequest: WireRequest {}

nonisolated struct AcceptZip: SessionRequest {
    typealias Reply = ProjectEdits
    static let command = "AcceptZip"

    var zip: String
    var paths: [String]
    var compared: String
}

nonisolated struct AddCitation: SessionRequest {
    typealias Reply = AddedCitation
    static let command = "AddCitation"

    var entry: String
}

nonisolated struct AddComment: SourceRequest {
    typealias Reply = Change?
    static let command = "AddComment"

    var line: Int
    var author: String
    var date: String
    var text: String
    var selections: [TextRange]
}

nonisolated struct AddReference: SessionRequest {
    typealias Reply = AddedCitation
    static let command = "AddReference"

    var id: String
}

nonisolated struct AddedCitation: Decodable, Hashable, Sendable {
    var key: String
    var file: String
    var edits: ProjectEdits?
}

nonisolated enum AgentAccess: String, Codable, CaseIterable, Hashable, Sendable {
    case never, whileOpen, always
}

nonisolated enum AgentActivity: String, Decodable, CaseIterable, Hashable, Sendable {
    case compiling, working
}

nonisolated struct AgentAddComment: SessionRequest {
    typealias Reply = ProjectEdits
    static let command = "AgentAddComment"

    var path: String
    var line: Int
    var text: String
    var author: String
}

nonisolated struct AgentAddReference: SessionRequest {
    typealias Reply = AddedCitation
    static let command = "AgentAddReference"

    var id: String
}

nonisolated enum AgentAnswer: String, Encodable, CaseIterable, Hashable, Sendable {
    case alwaysAllow, allowForADay, dontAllow
}

nonisolated struct AgentApplyFix: SessionRequest {
    typealias Reply = AgentFixed
    static let command = "AgentApplyFix"

    var id: String
}

nonisolated struct AgentApplyTidyFix: SessionRequest {
    typealias Reply = ProjectEdits
    static let command = "AgentApplyTidyFix"

    var fix: TidyFix
}

nonisolated struct AgentChangesPdf: SessionRequest {
    typealias Reply = ChangesMade
    static let command = "AgentChangesPdf"

    var from: String
    var to: String
}

nonisolated struct AgentCommentAsTodo: SessionRequest {
    typealias Reply = TodoNotes
    static let command = "AgentCommentAsTodo"

    var path: String
    var line: Int
}

nonisolated struct AgentCreateFolder: SessionRequest {
    typealias Reply = String
    static let command = "AgentCreateFolder"

    var path: String
}

nonisolated struct AgentExportDocx: SessionRequest {
    typealias Reply = ExportedDocument
    static let command = "AgentExportDocx"

    var to: String
}

nonisolated struct AgentExportSubmission: SessionRequest {
    typealias Reply = ExportedSubmission
    static let command = "AgentExportSubmission"

    var dest: String
    var anonymous: Bool
}

nonisolated struct AgentExportZip: SessionRequest {
    typealias Reply = Done
    static let command = "AgentExportZip"

    var dest: String
    var forArxiv: Bool
}

nonisolated struct AgentFix: Decodable, Hashable, Sendable {
    var id: String
    var title: String
    var forAgents: Bool
}

nonisolated struct AgentFixed: Decodable, Hashable, Sendable {
    var edits: ProjectEdits?
    var installed: String?
}

nonisolated struct AgentGrant: Decodable, Hashable, Sendable {
    var program: String
    var folder: String
    var until: UInt64?
}

nonisolated struct AgentImportFiles: SessionRequest {
    typealias Reply = AgentImported
    static let command = "AgentImportFiles"

    var folder: String
    var paths: [String]
    var conflict: ImportConflict?
}

nonisolated struct AgentImportReferences: SessionRequest {
    typealias Reply = ImportedReferences
    static let command = "AgentImportReferences"

    var path: String
}

nonisolated struct AgentImported: Decodable, Hashable, Sendable {
    var existing: [Clash]
    var paths: [String]
    var snapshot: String?
}

nonisolated struct AgentInfo: Decodable, Hashable, Sendable {
    var id: UInt64
    var program: String
    var project: String?
    var session: UInt64?
    var folder: String?
    var asking: Bool
    var activity: AgentActivity?
}

nonisolated struct AgentIssue: Decodable, Hashable, Sendable {
    var kind: AgentIssueKind
    var from: AgentIssueFrom
    var file: String?
    var line: Int?
    var message: String
    var fix: AgentFix?
}

nonisolated enum AgentIssueFrom: String, Decodable, CaseIterable, Hashable, Sendable {
    case build, check
}

nonisolated enum AgentIssueKind: String, Decodable, CaseIterable, Hashable, Sendable {
    case error, warning, badBox
}

nonisolated struct AgentIssues: Decodable, Hashable, Sendable {
    var build: BuildSummary
    var issues: [AgentIssue]
}

nonisolated struct AgentLookUp: SessionRequest {
    typealias Reply = QuickHelp?
    static let command = "AgentLookUp"

    var path: String
    var line: Int
    var column: Int
}

nonisolated struct AgentMove: SessionRequest {
    typealias Reply = RenameResult?
    static let command = "AgentMove"

    var from: String
    var to: String
}

nonisolated struct AgentOpen: Decodable, Hashable, Sendable {
    var id: String
}

nonisolated struct AgentPutBack: SessionRequest {
    typealias Reply = Done
    static let command = "AgentPutBack"

    var path: String
    var trashed: String
}

nonisolated struct AgentRename: SessionRequest {
    typealias Reply = ProjectEdits
    static let command = "AgentRename"

    var kind: SymbolKind
    var from: String
    var to: String
}

nonisolated struct AgentReplace: SessionRequest {
    typealias Reply = ProjectEdits
    static let command = "AgentReplace"

    var query: String
    var replacement: String
    var matchCase: Bool
    var wholeWord: Bool
}

nonisolated struct AgentReplyComment: SessionRequest {
    typealias Reply = ProjectEdits
    static let command = "AgentReplyComment"

    var path: String
    var line: Int
    var text: String
    var author: String
}

nonisolated struct AgentResolveComment: SessionRequest {
    typealias Reply = ProjectEdits
    static let command = "AgentResolveComment"

    var path: String
    var line: Int
}

nonisolated struct AgentRestore: SessionRequest {
    typealias Reply = ProjectEdits
    static let command = "AgentRestore"

    var id: String
    var paths: [String]?
}

nonisolated struct AgentSetTagging: SessionRequest {
    typealias Reply = ProjectEdits
    static let command = "AgentSetTagging"

    var on: Bool
}

nonisolated struct AgentTrash: SessionRequest {
    typealias Reply = String?
    static let command = "AgentTrash"

    var path: String
}

nonisolated struct AgentsState: Decodable, Hashable, Sendable {
    var access: AgentAccess
    var connected: [AgentInfo]
    var grants: [AgentGrant]
}

nonisolated struct AlignTableColumn: SourceRequest {
    typealias Reply = Change?
    static let command = "AlignTableColumn"

    var selection: TextRange
    var column: Int
    var align: ColumnAlign
}

nonisolated struct Analysis: Decodable, Hashable, Sendable {
    var tree: [OutlineNode]
    var words: Int
    var wordLimit: Limit?
    var headingStyles: [HeadingStyle]
    var packages: [String]
}

nonisolated struct AnonymityFinding: Decodable, Hashable, Sendable {
    var file: String
    var line: Int
    var message: Message
}

nonisolated struct AnswerAgent: LibraryRequest {
    typealias Reply = Done
    static let command = "AnswerAgent"

    var id: UInt64
    var answer: AgentAnswer
}

nonisolated enum Answered<Payload: Decodable & Sendable>: Decodable, Sendable {
    case ok(Payload)
    case error(CoreError)

    enum CodingKeys: String, CodingKey { case type, value }
}

nonisolated extension Answered {
    init(from decoder: any Decoder) throws {
        let wire = try decoder.container(keyedBy: CodingKeys.self)
        switch try wire.decode(String.self, forKey: .type) {
        case "ok": self = .ok(try wire.decode(Payload.self, forKey: .value))
        case "error": self = .error(try wire.decode(CoreError.self, forKey: .value))
        case let type: throw DecodingError.dataCorruptedError(forKey: .type, in: wire, debugDescription: "No case \(type)")
        }
    }
}

nonisolated struct ApplyFix: SessionRequest {
    typealias Reply = Fixed?
    static let command = "ApplyFix"

    var id: String
}

nonisolated struct ApplyTidyFix: SessionRequest {
    typealias Reply = ProjectEdits
    static let command = "ApplyTidyFix"

    var fix: TidyFix
}

nonisolated struct BadBoxArea: Decodable, Hashable, Sendable {
    var file: String
    var line: Int
    var tooWide: Double?
    var message: String
    var area: ForwardLoc
    var overrun: Double
}

nonisolated struct BadBoxAreas: SessionRequest {
    typealias Reply = [BadBoxArea]
    static let command = "BadBoxAreas"
}

nonisolated struct BuildAndWait: SessionRequest {
    typealias Reply = AgentIssues
    static let command = "BuildAndWait"
}

nonisolated struct BuildFinished: Decodable, Hashable, Sendable {
    var auto: Bool
    var announce: Bool
}

nonisolated struct BuildState: Decodable, Hashable, Sendable {
    var compiling: Bool
    var auto: Bool
    var outdated: Bool
    var result: CompileResult?
    var pages: Int?
    var pageLimit: Limit?
    var issues: [LogItem]
    var lines: [String: [IssueLine]]
}

nonisolated struct BuildSummary: Decodable, Hashable, Sendable {
    var compiling: Bool
    var outdated: Bool
    var last: LastBuild?
    var pages: Int?
    var pageLimit: Limit?
}

nonisolated enum Catalog: String, Decodable, CaseIterable, Hashable, Sendable {
    case crossref, pubmed, zotero
}

nonisolated struct Change: Decodable, Hashable, Sendable {
    var edits: [TextEdit]
    var selections: [TextRange]
}

nonisolated enum ChangeKind: String, Decodable, CaseIterable, Hashable, Sendable {
    case added, deleted, changed
}

nonisolated struct ChangedFile: Decodable, Hashable, Sendable {
    var path: String
    var change: ChangeKind
}

nonisolated struct ChangesMade: Decodable, Hashable, Sendable {
    var written: Bool
    var issues: [LogItem]
}

nonisolated struct ChangesPdf: SessionRequest {
    typealias Reply = ChangesMade
    static let command = "ChangesPdf"

    var from: String
    var to: String
}

nonisolated struct CheckForUpdate: LibraryRequest {
    typealias Reply = UpdateCheck
    static let command = "CheckForUpdate"
}

nonisolated struct CheckForUpdateByItself: LibraryRequest {
    typealias Reply = UpdateCheck?
    static let command = "CheckForUpdateByItself"
}

nonisolated struct CheckPandoc: LibraryRequest {
    typealias Reply = PandocStatus?
    static let command = "CheckPandoc"
}

nonisolated struct CheckTex: LibraryRequest {
    typealias Reply = TexStatus
    static let command = "CheckTex"
}

nonisolated enum Checker: String, Encodable, CaseIterable, Hashable, Sendable {
    case spelling, writingTools
}

nonisolated struct CitationIndex: SessionRequest {
    typealias Reply = [Indexed]
    static let command = "CitationIndex"

    var key: String?
}

nonisolated struct CitationSource: Decodable, Hashable, Sendable {
    var id: String
    var url: String
    var accept: String
}

nonisolated struct Cite: SourceRequest {
    typealias Reply = Insertion
    static let command = "Cite"

    var key: String
    var selection: TextRange
}

nonisolated struct Clash: Decodable, Hashable, Sendable {
    var path: String
    var keepBoth: String
}

nonisolated struct Clean: SessionRequest {
    typealias Reply = Done
    static let command = "Clean"
}

nonisolated struct CloneProject: LibraryRequest {
    typealias Reply = ProjectInfo
    static let command = "CloneProject"

    var url: String
    var name: String?
}

nonisolated struct CloseProject: SessionRequest {
    typealias Reply = Bool
    static let command = "CloseProject"

    var discard: Bool?
}

nonisolated struct CodeRanges: SourceRequest {
    typealias Reply = [TextRange]
    static let command = "CodeRanges"

    var selection: TextRange
    var checker: Checker
}

nonisolated enum ColumnAlign: String, Codable, CaseIterable, Hashable, Sendable {
    case left, center, right
}

nonisolated struct CommentAsTodo: SessionRequest {
    typealias Reply = TodoNotes
    static let command = "CommentAsTodo"

    var path: String
    var line: Int
}

nonisolated struct CommentThread: Decodable, Hashable, Sendable {
    var line: Int
    var lines: Int
    var anchor: Int
    var about: String
    var entries: [Entry]
}

nonisolated struct Comments: SessionRequest {
    typealias Reply = [FileThreads]
    static let command = "Comments"

    var path: String?
}

nonisolated struct CompareVersion: SessionRequest {
    typealias Reply = [DiffLine]
    static let command = "CompareVersion"

    var id: String
    var path: String
}

nonisolated struct CompareZip: SessionRequest {
    typealias Reply = ZipChanges
    static let command = "CompareZip"

    var zip: String
}

nonisolated struct Compile: SessionRequest {
    typealias Reply = Done
    static let command = "Compile"
}

nonisolated struct CompileResult: Decodable, Hashable, Sendable {
    var ok: Bool
    var stopped: Bool
    var durationMs: UInt64
    var pdf: String?
    var badBoxes: [LogItem]
}

nonisolated struct Complete: SourceRequest {
    typealias Reply = Completions?
    static let command = "Complete"

    var caret: Int
    var explicit: Bool
}

nonisolated enum Completing: String, Decodable, CaseIterable, Hashable, Sendable {
    case keep, offer, close
}

nonisolated struct Completion: Decodable, Hashable, Sendable {
    var label: String
    var text: String
    var fields: [SnippetField]
    var detail: String?
}

nonisolated struct Completions: Decodable, Hashable, Sendable {
    var start: Int
    var kind: SymbolKind
    var items: [Completion]
}

nonisolated struct CoreError: Decodable, Hashable, Sendable {
    var kind: ErrorKind
    var message: Message
}

nonisolated struct CreateEntry: SessionRequest {
    typealias Reply = String
    static let command = "CreateEntry"

    var folder: String
    var name: String
    var dir: Bool
}

nonisolated struct CreateProject: LibraryRequest {
    typealias Reply = ProjectInfo
    static let command = "CreateProject"

    var name: String
    var template: ProjectTemplate
    var engine: Engine?
}

nonisolated struct Definition: Decodable, Hashable, Sendable {
    var places: [FilePlace]
}

nonisolated struct DefinitionAt: SourceRequest {
    typealias Reply = Definition?
    static let command = "DefinitionAt"

    var at: Int
}

nonisolated struct DeleteBackward: SourceRequest {
    typealias Reply = Keystroke
    static let command = "DeleteBackward"

    var selection: TextRange
    var autoPair: Bool
}

nonisolated struct DeleteLines: SourceRequest {
    typealias Reply = Change
    static let command = "DeleteLines"

    var selections: [TextRange]
}

nonisolated struct DeleteTableColumn: SourceRequest {
    typealias Reply = Change?
    static let command = "DeleteTableColumn"

    var selection: TextRange
    var column: Int
}

nonisolated struct DeleteTableRow: SourceRequest {
    typealias Reply = Change?
    static let command = "DeleteTableRow"

    var selection: TextRange
    var row: Int
}

nonisolated enum DiffLine: Decodable, Hashable, Sendable {
    case same(String)
    case removed(String)
    case added(String)
    case skipped(Int)

    enum CodingKeys: String, CodingKey { case type, value }
}

nonisolated extension DiffLine {
    init(from decoder: any Decoder) throws {
        let wire = try decoder.container(keyedBy: CodingKeys.self)
        switch try wire.decode(String.self, forKey: .type) {
        case "same": self = .same(try wire.decode(String.self, forKey: .value))
        case "removed": self = .removed(try wire.decode(String.self, forKey: .value))
        case "added": self = .added(try wire.decode(String.self, forKey: .value))
        case "skipped": self = .skipped(try wire.decode(Int.self, forKey: .value))
        case let type: throw DecodingError.dataCorruptedError(forKey: .type, in: wire, debugDescription: "No case \(type)")
        }
    }
}

nonisolated enum DiskConflict: String, Decodable, CaseIterable, Hashable, Sendable {
    case changed, gone
}

nonisolated struct DocumentEdits: Decodable, Hashable, Sendable {
    var path: String
    var version: UInt64
    var edits: [TextEdit]
    var agent: Bool?
}

nonisolated struct DocumentState: Decodable, Hashable, Sendable {
    var path: String
    var error: Message?
    var conflict: DiskConflict?
    var asking: Bool
}

nonisolated struct DuplicateLines: SourceRequest {
    typealias Reply = Change
    static let command = "DuplicateLines"

    var selections: [TextRange]
}

nonisolated struct DuplicateProject: LibraryRequest {
    typealias Reply = ProjectInfo
    static let command = "DuplicateProject"

    var id: String
    var name: String
}

nonisolated struct EditText: SessionRequest {
    typealias Reply = ProjectEdits
    static let command = "EditText"

    var path: String
    var old: String
    var new: String
    var all: Bool
}

nonisolated struct EndSnippet: SourceRequest {
    typealias Reply = Bool
    static let command = "EndSnippet"
}

nonisolated enum Engine: String, Codable, CaseIterable, Hashable, Sendable {
    case pdflatex, xelatex, lualatex

    var title: String {
        switch self {
        case .pdflatex: "pdfLaTeX"
        case .xelatex: "XeLaTeX"
        case .lualatex: "LuaLaTeX"
        }
    }
}

nonisolated struct Entry: Decodable, Hashable, Sendable {
    var kind: EntryKind
    var author: String?
    var date: String?
    var text: String
}

nonisolated enum EntryKind: String, Decodable, CaseIterable, Hashable, Sendable {
    case note, reply, todo
}

nonisolated enum ErrorKind: String, Decodable, CaseIterable, Hashable, Sendable {
    case invalid, denied, notFound, conflict, unavailable, `internal`
}

nonisolated enum Event: Decodable, Hashable, Sendable {
    case section(SessionSection)
    case reload(DocumentEdits)
    case renamed(Renamed)
    case filesChanged([String])
    case buildFinished(BuildFinished)
    case liveAlert
    case livePage(LivePage)
    case liveDocument(LiveDocument)
    case liveFollow(ForwardLoc)

    enum CodingKeys: String, CodingKey { case type, value }
}

nonisolated extension Event {
    init(from decoder: any Decoder) throws {
        let wire = try decoder.container(keyedBy: CodingKeys.self)
        switch try wire.decode(String.self, forKey: .type) {
        case "section": self = .section(try wire.decode(SessionSection.self, forKey: .value))
        case "reload": self = .reload(try wire.decode(DocumentEdits.self, forKey: .value))
        case "renamed": self = .renamed(try wire.decode(Renamed.self, forKey: .value))
        case "filesChanged": self = .filesChanged(try wire.decode([String].self, forKey: .value))
        case "buildFinished": self = .buildFinished(try wire.decode(BuildFinished.self, forKey: .value))
        case "liveAlert": self = .liveAlert
        case "livePage": self = .livePage(try wire.decode(LivePage.self, forKey: .value))
        case "liveDocument": self = .liveDocument(try wire.decode(LiveDocument.self, forKey: .value))
        case "liveFollow": self = .liveFollow(try wire.decode(ForwardLoc.self, forKey: .value))
        case let type: throw DecodingError.dataCorruptedError(forKey: .type, in: wire, debugDescription: "No case \(type)")
        }
    }
}

nonisolated struct ExportDocx: SessionRequest {
    typealias Reply = ExportedDocument
    static let command = "ExportDocx"

    var to: String
}

nonisolated struct ExportSubmission: SessionRequest {
    typealias Reply = ExportedSubmission
    static let command = "ExportSubmission"

    var dest: String
    var anonymous: Bool
}

nonisolated struct ExportZip: SessionRequest {
    typealias Reply = Done
    static let command = "ExportZip"

    var dest: String
    var forArxiv: Bool
}

nonisolated struct ExportedDocument: Decodable, Hashable, Sendable {
    var warnings: [String]
}

nonisolated struct ExportedSubmission: Decodable, Hashable, Sendable {
    var files: [String]
    var warnings: [Message]
    var findings: [AnonymityFinding]
}

nonisolated enum FileKind: String, Decodable, CaseIterable, Hashable, Sendable {
    case tex, bib, image, pdf, text, other
}

nonisolated struct FileLine: Decodable, Hashable, Sendable {
    var file: String
    var line: Int
}

nonisolated struct FilePlace: Decodable, Hashable, Sendable {
    var file: String
    var line: Int
    var column: Int
    var length: Int
}

nonisolated struct FileText: Decodable, Hashable, Sendable {
    var path: String
    var lines: Int
    var from: Int
    var to: Int
    var text: String
    var unsaved: Bool
}

nonisolated struct FileThreads: Decodable, Hashable, Sendable {
    var file: String
    var threads: [CommentThread]
}

nonisolated struct FindInZotero: SessionRequest {
    typealias Reply = [FoundReference]
    static let command = "FindInZotero"

    var query: String
}

nonisolated struct FindReferences: SessionRequest {
    typealias Reply = [FoundReference]
    static let command = "FindReferences"

    var query: String
}

nonisolated struct FindRestorationProject: LibraryRequest {
    typealias Reply = RestorationProject?
    static let command = "FindRestorationProject"

    var id: String
}

nonisolated struct FindUsages: SessionRequest {
    typealias Reply = Usages?
    static let command = "FindUsages"

    var path: String
    var offset: Int
}

nonisolated struct Finding: Decodable, Hashable, Sendable {
    var kind: FindingKind
    var key: String
    var file: String
    var line: Int
    var message: Message
    var fix: TidyFix?
}

nonisolated enum FindingKind: String, Decodable, CaseIterable, Hashable, Sendable {
    case duplicate, missingFields, inconsistentKey, neverCited
}

nonisolated struct Fix: Decodable, Hashable, Sendable {
    var id: String
    var title: Message
    var help: Message
    var confirm: Message?
}

nonisolated struct Fixed: Decodable, Hashable, Sendable {
    var edits: DocumentEdits?
}

nonisolated struct Fold: Decodable, Hashable, Sendable {
    var line: Int
    var end: Int
    var hidden: TextRange
}

nonisolated struct Folds: SourceRequest {
    typealias Reply = [Fold]
    static let command = "Folds"
}

nonisolated struct ForgetAgentGrants: LibraryRequest {
    typealias Reply = Done
    static let command = "ForgetAgentGrants"
}

nonisolated struct ForgetFolder: LibraryRequest {
    typealias Reply = Done
    static let command = "ForgetFolder"

    var id: String
}

nonisolated struct ForwardLoc: Decodable, Hashable, Sendable {
    var page: Double
    var h: Double?
    var v: Double?
    var width: Double?
    var height: Double?
    var matches: [ForwardLoc]
}

nonisolated struct FoundReference: Decodable, Hashable, Sendable {
    var id: String
    var title: String
    var authors: [String]
    var year: Int?
    var venue: String?
    var source: Catalog
    var inBibliography: String?
}

nonisolated struct FreeProjectName: LibraryRequest {
    typealias Reply = String
    static let command = "FreeProjectName"
}

nonisolated struct GitAbortMerge: SessionRequest {
    typealias Reply = GitState
    static let command = "GitAbortMerge"
}

nonisolated enum GitChange: String, Decodable, CaseIterable, Hashable, Sendable {
    case added, modified, deleted, renamed, untracked, conflicted
}

nonisolated struct GitCommit: SessionRequest {
    typealias Reply = String
    static let command = "GitCommit"

    var message: String
}

nonisolated struct GitDiff: SessionRequest {
    typealias Reply = [DiffLine]
    static let command = "GitDiff"

    var path: String
    var staged: Bool
}

nonisolated struct GitDiscard: SessionRequest {
    typealias Reply = GitState
    static let command = "GitDiscard"

    var paths: [String]
}

nonisolated struct GitFile: Decodable, Hashable, Sendable {
    var path: String
    var from: String?
    var staged: GitChange?
    var unstaged: GitChange?
}

nonisolated struct GitInit: SessionRequest {
    typealias Reply = GitState
    static let command = "GitInit"
}

nonisolated struct GitPull: SessionRequest {
    typealias Reply = GitState
    static let command = "GitPull"
}

nonisolated struct GitPush: SessionRequest {
    typealias Reply = Done
    static let command = "GitPush"
}

nonisolated struct GitStage: SessionRequest {
    typealias Reply = GitState
    static let command = "GitStage"

    var paths: [String]
}

nonisolated struct GitState: Decodable, Hashable, Sendable {
    var repository: Bool
    var inside: String?
    var branch: String?
    var upstream: String?
    var ahead: Int
    var behind: Int
    var merging: Bool
    var remote: String?
    var files: [GitFile]
}

nonisolated struct GitStatus: SessionRequest {
    typealias Reply = GitState
    static let command = "GitStatus"
}

nonisolated struct GitUnstage: SessionRequest {
    typealias Reply = GitState
    static let command = "GitUnstage"

    var paths: [String]
}

nonisolated enum GraphicKind: String, Decodable, CaseIterable, Hashable, Sendable {
    case image, tikz, picture
}

nonisolated struct Heading: Decodable, Hashable, Sendable {
    var command: String
    var level: String
    var title: String
    var untitled: Bool
    var line: Int
    var file: String
}

nonisolated struct HeadingAt: Decodable, Hashable, Sendable {
    var depth: Int
    var level: String
    var title: String
    var file: String
    var line: Int
}

nonisolated struct HeadingList: Decodable, Hashable, Sendable {
    var words: Int
    var wordLimit: Limit?
    var headings: [HeadingAt]
}

nonisolated struct HeadingStyle: Decodable, Hashable, Sendable {
    var title: String
    var command: String
}

nonisolated struct HeadingStyles: SyntaxRequest {
    typealias Reply = [HeadingStyle]
    static let command = "HeadingStyles"
}

nonisolated struct Headings: SessionRequest {
    typealias Reply = HeadingList
    static let command = "Headings"
}

nonisolated enum HighlightKind: UInt32, CaseIterable, Hashable, Sendable {
    case command = 0
    case argument = 1
    case maths = 2
    case comment = 3
    case invalid = 4
}

nonisolated enum ImportConflict: String, Encodable, CaseIterable, Hashable, Sendable {
    case replace, keepBoth
}

nonisolated struct ImportDocument: LibraryRequest {
    typealias Reply = ImportedDocument
    static let command = "ImportDocument"

    var path: String
}

nonisolated struct ImportFiles: SessionRequest {
    typealias Reply = Imported
    static let command = "ImportFiles"

    var dir: String
    var paths: [String]
    var conflict: ImportConflict?
}

nonisolated struct ImportReferences: SessionRequest {
    typealias Reply = ImportedReferences
    static let command = "ImportReferences"

    var path: String
}

nonisolated struct Imported: Decodable, Hashable, Sendable {
    var existing: [Clash]
    var paths: [String]
}

nonisolated struct ImportedDocument: Decodable, Hashable, Sendable {
    var project: ProjectInfo
    var leftOut: [LeftOut]
    var notes: [Message]
}

nonisolated struct ImportedReferences: Decodable, Hashable, Sendable {
    var file: String
    var added: [String]
    var renamed: [KeyRename]
    var skipped: [Skipped]
    var edits: ProjectEdits?
}

nonisolated struct IncludeGraphics: SyntaxRequest {
    typealias Reply = String?
    static let command = "IncludeGraphics"

    var path: String
    var into: String
}

nonisolated struct Indexed: Decodable, Hashable, Sendable {
    var name: String
    var detail: String?
    var defined: [FileLine]
    var used: [FileLine]
}

nonisolated struct InsertBlock: SourceRequest {
    typealias Reply = Insertion?
    static let command = "InsertBlock"

    var id: String
    var selection: TextRange
}

nonisolated struct InsertNewline: SourceRequest {
    typealias Reply = Keystroke
    static let command = "InsertNewline"

    var selection: TextRange
}

nonisolated struct InsertSymbol: SourceRequest {
    typealias Reply = Insertion
    static let command = "InsertSymbol"

    var command: String
    var selection: TextRange
}

nonisolated struct InsertTab: SourceRequest {
    typealias Reply = Tabbing
    static let command = "InsertTab"

    var selections: [TextRange]
    var step: Int
}

nonisolated struct InsertTable: SourceRequest {
    typealias Reply = Change?
    static let command = "InsertTable"

    var selection: TextRange
    var rows: Int
    var columns: Int
    var booktabs: Bool
}

nonisolated struct InsertTableColumn: SourceRequest {
    typealias Reply = Change?
    static let command = "InsertTableColumn"

    var selection: TextRange
    var column: Int
    var right: Bool
}

nonisolated struct InsertTableRow: SourceRequest {
    typealias Reply = Change?
    static let command = "InsertTableRow"

    var selection: TextRange
    var row: Int
    var below: Bool
}

nonisolated struct Insertion: Decodable, Hashable, Sendable {
    var edit: TextEdit
    var caret: Int
    var fields: [SnippetField]
}

nonisolated struct InstallPandoc: LibraryRequest {
    typealias Reply = PandocStatus
    static let command = "InstallPandoc"
}

nonisolated struct InstallTex: LibraryRequest {
    typealias Reply = TexStatus
    static let command = "InstallTex"
}

nonisolated struct InverseLoc: Decodable, Hashable, Sendable {
    var file: String
    var line: Int
    var column: Int?
}

nonisolated struct IssueLine: Decodable, Hashable, Sendable {
    var line: Int
    var error: Bool
    var message: Message
    var short: Message
    var compact: Message?
    var tokens: [TextRange]
    var others: [Message]
    var index: Int?
}

nonisolated struct Issues: SessionRequest {
    typealias Reply = AgentIssues
    static let command = "Issues"
}

nonisolated struct KeyRename: Codable, Hashable, Sendable {
    var from: String
    var to: String
}

nonisolated struct Keystroke: Decodable, Hashable, Sendable {
    var edit: TextEdit?
    var selection: TextRange?
    var partner: Int?
    var completions: Completing
}

nonisolated struct KillAll: LibraryRequest {
    typealias Reply = Done
    static let command = "KillAll"
}

nonisolated struct LabelIndex: SessionRequest {
    typealias Reply = [Indexed]
    static let command = "LabelIndex"

    var name: String?
}

nonisolated struct LastBuild: Decodable, Hashable, Sendable {
    var ok: Bool
    var stopped: Bool
    var durationMs: UInt64
    var errors: Int
    var warnings: Int
    var badBoxes: Int
}

nonisolated struct LeftOut: Decodable, Hashable, Sendable {
    var what: Message
    var count: Int
}

nonisolated enum LibrarySection: Decodable, Hashable, Sendable {
    case projects([ProjectInfo])
    case tex(TexStatus)
    case agents(AgentsState)
    case updates(UpdatesState)

    enum CodingKeys: String, CodingKey { case type, value }
}

nonisolated extension LibrarySection {
    init(from decoder: any Decoder) throws {
        let wire = try decoder.container(keyedBy: CodingKeys.self)
        switch try wire.decode(String.self, forKey: .type) {
        case "projects": self = .projects(try wire.decode([ProjectInfo].self, forKey: .value))
        case "tex": self = .tex(try wire.decode(TexStatus.self, forKey: .value))
        case "agents": self = .agents(try wire.decode(AgentsState.self, forKey: .value))
        case "updates": self = .updates(try wire.decode(UpdatesState.self, forKey: .value))
        case let type: throw DecodingError.dataCorruptedError(forKey: .type, in: wire, debugDescription: "No case \(type)")
        }
    }
}

nonisolated enum Lifecycle: Decodable, Hashable, Sendable {
    case `open`
    case closing
    case closed
    case stopped(Stopped)

    enum CodingKeys: String, CodingKey { case type, value }
}

nonisolated extension Lifecycle {
    init(from decoder: any Decoder) throws {
        let wire = try decoder.container(keyedBy: CodingKeys.self)
        switch try wire.decode(String.self, forKey: .type) {
        case "open": self = .open
        case "closing": self = .closing
        case "closed": self = .closed
        case "stopped": self = .stopped(try wire.decode(Stopped.self, forKey: .value))
        case let type: throw DecodingError.dataCorruptedError(forKey: .type, in: wire, debugDescription: "No case \(type)")
        }
    }
}

nonisolated struct Limit: Decodable, Hashable, Sendable {
    var limit: Int
    var over: Int
}

nonisolated struct ListMenus: SyntaxRequest {
    typealias Reply = Menus
    static let command = "ListMenus"
}

nonisolated struct ListVersions: SessionRequest {
    typealias Reply = [Snapshot]
    static let command = "ListVersions"
}

nonisolated struct LiveDocument: Decodable, Hashable, Sendable {
    var path: String
    var changed: [PageRange]
}

nonisolated struct LiveLog: SessionRequest {
    typealias Reply = Done
    static let command = "LiveLog"

    var shown: Bool
}

nonisolated struct LivePage: Decodable, Hashable, Sendable {
    var page: Int
    var pdf: Data
}

nonisolated enum LivePhase: String, Decodable, CaseIterable, Hashable, Sendable {
    case stopped, starting, running
}

nonisolated struct LiveState: Decodable, Hashable, Sendable {
    var phase: LivePhase
    var engine: Engine
    var halted: Bool
    var attention: Bool
    var failures: [Message]
    var lines: [String: [IssueLine]]
}

nonisolated struct LiveView: SessionRequest {
    typealias Reply = Done
    static let command = "LiveView"

    var first: Int
    var last: Int
}

nonisolated struct LocateCitation: SyntaxRequest {
    typealias Reply = CitationSource?
    static let command = "LocateCitation"

    var text: String
}

nonisolated struct Log: Decodable, Hashable, Sendable {
    var level: LogLevel
    var text: String
}

nonisolated struct LogItem: Decodable, Hashable, Sendable {
    var kind: Severity
    var file: String?
    var line: Int?
    var message: Message
    var explain: Message?
    var fix: Fix?
    var topic: Topic?
}

nonisolated enum LogKind: String, Decodable, CaseIterable, Hashable, Sendable {
    case error, warning, badBox, info
}

nonisolated struct LogKinds: SyntaxRequest {
    typealias Reply = [LogKind]
    static let command = "LogKinds"

    var log: String
}

nonisolated enum LogLevel: String, Decodable, CaseIterable, Hashable, Sendable {
    case error, fault
}

nonisolated struct LookUp: SessionRequest {
    typealias Reply = QuickHelp?
    static let command = "LookUp"

    var path: String
    var offset: Int
}

nonisolated struct MapSelections: SourceRequest {
    typealias Reply = [TextRange]
    static let command = "MapSelections"

    var edits: [TextEdit]
    var selections: [TextRange]
}

nonisolated struct MathAt: SourceRequest {
    typealias Reply = MathPreview?
    static let command = "MathAt"

    var caret: Int
}

nonisolated struct MathPreview: Decodable, Hashable, Sendable {
    var start: Int
    var tex: String
    var display: Bool
}

nonisolated struct MathSvg: Decodable, Hashable, Sendable {
    var svg: String
    var width: Double
    var height: Double
}

nonisolated struct Menus: Decodable, Hashable, Sendable {
    var templates: Templates
    var symbolGroups: [SymbolGroup]
}

nonisolated struct Merge: Codable, Hashable, Sendable {
    var remove: String
    var keep: String
}

nonisolated struct Message: Decodable, Hashable, Sendable {
    var id: MessageID
    var args: [String: String]
    var text: String
}

nonisolated enum MessageID: String, Decodable, CaseIterable, Hashable, Sendable {
    case invalidArguments = "invalid_arguments"
    case unknownCommand = "unknown_command"
    case tex
    case packageNotInstalled = "package_not_installed"
    case fileNotFound = "file_not_found"
    case undefinedCommand = "undefined_command"
    case undefinedEnvironment = "undefined_environment"
    case missingDollar = "missing_dollar"
    case extraBrace = "extra_brace"
    case missingBrace = "missing_brace"
    case runawayArgument = "runaway_argument"
    case misplacedAmpersand = "misplaced_ampersand"
    case extraAmpersand = "extra_ampersand"
    case mismatchedEnd = "mismatched_end"
    case beforeDocument = "before_document"
    case preambleOnly = "preamble_only"
    case noLineToEnd = "no_line_to_end"
    case optionClash = "option_clash"
    case emergencyStop = "emergency_stop"
    case undefinedCitation = "undefined_citation"
    case unicodeCharacter = "unicode_character"
    case needsXelatex = "needs_xelatex"
    case commandDefined = "command_defined"
    case needsShellEscape = "needs_shell_escape"
    case installTitle = "install_title"
    case installHelp = "install_help"
    case addPackageTitle = "add_package_title"
    case addPackageHelp = "add_package_help"
    case xelatexTitle = "xelatex_title"
    case xelatexHelp = "xelatex_help"
    case shellEscapeTitle = "shell_escape_title"
    case shellEscapeHelp = "shell_escape_help"
    case shellEscapeConfirm = "shell_escape_confirm"
    case endWithoutBegin = "end_without_begin"
    case endedByAnother = "ended_by_another"
    case nothingToClose = "nothing_to_close"
    case openAtParagraphEnd = "open_at_paragraph_end"
    case neverClosed = "never_closed"
    case neverEnded = "never_ended"
    case labelDefinedTwice = "label_defined_twice"
    case citationDefinedTwice = "citation_defined_twice"
    case noLabel = "no_label"
    case noCitation = "no_citation"
    case noFile = "no_file"
    case tableColumnsUnread = "table_columns_unread"
    case tableRowTooLong = "table_row_too_long"
    case tableMultirow = "table_multirow"
    case tableRowsMade = "table_rows_made"
    case tableUnbalanced = "table_unbalanced"
    case tableCellEndsRow = "table_cell_ends_row"
    case tableCellUnbalanced = "table_cell_unbalanced"
    case sameWork = "same_work"
    case missingFields = "missing_fields"
    case missingFieldsDoi = "missing_fields_doi"
    case keyUnlikeMost = "key_unlike_most"
    case neverCited = "never_cited"
    case notSameWork = "not_same_work"
    case authorsNamed = "authors_named"
    case thanksNote = "thanks_note"
    case whereAuthorsAre = "where_authors_are"
    case acknowledgements
    case pdfAuthor = "pdf_author"
    case homeFolder = "home_folder"
    case noDocumentclass = "no_documentclass"
    case metadataUnread = "metadata_unread"
    case taggingByOwnKeys = "tagging_by_own_keys"
    case unreadableTree = "unreadable_tree"
    case oldPandoc = "old_pandoc"
    case raw
    case mergedCells = "merged_cells"
    case citationNotes = "citation_notes"
    case unstoredImages = "unstored_images"
    case unknownContent = "unknown_content"
    case ioError = "io_error"
    case unexpected
    case atPath = "at_path"
    case invalidCommand = "invalid_command"
    case unreadableArguments = "unreadable_arguments"
    case invalidJson = "invalid_json"
    case noSource = "no_source"
    case notEditable = "not_editable"
    case noSuchSession = "no_such_session"
    case sessionOpen = "session_open"
    case notForAgents = "not_for_agents"
    case shellEscapeNotForAgents = "shell_escape_not_for_agents"
    case notInTrash = "not_in_trash"
    case notAFolder = "not_a_folder"
    case notAbsolute = "not_absolute"
    case notAnExportPath = "not_an_export_path"
    case notOpenedForAgents = "not_opened_for_agents"
    case noPoppler = "no_poppler"
    case noPage = "no_page"
    case pageUnrendered = "page_unrendered"
    case regionOffPage = "region_off_page"
    case noPlace = "no_place"
    case noApp = "no_app"
    case noSuchAgent = "no_such_agent"
    case agentRefused = "agent_refused"
    case buildNotSaved = "build_not_saved"
    case notText = "not_text"
    case tooLarge = "too_large"
    case notWritable = "not_writable"
    case changedMeanwhile = "changed_meanwhile"
    case nothingToReplace = "nothing_to_replace"
    case notLatex = "not_latex"
    case noLine = "no_line"
    case noComment = "no_comment"
    case noCommentText = "no_comment_text"
    case leadsOut = "leads_out"
    case textNotFound = "text_not_found"
    case textFoundOften = "text_found_often"
    case projectOpen = "project_open"
    case sharesFolder = "shares_folder"
    case sessionStopped = "session_stopped"
    case wentWrong = "went_wrong"
    case stoppedSaved = "stopped_saved"
    case stoppedUnsaved = "stopped_unsaved"
    case badProjectId = "bad_project_id"
    case noSuchProject = "no_such_project"
    case missingPath = "missing_path"
    case pathEscapes = "path_escapes"
    case reservedFile = "reserved_file"
    case buildFolder = "build_folder"
    case dashSegment = "dash_segment"
    case invalidName = "invalid_name"
    case notFound = "not_found"
    case destinationExists = "destination_exists"
    case intoItself = "into_itself"
    case rollbackFailed = "rollback_failed"
    case mainFileInside = "main_file_inside"
    case mainFileTrash = "main_file_trash"
    case noPermission = "no_permission"
    case readOnlyVolume = "read_only_volume"
    case diskFull = "disk_full"
    case notSaved = "not_saved"
    case trashFailed = "trash_failed"
    case unreadable
    case overOneMb = "over_one_mb"
    case openedElsewhere = "opened_elsewhere"
    case projectExists = "project_exists"
    case closeBeforeRenaming = "close_before_renaming"
    case closeBeforeTrashing = "close_before_trashing"
    case closeBeforeForgetting = "close_before_forgetting"
    case onlyOpenedForgotten = "only_opened_forgotten"
    case folderMoved = "folder_moved"
    case holdsLibrary = "holds_library"
    case tooManyFiles = "too_many_files"
    case zipTooManyFiles = "zip_too_many_files"
    case noTex = "no_tex"
    case notAProject = "not_a_project"
    case notAZip = "not_a_zip"
    case zipTooLarge = "zip_too_large"
    case samePlace = "same_place"
    case zipChanged = "zip_changed"
    case noZipChange = "no_zip_change"
    case zipLeadsOut = "zip_leads_out"
    case zipNotForAgents = "zip_not_for_agents"
    case existsAlready = "exists_already"
    case openedNotDuplicated = "opened_not_duplicated"
    case arxivShellEscape = "arxiv_shell_escape"
    case arxivLualatex = "arxiv_lualatex"
    case notInProject = "not_in_project"
    case tooLargeToEdit = "too_large_to_edit"
    case notUtf8 = "not_utf8"
    case documentNotOpen = "document_not_open"
    case answerUnfit = "answer_unfit"
    case changedOnDisk = "changed_on_disk"
    case editsUnsaved = "edits_unsaved"
    case notUtf8Name = "not_utf8_name"
    case notUtf8File = "not_utf8_file"
    case tooLargeToKeep = "too_large_to_keep"
    case renamedSymbolUnfit = "renamed_symbol_unfit"
    case badLabelName = "bad_label_name"
    case badCitationName = "bad_citation_name"
    case labelExists = "label_exists"
    case citationExists = "citation_exists"
    case noBibtex = "no_bibtex"
    case notAReference = "not_a_reference"
    case noReference = "no_reference"
    case referenceRefused = "reference_refused"
    case referenceUnreachable = "reference_unreachable"
    case referenceTimedOut = "reference_timed_out"
    case referenceFailed = "reference_failed"
    case nothingToFind = "nothing_to_find"
    case answerUnread = "answer_unread"
    case zoteroNotRunning = "zotero_not_running"
    case zoteroNotAllowed = "zotero_not_allowed"
    case zoteroTooOld = "zotero_too_old"
    case zoteroNotForAgents = "zotero_not_for_agents"
    case notAPdf = "not_a_pdf"
    case pdfTooLarge = "pdf_too_large"
    case pdfUnread = "pdf_unread"
    case noPopplerText = "no_poppler_text"
    case versionNeedsName = "version_needs_name"
    case onlyTextCompared = "only_text_compared"
    case versionGone = "version_gone"
    case badVersionId = "bad_version_id"
    case mainFileMissing = "main_file_missing"
    case mainFileShellName = "main_file_shell_name"
    case timedOut = "timed_out"
    case latexmkUnstarted = "latexmk_unstarted"
    case noPdfMade = "no_pdf_made"
    case latexmkFailed = "latexmk_failed"
    case compactUndefined = "compact_undefined"
    case compactShellEscape = "compact_shell_escape"
    case noPdfYet = "no_pdf_yet"
    case noSynctex = "no_synctex"
    case invalidLine = "invalid_line"
    case noMatchInPdf = "no_match_in_pdf"
    case noOutputHere = "no_output_here"
    case invalidPdfPlace = "invalid_pdf_place"
    case noSuchPage = "no_such_page"
    case noMatchInSource = "no_match_in_source"
    case noSourceFile = "no_source_file"
    case labelUnnumbered = "label_unnumbered"
    case fromPackage = "from_package"
    case noLatexmk = "no_latexmk"
    case noTexpressoThere = "no_texpresso_there"
    case notAFileName = "not_a_file_name"
    case noPackageHas = "no_package_has"
    case installCancelled = "install_cancelled"
    case installTimedOut = "install_timed_out"
    case texliveOlder = "texlive_older"
    case repositoryUnreachable = "repository_unreachable"
    case tlmgrFailed = "tlmgr_failed"
    case miktexInstalls = "miktex_installs"
    case noTlmgr = "no_tlmgr"
    case noHome = "no_home"
    case tinytexThere = "tinytex_there"
    case noDownload = "no_download"
    case downloadMismatch = "download_mismatch"
    case unpackFailed = "unpack_failed"
    case githubUnreachable = "github_unreachable"
    case githubTurnedAway = "github_turned_away"
    case downloadStalled = "download_stalled"
    case downloadFailed = "download_failed"
    case noReleaseYet = "no_release_yet"
    case updateCheckFailed = "update_check_failed"
    case noTinytexTlmgr = "no_tinytex_tlmgr"
    case noPandoc = "no_pandoc"
    case oldPandocInstalled = "old_pandoc_installed"
    case pandocTimedOut = "pandoc_timed_out"
    case pandocFailed = "pandoc_failed"
    case notADocument = "not_a_document"
    case latexAlready = "latex_already"
    case documentTooLarge = "document_too_large"
    case docNeedsMac = "doc_needs_mac"
    case docUnconverted = "doc_unconverted"
    case trackedChanges = "tracked_changes"
    case comments
    case textBoxes = "text_boxes"
    case importedFrom = "imported_from"
    case importedForXelatex = "imported_for_xelatex"
    case importedForLualatex = "imported_for_lualatex"
    case importedFontTried = "imported_font_tried"
    case importedFontNeeded = "imported_font_needed"
    case notALibrary = "not_a_library"
    case libraryTooLarge = "library_too_large"
    case noReferences = "no_references"
    case stringDefinedOtherwise = "string_defined_otherwise"
    case noBbl = "no_bbl"
    case inputLeft = "input_left"
    case noLatexdiff = "no_latexdiff"
    case versionWithoutMain = "version_without_main"
    case latexdiffTimedOut = "latexdiff_timed_out"
    case latexdiffFailed = "latexdiff_failed"
    case changesNotCompiled = "changes_not_compiled"
    case noGit = "no_git"
    case noRepository = "no_repository"
    case gitRunsAProgram = "git_runs_a_program"
    case gitChangesConnection = "git_changes_connection"
    case gitNotForAgents = "git_not_for_agents"
    case gitTimedOut = "git_timed_out"
    case gitFailed = "git_failed"
    case gitSignIn = "git_sign_in"
    case gitNoIdentity = "git_no_identity"
    case commitNeedsMessage = "commit_needs_message"
    case nothingStaged = "nothing_staged"
    case conflictsLeft = "conflicts_left"
    case noUpstream = "no_upstream"
    case pushRejected = "push_rejected"
    case notAGitUrl = "not_a_git_url"
    case taggingNoMain = "tagging_no_main"
    case latexTooOldToTag = "latex_too_old_to_tag"
    case engineCantTag = "engine_cant_tag"
    case liveUnpatched = "live_unpatched"
    case liveNoMain = "live_no_main"
    case noTexpresso = "no_texpresso"
    case texpressoUnstarted = "texpresso_unstarted"
    case texpressoUnsynced = "texpresso_unsynced"
    case texpressoExited = "texpresso_exited"
    case texpressoUnsent = "texpresso_unsent"
    case viewerStopped = "viewer_stopped"
}

nonisolated struct MoveLines: SourceRequest {
    typealias Reply = Change?
    static let command = "MoveLines"

    var selections: [TextRange]
    var up: Bool
}

nonisolated struct NextTableCell: SourceRequest {
    typealias Reply = Change?
    static let command = "NextTableCell"

    var selection: TextRange
    var step: Int
}

nonisolated struct Open: SessionRequest {
    typealias Reply = String?
    static let command = "Open"

    var path: String
}

nonisolated struct OpenDocument: Decodable, Hashable, Sendable {
    var path: String
    var unsaved: Bool
}

nonisolated struct OpenFile: Decodable, Hashable, Sendable {
    var path: String
    var kind: FileKind
    var text: Bool
}

nonisolated struct OpenPath: LibraryRequest {
    typealias Reply = Opening
    static let command = "OpenPath"

    var path: String
    var deferRelist: Bool?
}

nonisolated struct OpenProject: SessionRequest {
    typealias Reply = UiState
    static let command = "OpenProject"

    var id: String
    var autoCompile: Bool
}

nonisolated struct Opening: Decodable, Hashable, Sendable {
    var project: ProjectInfo
    var file: String?
}

nonisolated struct OutlineNode: Decodable, Hashable, Sendable {
    var index: Int
    var heading: Heading
    var foldKey: String
    var children: [OutlineNode]?
}

nonisolated struct PageClick: Encodable, Hashable, Sendable {
    var text: String
    var at: Int
}

nonisolated struct PageImage: SessionRequest {
    typealias Reply = RenderedPage
    static let command = "PageImage"

    var page: Int
    var region: Region?
    var scale: Double?
}

nonisolated struct PageLines: SessionRequest {
    typealias Reply = [PageSpan]
    static let command = "PageLines"

    var page: Int
}

nonisolated struct PageRange: Decodable, Hashable, Sendable {
    var first: Int
    var last: Int
}

nonisolated struct PageSpan: Decodable, Hashable, Sendable {
    var file: String
    var from: Int
    var to: Int
}

nonisolated struct PandocStatus: Decodable, Hashable, Sendable {
    var path: String
    var version: String
}

nonisolated struct Partner: SourceRequest {
    typealias Reply = Int?
    static let command = "Partner"

    var at: Int
}

nonisolated struct PasteRich: SourceRequest {
    typealias Reply = Change?
    static let command = "PasteRich"

    var selection: TextRange
    var html: String
    var booktabs: Bool
}

nonisolated struct PasteTable: SourceRequest {
    typealias Reply = Change?
    static let command = "PasteTable"

    var selection: TextRange
    var cells: String
    var booktabs: Bool
}

nonisolated struct PdfHit: Decodable, Hashable, Sendable {
    var page: Int
    var start: Int
    var end: Int
}

nonisolated struct PdfPage: Encodable, Hashable, Sendable {
    var page: Int
    var text: String
    var near: [TextRange]
}

nonisolated struct PdfPlace: Codable, Hashable, Sendable {
    var page: Int
    var x: Double
    var y: Double
}

nonisolated struct PdfReference: Decodable, Hashable, Sendable {
    var id: String?
    var title: String?
}

nonisolated struct ProjectEdits: Decodable, Hashable, Sendable {
    var edits: DocumentEdits?
    var written: [Written]
    var snapshot: String?
}

nonisolated struct ProjectInfo: Decodable, Hashable, Sendable {
    var id: String
    var name: String
    var mtime: UInt64
    var mainFile: String
    var path: String
    var opened: Bool
    var missing: Bool
    var pdf: String?
}

nonisolated struct ProjectSettings: Decodable, Hashable, Sendable {
    var mainFile: String
    var engine: Engine
    var stopOnFirstError: Bool
    var shellEscape: Bool
    var wordLimit: Int?
    var pageLimit: Int?
}

nonisolated struct ProjectState: Decodable, Hashable, Sendable {
    var name: String
    var root: String
    var settings: ProjectSettings
    var problem: Message?
}

nonisolated struct ProjectSummary: SessionRequest {
    typealias Reply = Summary
    static let command = "ProjectSummary"
}

nonisolated enum ProjectTemplate: String, Encodable, CaseIterable, Hashable, Sendable {
    case blank, article, report, beamer, beamerPlain, beamerBerlin, beamerBerkeley, poster, thesis, cv, letter, ieee, acm, springer, elsevier, apa, tour

    var title: String {
        switch self {
        case .blank: "Blank"
        case .article: "Article"
        case .report: "Report"
        case .beamer: "Presentation"
        case .beamerPlain: "Presentation (Plain)"
        case .beamerBerlin: "Presentation (Berlin)"
        case .beamerBerkeley: "Presentation (Berkeley)"
        case .poster: "Poster"
        case .thesis: "Thesis"
        case .cv: "CV"
        case .letter: "Letter"
        case .ieee: "IEEE Article"
        case .acm: "ACM Article"
        case .springer: "Springer LNCS Article"
        case .elsevier: "Elsevier Article"
        case .apa: "APA Article"
        case .tour: "First Project Tour"
        }
    }
}

nonisolated struct PutBack: SessionRequest {
    typealias Reply = Done
    static let command = "PutBack"

    var path: String
    var trashed: String
}

nonisolated struct PutBackProject: LibraryRequest {
    typealias Reply = Done
    static let command = "PutBackProject"

    var id: String
    var trashed: String
}

nonisolated struct QuickHelp: Decodable, Hashable, Sendable {
    var kind: SymbolKind
    var title: String
    var detail: String
    var place: FilePlace?
    var shown: ForwardLoc?
}

nonisolated struct QuickOpen: SessionRequest {
    typealias Reply = [QuickOpenItem]
    static let command = "QuickOpen"

    var query: String
}

nonisolated struct QuickOpenItem: Decodable, Hashable, Sendable {
    var kind: QuickOpenKind
    var title: String
    var detail: String
    var path: String
    var line: Int?
}

nonisolated enum QuickOpenKind: String, Decodable, CaseIterable, Hashable, Sendable {
    case file, heading, label
}

nonisolated struct ReadText: SessionRequest {
    typealias Reply = FileText
    static let command = "ReadText"

    var path: String
    var from: Int?
    var to: Int?
}

nonisolated enum Reason: String, Decodable, CaseIterable, Hashable, Sendable {
    case replaceAll, rename, addPackage, restore, addCitation, tidyBibliography, importReferences, commentAsTodo, tagging, agent, pull, discard, abortMerge, zipChanges, beforeOutside, outside, whileClosed

    var title: String {
        switch self {
        case .replaceAll: "Before Replace All"
        case .rename: "Before Rename"
        case .addPackage: "Before Adding a Package"
        case .restore: "Before Restore"
        case .addCitation: "Before Adding a Citation"
        case .tidyBibliography: "Before Tidying the Bibliography"
        case .importReferences: "Before Importing References"
        case .commentAsTodo: "Before Turning a Comment into a Todo Note"
        case .tagging: "Before Changing Tagging"
        case .agent: "Before an Agent’s Edits"
        case .pull: "Before a Pull"
        case .discard: "Before Discarding Changes"
        case .abortMerge: "Before Aborting the Merge"
        case .zipChanges: "Before Changes from a Zip"
        case .beforeOutside: "Before Changes from Outside TeXLocal"
        case .outside: "Changed Outside TeXLocal"
        case .whileClosed: "Changed While TeXLocal Was Closed"
        }
    }
}

nonisolated struct ReferenceAt: SourceRequest {
    typealias Reply = TextRange?
    static let command = "ReferenceAt"

    var at: Int
}

nonisolated struct ReferenceInPdf: SessionRequest {
    typealias Reply = PdfReference
    static let command = "ReferenceInPdf"

    var path: String
}

nonisolated struct Region: Codable, Hashable, Sendable {
    var x: Double
    var y: Double
    var width: Double
    var height: Double
}

nonisolated struct Released: Decodable, Hashable, Sendable {
    var version: String
    var name: String
    var notes: String
    var page: String
}

nonisolated struct ReloadProjects: LibraryRequest {
    typealias Reply = Done
    static let command = "ReloadProjects"
}

nonisolated struct Rename: SessionRequest {
    typealias Reply = RenameResult?
    static let command = "Rename"

    var from: String
    var to: String
}

nonisolated struct RenameProject: LibraryRequest {
    typealias Reply = ProjectInfo
    static let command = "RenameProject"

    var id: String
    var name: String
}

nonisolated struct RenameResult: Decodable, Hashable, Sendable {
    var from: String
    var to: String
}

nonisolated struct RenameSymbol: SessionRequest {
    typealias Reply = ProjectEdits
    static let command = "RenameSymbol"

    var kind: SymbolKind
    var from: String
    var to: String
}

nonisolated struct Renamed: Decodable, Hashable, Sendable {
    var from: String
    var to: String
}

nonisolated struct RenderMath: SyntaxRequest {
    typealias Reply = MathSvg?
    static let command = "RenderMath"

    var tex: String
    var display: Bool
    var size: Double
}

nonisolated struct RenderedPage: Decodable, Hashable, Sendable {
    var page: Int
    var png: Data
    var width: Int
    var height: Int
    var pageWidth: Double
    var pageHeight: Double
    var region: Region
    var scale: Double
}

nonisolated struct Replace: SessionRequest {
    typealias Reply = ProjectEdits
    static let command = "Replace"

    var query: String
    var replacement: String
    var matchCase: Bool
    var wholeWord: Bool
}

nonisolated struct Replied<Payload: Decodable & Sendable>: Decodable, Sendable {
    var id: UInt64
    var answer: Answered<Payload>
}

nonisolated struct ReplyComment: SourceRequest {
    typealias Reply = Change?
    static let command = "ReplyComment"

    var line: Int
    var author: String
    var date: String
    var text: String
    var selections: [TextRange]
}

nonisolated enum Resolution: String, Encodable, CaseIterable, Hashable, Sendable {
    case save, revert, cancel, close
}

nonisolated struct Resolve: SessionRequest {
    typealias Reply = Done
    static let command = "Resolve"

    var path: String
    var answer: Resolution
}

nonisolated struct ResolveComment: SourceRequest {
    typealias Reply = Change?
    static let command = "ResolveComment"

    var line: Int
    var selections: [TextRange]
}

nonisolated struct RestorationProject: Decodable, Hashable, Sendable {
    var name: String
    var missing: Bool
}

nonisolated struct RestoreVersion: SessionRequest {
    typealias Reply = ProjectEdits
    static let command = "RestoreVersion"

    var id: String
    var paths: [String]?
}

nonisolated enum Said<Payload: Decodable & Sendable>: Decodable, Sendable {
    case reply(Replied<Payload>)
    case event(SessionEvent)
    case library(LibrarySection)
    case log(Log)
    case agentOpen(AgentOpen)

    enum CodingKeys: String, CodingKey { case type, value }
}

nonisolated extension Said {
    init(from decoder: any Decoder) throws {
        let wire = try decoder.container(keyedBy: CodingKeys.self)
        switch try wire.decode(String.self, forKey: .type) {
        case "reply": self = .reply(try wire.decode(Replied<Payload>.self, forKey: .value))
        case "event": self = .event(try wire.decode(SessionEvent.self, forKey: .value))
        case "library": self = .library(try wire.decode(LibrarySection.self, forKey: .value))
        case "log": self = .log(try wire.decode(Log.self, forKey: .value))
        case "agentOpen": self = .agentOpen(try wire.decode(AgentOpen.self, forKey: .value))
        case let type: throw DecodingError.dataCorruptedError(forKey: .type, in: wire, debugDescription: "No case \(type)")
        }
    }
}

nonisolated struct Save: SessionRequest {
    typealias Reply = Bool
    static let command = "Save"

    var reporting: Bool
}

nonisolated struct SaveVersion: SessionRequest {
    typealias Reply = Snapshot?
    static let command = "SaveVersion"

    var name: String
}

nonisolated struct Search: SessionRequest {
    typealias Reply = [SearchGroup]
    static let command = "Search"

    var query: String
    var matchCase: Bool
    var wholeWord: Bool
}

nonisolated struct SearchGroup: Decodable, Hashable, Sendable {
    var file: String
    var hits: [SearchHit]
}

nonisolated struct SearchHit: Decodable, Hashable, Sendable {
    var file: String
    var line: Int
    var column: Int
    var length: Int
    var before: String
    var match: String
    var after: String
}

nonisolated struct SelectsCommand: SourceRequest {
    typealias Reply = Bool
    static let command = "SelectsCommand"

    var selection: TextRange
}

nonisolated struct SessionEvent: Decodable, Hashable, Sendable {
    var session: UInt64
    var event: Event
}

nonisolated enum SessionSection: Decodable, Hashable, Sendable {
    case lifecycle(Lifecycle)
    case project(ProjectState)
    case tree([TreeNode])
    case documents([DocumentState])
    case openFile(OpenFile?)
    case outline(Analysis?)
    case comments([FileThreads])
    case build(BuildState)
    case buildLog(String)
    case shownPdf(ShownPdf)
    case live(LiveState)
    case liveLog(String)

    enum CodingKeys: String, CodingKey { case type, value }
}

nonisolated extension SessionSection {
    init(from decoder: any Decoder) throws {
        let wire = try decoder.container(keyedBy: CodingKeys.self)
        switch try wire.decode(String.self, forKey: .type) {
        case "lifecycle": self = .lifecycle(try wire.decode(Lifecycle.self, forKey: .value))
        case "project": self = .project(try wire.decode(ProjectState.self, forKey: .value))
        case "tree": self = .tree(try wire.decode([TreeNode].self, forKey: .value))
        case "documents": self = .documents(try wire.decode([DocumentState].self, forKey: .value))
        case "openFile": self = .openFile(try wire.decode(OpenFile?.self, forKey: .value))
        case "outline": self = .outline(try wire.decode(Analysis?.self, forKey: .value))
        case "comments": self = .comments(try wire.decode([FileThreads].self, forKey: .value))
        case "build": self = .build(try wire.decode(BuildState.self, forKey: .value))
        case "buildLog": self = .buildLog(try wire.decode(String.self, forKey: .value))
        case "shownPdf": self = .shownPdf(try wire.decode(ShownPdf.self, forKey: .value))
        case "live": self = .live(try wire.decode(LiveState.self, forKey: .value))
        case "liveLog": self = .liveLog(try wire.decode(String.self, forKey: .value))
        case let type: throw DecodingError.dataCorruptedError(forKey: .type, in: wire, debugDescription: "No case \(type)")
        }
    }
}

nonisolated struct SetAgentAccess: LibraryRequest {
    typealias Reply = Done
    static let command = "SetAgentAccess"

    var access: AgentAccess
}

nonisolated struct SetHeading: SourceRequest {
    typealias Reply = Insertion
    static let command = "SetHeading"

    var caret: Int
    var command: String
}

nonisolated struct SetOptions: SessionRequest {
    typealias Reply = Done
    static let command = "SetOptions"

    var autoCompile: Bool
}

nonisolated struct SetSettings: SessionRequest {
    typealias Reply = Done
    static let command = "SetSettings"

    var patch: SettingsPatch
}

nonisolated struct SetTableCell: SourceRequest {
    typealias Reply = Change?
    static let command = "SetTableCell"

    var selection: TextRange
    var row: Int
    var cell: Int
    var text: String
}

nonisolated struct SetTagging: SessionRequest {
    typealias Reply = ProjectEdits
    static let command = "SetTagging"

    var on: Bool
}

nonisolated struct SetTexDir: LibraryRequest {
    typealias Reply = TexStatus
    static let command = "SetTexDir"

    var dir: String?
}

nonisolated struct SetTexpressoDir: LibraryRequest {
    typealias Reply = TexStatus
    static let command = "SetTexpressoDir"

    var dir: String?
}

nonisolated struct SetUiState: SessionRequest {
    typealias Reply = Done
    static let command = "SetUiState"

    var patch: UiPatch
}

nonisolated struct SetUpdateChecks: LibraryRequest {
    typealias Reply = Done
    static let command = "SetUpdateChecks"

    var on: Bool
}

nonisolated struct SettingsPatch: Encodable, Hashable, Sendable {
    var mainFile: String?
    var engine: Engine?
    var stopOnFirstError: Bool?
    var shellEscape: Bool?
    var wordLimit: Int?
    var pageLimit: Int?
}

nonisolated enum Severity: String, Decodable, CaseIterable, Hashable, Sendable {
    case error, warning
}

nonisolated struct ShownFile: Decodable, Hashable, Sendable {
    var path: String
    var line: Int?
}

nonisolated struct ShownPdf: Decodable, Hashable, Sendable {
    var path: String?
    var version: UInt64
    var live: Bool
}

nonisolated struct Skipped: Decodable, Hashable, Sendable {
    var key: String
    var inBibliography: String
}

nonisolated struct Snapshot: Decodable, Hashable, Sendable {
    var id: String
    var time: Int
    var name: String?
    var reason: Reason?
    var reasonTitle: String?
    var changed: [ChangedFile]
}

nonisolated struct SnippetField: Codable, Hashable, Sendable {
    var start: Int
    var length: Int
    var index: Int
}

nonisolated struct StartLive: SessionRequest {
    typealias Reply = Done
    static let command = "StartLive"
}

nonisolated struct StartSnippet: SourceRequest {
    typealias Reply = TextRange?
    static let command = "StartSnippet"

    var fields: [SnippetField]
    var at: Int
}

nonisolated struct StopCompile: SessionRequest {
    typealias Reply = Done
    static let command = "StopCompile"
}

nonisolated struct StopLive: SessionRequest {
    typealias Reply = Done
    static let command = "StopLive"
}

nonisolated struct Stopped: Decodable, Hashable, Sendable {
    var unsaved: [String]
}

nonisolated struct StylesAt: SourceRequest {
    typealias Reply = TextStyles
    static let command = "StylesAt"

    var selection: TextRange
}

nonisolated struct Summary: Decodable, Hashable, Sendable {
    var name: String
    var root: String
    var settings: ProjectSettings
    var files: [String]
    var words: Int?
    var wordLimit: Limit?
    var pdf: String?
    var build: BuildSummary
    var documents: [OpenDocument]
    var shown: ShownFile?
}

nonisolated struct Symbol: Decodable, Hashable, Sendable {
    var glyph: String
    var command: String
}

nonisolated struct SymbolAt: SourceRequest {
    typealias Reply = SymbolName?
    static let command = "SymbolAt"

    var at: Int
}

nonisolated struct SymbolGroup: Decodable, Hashable, Sendable {
    var title: String
    var symbols: [Symbol]
}

nonisolated enum SymbolKind: String, Codable, CaseIterable, Hashable, Sendable {
    case command, environment, label, citation, entryType, file

    var title: String {
        switch self {
        case .command: "Command"
        case .environment: "Environment"
        case .label: "Label"
        case .citation: "Citation"
        case .entryType: "Entry Type"
        case .file: "File"
        }
    }
}

nonisolated struct SymbolName: Decodable, Hashable, Sendable {
    var kind: SymbolKind
    var name: String
}

nonisolated struct SynctexForward: SessionRequest {
    typealias Reply = ForwardLoc
    static let command = "SynctexForward"

    var file: String
    var line: Int
}

nonisolated struct SynctexInverse: SessionRequest {
    typealias Reply = InverseLoc
    static let command = "SynctexInverse"

    var page: Double
    var x: Double
    var y: Double
    var click: PageClick?
}

nonisolated struct SynctexMatch: SessionRequest {
    typealias Reply = PdfHit?
    static let command = "SynctexMatch"

    var file: String
    var line: Int
    var column: Int
    var pages: [PdfPage]
}

nonisolated struct Tabbing: Decodable, Hashable, Sendable {
    var field: TextRange?
    var edits: [TextEdit]
}

nonisolated struct TableAt: SourceRequest {
    typealias Reply = TableGrid?
    static let command = "TableAt"

    var selection: TextRange
}

nonisolated struct TableGrid: Decodable, Hashable, Sendable {
    var environment: String
    var range: TextRange
    var columns: [TableGridColumn]
    var rules: [String]
    var rows: [TableGridRow]
    var after: [String]
    var refused: Message?
}

nonisolated struct TableGridCell: Decodable, Hashable, Sendable {
    var text: String
    var range: TextRange
    var columns: Int
}

nonisolated struct TableGridColumn: Decodable, Hashable, Sendable {
    var align: ColumnAlign?
    var width: String?
    var spec: String
}

nonisolated struct TableGridRow: Decodable, Hashable, Sendable {
    var before: [String]
    var cells: [TableGridCell]
    var end: String
    var after: [String]
}

nonisolated enum Tagging: String, Decodable, CaseIterable, Hashable, Sendable {
    case off, on, ownKeys
}

nonisolated struct TaggingFindings: Decodable, Hashable, Sendable {
    var tagging: Tagging
    var problems: [Message]
    var packages: [UnsupportedPackage]
    var figures: [UndescribedGraphic]
    var listRead: String
    var listThrough: String?
}

nonisolated struct TaggingReport: SessionRequest {
    typealias Reply = TaggingFindings
    static let command = "TaggingReport"
}

nonisolated enum TaggingSupport: String, Decodable, CaseIterable, Hashable, Sendable {
    case currentlyIncompatible, noSupport
}

nonisolated struct Template: Decodable, Hashable, Sendable {
    var title: String
    var body: String
    var inline: Bool
}

nonisolated struct Templates: Decodable, Hashable, Sendable {
    var math: [Template]
    var insert: [Template]
    var list: [Template]
    var references: [Template]
}

nonisolated struct TexStatus: Decodable, Hashable, Sendable {
    var available: Bool
    var latexmkVersion: String?
    var texDir: String?
    var found: String?
    var texpresso: String?
    var texpressoDir: String?
}

nonisolated struct TextEdit: Codable, Hashable, Sendable {
    var start: Int
    var length: Int
    var text: String
}

nonisolated struct TextRange: Codable, Hashable, Sendable {
    var start: Int
    var length: Int
}

nonisolated enum TextStyle: String, Encodable, CaseIterable, Hashable, Sendable {
    case bold, italic, underline
}

nonisolated struct TextStyles: Decodable, Hashable, Sendable {
    var bold: [TextEdit]?
    var italic: [TextEdit]?
    var underline: [TextEdit]?
}

nonisolated struct Threads: SourceRequest {
    typealias Reply = [CommentThread]
    static let command = "Threads"
}

nonisolated struct TidyBibliography: SessionRequest {
    typealias Reply = [Finding]
    static let command = "TidyBibliography"
}

nonisolated enum TidyFix: Codable, Hashable, Sendable {
    case merge(Merge)
    case rename(KeyRename)

    enum CodingKeys: String, CodingKey { case type, value }
}

nonisolated extension TidyFix {
    init(from decoder: any Decoder) throws {
        let wire = try decoder.container(keyedBy: CodingKeys.self)
        switch try wire.decode(String.self, forKey: .type) {
        case "merge": self = .merge(try wire.decode(Merge.self, forKey: .value))
        case "rename": self = .rename(try wire.decode(KeyRename.self, forKey: .value))
        case let type: throw DecodingError.dataCorruptedError(forKey: .type, in: wire, debugDescription: "No case \(type)")
        }
    }

    func encode(to encoder: any Encoder) throws {
        var wire = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .merge(let value):
            try wire.encode("merge", forKey: .type)
            try wire.encode(value, forKey: .value)
        case .rename(let value):
            try wire.encode("rename", forKey: .type)
            try wire.encode(value, forKey: .value)
        }
    }
}

nonisolated struct TodoNotes: Decodable, Hashable, Sendable {
    var edits: DocumentEdits?
    var written: [Written]
    var snapshot: String?
    var addedTo: String?
    var needsPackage: Bool
}

nonisolated struct ToggleComment: SourceRequest {
    typealias Reply = [TextEdit]
    static let command = "ToggleComment"

    var selections: [TextRange]
}

nonisolated struct ToggleStyle: SourceRequest {
    typealias Reply = Change
    static let command = "ToggleStyle"

    var selections: [TextRange]
    var style: TextStyle
}

nonisolated enum Topic: String, Decodable, CaseIterable, Hashable, Sendable {
    case badBox, undefinedReference
}

nonisolated struct Trash: SessionRequest {
    typealias Reply = String?
    static let command = "Trash"

    var path: String
}

nonisolated struct TrashProject: LibraryRequest {
    typealias Reply = String
    static let command = "TrashProject"

    var id: String
}

nonisolated struct TreeNode: Decodable, Hashable, Sendable {
    var name: String
    var path: String
    var kind: FileKind?
    var children: [TreeNode]?
    var main: Bool
}

nonisolated struct TypeText: SourceRequest {
    typealias Reply = Keystroke
    static let command = "TypeText"

    var selection: TextRange
    var text: String
    var autoPair: Bool
}

nonisolated struct UiPatch: Encodable, Hashable, Sendable {
    var expandedFolders: [String]?
    var foldedHeadings: [String]?
    var place: UiPlace?
}

nonisolated struct UiPlace: Encodable, Hashable, Sendable {
    var file: String?
    var line: Int?
    var zoom: Zoom?
    var pdfPlace: PdfPlace?
}

nonisolated struct UiState: Decodable, Hashable, Sendable {
    var expandedFolders: [String]
    var foldedHeadings: [String]
    var file: String?
    var line: Int?
    var zoom: Zoom?
    var pdfPlace: PdfPlace?
}

nonisolated struct UndescribedGraphic: Decodable, Hashable, Sendable {
    var kind: GraphicKind
    var file: String
    var line: Int
}

nonisolated struct UnsupportedPackage: Decodable, Hashable, Sendable {
    var name: String
    var status: TaggingSupport
    var file: String
    var line: Int
}

nonisolated struct UpdateCheck: Decodable, Hashable, Sendable {
    var current: String
    var latest: Released?
    var newer: Bool
}

nonisolated enum UpdateChecks: String, Decodable, CaseIterable, Hashable, Sendable {
    case notAsked, on, off
}

nonisolated struct UpdatesState: Decodable, Hashable, Sendable {
    var checks: UpdateChecks
}

nonisolated struct Usages: Decodable, Hashable, Sendable {
    var name: String
    var groups: [SearchGroup]
}

nonisolated struct Words: SourceRequest {
    typealias Reply = Int
    static let command = "Words"

    var selection: TextRange
}

nonisolated struct Wrap: SourceRequest {
    typealias Reply = Change
    static let command = "Wrap"

    var selections: [TextRange]
    var template: String
}

nonisolated struct WriteText: SessionRequest {
    typealias Reply = ProjectEdits
    static let command = "WriteText"

    var path: String
    var text: String
}

nonisolated struct Written: Decodable, Hashable, Sendable {
    var file: String
    var count: Int
}

nonisolated struct ZipChange: Decodable, Hashable, Sendable {
    var path: String
    var change: ZipChangeKind
    var binary: Bool
    var tooLarge: Bool
}

nonisolated enum ZipChangeKind: String, Decodable, CaseIterable, Hashable, Sendable {
    case added, changed, missing
}

nonisolated struct ZipChanges: Decodable, Hashable, Sendable {
    var sameProject: Bool
    var files: [ZipChange]
    var same: Int
    var compared: String
}

nonisolated struct ZipDiff: SessionRequest {
    typealias Reply = [DiffLine]
    static let command = "ZipDiff"

    var zip: String
    var path: String
}

nonisolated enum Zoom: Codable, Hashable, Sendable {
    case fitWidth
    case fitPage
    case scale(Double)

    enum CodingKeys: String, CodingKey { case type, value }
}

nonisolated extension Zoom {
    init(from decoder: any Decoder) throws {
        let wire = try decoder.container(keyedBy: CodingKeys.self)
        switch try wire.decode(String.self, forKey: .type) {
        case "fitWidth": self = .fitWidth
        case "fitPage": self = .fitPage
        case "scale": self = .scale(try wire.decode(Double.self, forKey: .value))
        case let type: throw DecodingError.dataCorruptedError(forKey: .type, in: wire, debugDescription: "No case \(type)")
        }
    }

    func encode(to encoder: any Encoder) throws {
        var wire = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .fitWidth: try wire.encode("fitWidth", forKey: .type)
        case .fitPage: try wire.encode("fitPage", forKey: .type)
        case .scale(let value):
            try wire.encode("scale", forKey: .type)
            try wire.encode(value, forKey: .value)
        }
    }
}

@Observable
final class SessionStore {
    private(set) var lifecycle: Lifecycle?
    private(set) var project: ProjectState?
    private(set) var tree: [TreeNode] = []
    private(set) var documents: [DocumentState] = []
    private(set) var openFile: OpenFile?
    private(set) var outline: Analysis?
    private(set) var comments: [FileThreads] = []
    private(set) var build: BuildState?
    private(set) var buildLog: String?
    private(set) var shownPdf: ShownPdf?
    private(set) var live: LiveState?
    private(set) var liveLog: String?

    func apply(_ section: SessionSection) {
        switch section {
        case .lifecycle(let value): self.lifecycle = value
        case .project(let value): self.project = value
        case .tree(let value): self.tree = value
        case .documents(let value): self.documents = value
        case .openFile(let value): self.openFile = value
        case .outline(let value): self.outline = value
        case .comments(let value): self.comments = value
        case .build(let value): self.build = value
        case .buildLog(let value): self.buildLog = value
        case .shownPdf(let value): self.shownPdf = value
        case .live(let value): self.live = value
        case .liveLog(let value): self.liveLog = value
        }
    }
}

@Observable
final class LibraryStore {
    private(set) var projects: [ProjectInfo] = []
    private(set) var tex: TexStatus?
    private(set) var agents: AgentsState?
    private(set) var updates: UpdatesState?

    func apply(_ section: LibrarySection) {
        switch section {
        case .projects(let value): self.projects = value
        case .tex(let value): self.tex = value
        case .agents(let value): self.agents = value
        case .updates(let value): self.updates = value
        }
    }
}
