import Charts
import SwiftUI

/// One block on its card. The words, tones and order are the server's; only the look is decided
/// here (docs/apps.md: "The server formats, clients draw").
struct BlockCard: View {
    let block: Contract.Drawn

    var body: some View {
        DrawnBlock(block: block)
            .padding(Tokens.spacingL)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Tokens.surface, in: shape)
            .overlay(shape.strokeBorder(Tokens.line, lineWidth: 1))
    }

    private var shape: RoundedRectangle {
        RoundedRectangle(cornerRadius: Tokens.radius, style: .continuous)
    }
}

private struct DrawnBlock: View {
    let block: Contract.Drawn

    var body: some View {
        switch block {
        case .stat(let stat): StatBlock(stat: stat)
        case .status(let status): StatusBlock(status: status)
        case .table(let table): TableBlock(table: table)
        case .list(let list): ListBlock(list: list)
        case .keyvalue(let pairs): KeyValueBlock(pairs: pairs)
        case .diff(let diff): DiffBlock(diff: diff)
        case .chart(let chart): ChartBlock(chart: chart)
        case .timeline(let timeline): TimelineBlock(timeline: timeline)
        case .problems(let list): ProblemsBlock(list: list)
        case .unknown:
            Label("Update the app to see this", systemImage: "arrow.down.app")
                .font(.callout)
                .foregroundStyle(Tokens.muted)
        }
    }
}

// MARK: A value

extension EnvironmentValues {
    private struct OriginKey: EnvironmentKey {
        static let defaultValue: URL? = nil
    }

    /// What a value's link to a path of the console starts from.
    var origin: URL? {
        get { self[OriginKey.self] }
        set { self[OriginKey.self] = newValue }
    }
}

/// A value in the server's words, coloured by its tone, a link when it has somewhere to go.
struct ValueText: View {
    let value: Contract.Value
    @Environment(\.origin) private var origin

    var body: some View {
        if let link {
            Link(destination: link) {
                text.underline()
            }
        } else {
            text.foregroundStyle(value.tone.colour)
        }
    }

    private var text: Text {
        let text = Text(verbatim: value.text)
        return value.code == true ? text.monospaced() : text
    }

    /// Web pages only: a value never opens another app.
    private var link: URL? {
        guard let href = value.href, let url = URL(string: href, relativeTo: origin)?.absoluteURL,
            url.scheme == "https" || url.scheme == "http"
        else { return nil }
        return url
    }
}

extension Optional where Wrapped == Contract.Tone {
    /// A tone's colour. No tone, or one this version does not know, is plain ink.
    var colour: Color {
        switch self {
        case .some(.ok): return Tokens.ok
        case .some(.warn): return Tokens.warn
        case .some(.bad): return Tokens.bad
        case .some(.info): return Tokens.info
        case .some(.muted): return Tokens.muted
        default: return Tokens.ink
        }
    }
}

/// The small line over a value that names it.
private struct Caption: View {
    let text: String

    var body: some View {
        Text(verbatim: text)
            .font(.footnote)
            .foregroundStyle(Tokens.muted)
    }
}

/// What a table or list says when it holds nothing.
private struct EmptyText: View {
    let text: String

    var body: some View {
        Text(verbatim: text)
            .font(.callout)
            .foregroundStyle(Tokens.muted)
    }
}

// MARK: The blocks

private struct StatBlock: View {
    let stat: Contract.Stat

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Caption(text: stat.label)
            ValueText(value: stat.value)
                .font(.title.bold())
        }
        .accessibilityElement(children: .combine)
    }
}

private struct StatusBlock: View {
    let status: Contract.Status

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Caption(text: status.label)
            HStack(alignment: .firstTextBaseline, spacing: Tokens.spacingS) {
                Image(systemName: "circle.fill")
                    .imageScale(.small)
                    .font(.footnote)
                    .foregroundStyle(status.value.tone.colour)
                    .accessibilityHidden(true)
                ValueText(value: status.value)
                    .font(.headline)
            }
            if let detail = status.detail {
                ValueText(value: detail)
                    .font(.callout)
            }
        }
        .accessibilityElement(children: .combine)
    }
}

