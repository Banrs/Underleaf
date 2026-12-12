import Foundation

private var undoLane: Task<Void, Never>?

extension UndoManager {
    func registerAsyncUndo<Target: AnyObject>(withTarget target: Target, actionName: String,
                                              undo: @escaping @MainActor () async -> Bool,
                                              redo: @escaping @MainActor () async -> Bool) {
        // UndoManager needs the reverse action registered synchronously. A failure also invalidates
        // any reversals already queued, e.g. Redo must not trash another file after a failed Put Back.
        var failed = false
        func register(_ manager: UndoManager, undoing: Bool) {
            manager.registerUndo(withTarget: target) { [weak manager] _ in
                guard let manager else { return }
                register(manager, undoing: !undoing)
                let previous = undoLane, step = undoing ? undo : redo
                undoLane = Task {
                    await previous?.value
                    guard !failed, await !step() else { return }
                    failed = true
                    manager.removeAllActions(withTarget: target)
                }
            }
            manager.setActionName(actionName)
        }
        register(self, undoing: true)
    }
}

final class UndoableTrash {
    private weak var undoManager: UndoManager?
    private let trash: () async -> String?
    private let putBack: (String) async -> Bool

    init(undoManager: UndoManager?, trash: @escaping () async -> String?, putBack: @escaping (String) async -> Bool) {
        (self.undoManager, self.trash, self.putBack) = (undoManager, trash, putBack)
    }

    func moveToTrash() async {
        guard var path = await trash() else { return }
        undoManager?.registerAsyncUndo(withTarget: self, actionName: String(localized: "Move to Trash"), undo: {
            await self.putBack(path)
        }, redo: {
            guard let next = await self.trash() else { return false }
            path = next
            return true
        })
    }
}
