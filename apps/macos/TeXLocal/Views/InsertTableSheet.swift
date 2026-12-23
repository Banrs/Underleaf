import SwiftUI

struct InsertTableSheet: View {
    let project: ProjectModel
    @State private var rows = 3.0
    @State private var columns = 3.0
    /// The core writes no table with more of either.
    private static let sides = 1.0...100

    var body: some View {
        DialogSheet(title: "Insert Table", action: "Insert", enabled: true) {
            project.views?.perform(.table(rows: Int(rows), columns: Int(columns), booktabs: project.loadsBooktabs))
        } fields: {
            Stepper("Rows", value: $rows, in: Self.sides, format: .number.precision(.fractionLength(0)))
            Stepper("Columns", value: $columns, in: Self.sides, format: .number.precision(.fractionLength(0)))
        }
    }
}