private struct TableBlock: View {
    let table: Contract.Table
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        if table.rows.isEmpty {
            EmptyText(text: table.empty)
        } else if typeSize.isAccessibilitySize {
            stacked
        } else {
            ScrollView(.horizontal, showsIndicators: false) { grid }
        }
    }

    private var grid: some View {
        Grid(
            alignment: .leadingFirstTextBaseline, horizontalSpacing: Tokens.spacingL,
            verticalSpacing: Tokens.spacingS
        ) {
            GridRow {
                ForEach(table.columns.indices, id: \.self) { column in
                    Caption(text: table.columns[column].label)
                        .gridColumnAlignment(table.columns[column].numeric ? .trailing : .leading)
                }
            }
            ForEach(table.rows.indices, id: \.self) { row in
                Divider()
                    .gridCellUnsizedAxes(.horizontal)
                GridRow {
                    ForEach(table.rows[row].indices, id: \.self) { column in
                        cell(row, column)
                            .frame(maxWidth: 260, alignment: alignment(column))
                    }
                }
            }
        }
    }

    /// At the largest text sizes a row is read down, not across.
    private var stacked: some View {
        VStack(alignment: .leading, spacing: Tokens.spacingL) {
            ForEach(table.rows.indices, id: \.self) { row in
                VStack(alignment: .leading, spacing: Tokens.spacingS) {
                    ForEach(table.rows[row].indices, id: \.self) { column in
                        Caption(text: label(column))
                        cell(row, column)
                    }
                }
                .accessibilityElement(children: .combine)
                if row != table.rows.count - 1 {
                    Divider()
                }
            }
        }
    }

    private func cell(_ row: Int, _ column: Int) -> some View {
        ValueText(value: table.rows[row][column])
            .font(.callout)
            .monospacedDigit()
    }

    private func label(_ column: Int) -> String {
        table.columns.indices.contains(column) ? table.columns[column].label : ""
    }

    private func alignment(_ column: Int) -> Alignment {
        table.columns.indices.contains(column) && table.columns[column].numeric
            ? .trailing : .leading
    }
}

private struct ListBlock: View {
    let list: Contract.List

    var body: some View {
        if list.items.isEmpty {
            EmptyText(text: list.empty)
        } else {
            VStack(alignment: .leading, spacing: Tokens.spacingM) {
                ForEach(list.items.indices, id: \.self) { index in
                    VStack(alignment: .leading, spacing: 2) {
                        ValueText(value: list.items[index].title)
                        if let detail = list.items[index].detail {
                            ValueText(value: detail)
                                .font(.footnote)
                        }
                    }
                    .accessibilityElement(children: .combine)
                }
            }
        }
    }
}

private struct KeyValueBlock: View {
    let pairs: Contract.KeyValue

    var body: some View {
        VStack(alignment: .leading, spacing: Tokens.spacingM) {
            ForEach(pairs.rows.indices, id: \.self) { index in
                pair(pairs.rows[index].label, pairs.rows[index].value)
            }
        }
    }

    /// Side by side where both fit, else the value under its label.
    private func pair(_ label: String, _ value: Contract.Value) -> some View {
        ViewThatFits(in: .horizontal) {
            HStack(alignment: .firstTextBaseline, spacing: Tokens.spacingL) {
                Caption(text: label)
                Spacer(minLength: 0)
                ValueText(value: value)
                    .font(.callout)
                    .lineLimit(1)
            }
            VStack(alignment: .leading, spacing: 2) {
                Caption(text: label)
                ValueText(value: value)
                    .font(.callout)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .accessibilityElement(children: .combine)
    }
}

private struct DiffBlock: View {
    let diff: Contract.Diff

    var body: some View {
        VStack(alignment: .leading, spacing: Tokens.spacingM) {
            side("Before", diff.before, Tokens.bad)
            side("After", diff.after, Tokens.ok)
        }
    }

    private func side(_ title: String, _ text: String, _ colour: Color) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Caption(text: title)
            ScrollView(.horizontal, showsIndicators: false) {
                Text(verbatim: text)
                    .font(.footnote.monospaced())
                    .foregroundStyle(Tokens.ink)
                    .textSelection(.enabled)
                    .padding(.leading, Tokens.spacingS)
            }
            .overlay(alignment: .leading) {
                Rectangle()
                    .fill(colour)
                    .frame(width: 2)
            }
        }
    }
}

private struct ChartBlock: View {
    let chart: Contract.Chart
    @State private var selected: String?

    var body: some View {
        VStack(alignment: .leading, spacing: Tokens.spacingS) {
            // The chosen point in the server's words; the last one until a person picks another.
            if let shown {
                HStack(alignment: .firstTextBaseline, spacing: Tokens.spacingS) {
                    Text(verbatim: shown.label)
                        .font(.headline)
                        .foregroundStyle(Tokens.ink)
                    Caption(text: shown.x)
                }
                .accessibilityHidden(true)
            }
            Chart {
                ForEach(chart.points.indices, id: \.self) { index in
                    mark(chart.points[index])
                }
            }
            .chartXAxis {
                AxisMarks(values: ticks) { _ in
                    AxisValueLabel()
                }
            }
            .chartXSelection(value: $selected)
            .frame(height: 200)
        }
    }

    private var shown: Contract.ChartPoint? {
        chart.points.first { $0.x == selected } ?? chart.points.last
    }

    /// At most four labels under the chart, spread evenly.
    private var ticks: [String] {
        let step = max(1, (chart.points.count + 3) / 4)
        return stride(from: 0, to: chart.points.count, by: step).map { chart.points[$0].x }
    }

    @ChartContentBuilder
    private func mark(_ point: Contract.ChartPoint) -> some ChartContent {
        if chart.kind == "bar" {
            BarMark(x: .value("x", point.x), y: .value("y", point.y))
                .foregroundStyle(Color.accentColor)
                .accessibilityLabel(point.x)
                .accessibilityValue(point.label)
        } else if chart.points.count == 1 {
            // A line needs two points to show.
            PointMark(x: .value("x", point.x), y: .value("y", point.y))
                .foregroundStyle(Color.accentColor)
                .accessibilityLabel(point.x)
                .accessibilityValue(point.label)
        } else {
            LineMark(x: .value("x", point.x), y: .value("y", point.y))
                .foregroundStyle(Color.accentColor)
                .accessibilityLabel(point.x)
                .accessibilityValue(point.label)
        }
    }
}

private struct TimelineBlock: View {
    let timeline: Contract.Timeline

    var body: some View {
        VStack(alignment: .leading, spacing: Tokens.spacingL) {
            ForEach(timeline.items.indices, id: \.self) { index in
                item(timeline.items[index])
            }
        }
    }

    private func item(_ item: Contract.TimelineItem) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            if let ms = item.atMs {
                Moment(ms: ms)
            }
            Text(verbatim: item.title)
                .foregroundStyle(Tokens.ink)
            if let detail = item.detail {
                Text(verbatim: detail)
                    .font(.footnote)
                    .foregroundStyle(Tokens.muted)
            }
        }
        .accessibilityElement(children: .combine)
    }
}

private struct ProblemsBlock: View {
    let list: Contract.ProblemList

    var body: some View {
        VStack(alignment: .leading, spacing: Tokens.spacingM) {
            ForEach(list.items.indices, id: \.self) { index in
                ProblemNote(text: list.items[index].message)
            }
        }
    }
}

/// A moment the contract gives only as a time, in the person's own locale and time zone.
struct Moment: View {
    let ms: Int64
    var prefix = ""

    var body: some View {
        Text(
            verbatim: prefix
                + Date(timeIntervalSince1970: Double(ms) / 1000)
                .formatted(date: .abbreviated, time: .shortened)
        )
        .font(.footnote)
        .foregroundStyle(Tokens.muted)
    }
}
