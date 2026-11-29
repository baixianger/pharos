import SwiftUI

/// Lightweight markdown renderer for Super Agent replies (headings, bold, lists, simple tables).
/// Uses `AttributedString` where possible; tables are parsed separately.
struct MarkdownContentView: View {
    let markdown: String

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(blocks.enumerated()), id: \.offset) { _, block in
                switch block {
                case .paragraph(let text):
                    Text(text)
                        .font(.body)
                        .foregroundStyle(.primary)
                        .frame(maxWidth: .infinity, alignment: .leading)
                case .heading(let text, let level):
                    Text(text)
                        .font(level <= 1 ? .title2.weight(.bold) : .title3.weight(.semibold))
                        .foregroundStyle(.primary)
                        .padding(.top, 4)
                        .frame(maxWidth: .infinity, alignment: .leading)
                case .bullets(let items):
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                            HStack(alignment: .top, spacing: 8) {
                                Text("•")
                                    .font(.body)
                                Text(item)
                                    .font(.body)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                            }
                        }
                    }
                case .table(let headers, let rows):
                    MarkdownTableView(headers: headers, rows: rows)
                }
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(markdown)
    }

    private var blocks: [MarkdownBlock] {
        MarkdownBlockParser.parse(markdown)
    }
}

private enum MarkdownBlock {
    case paragraph(AttributedString)
    case heading(AttributedString, level: Int)
    case bullets([AttributedString])
    case table(headers: [String], rows: [[String]])
}

private enum MarkdownBlockParser {
    static func parse(_ source: String) -> [MarkdownBlock] {
        var blocks: [MarkdownBlock] = []
        let lines = source.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n")
        var index = 0
        var paragraphBuffer: [String] = []
        var bulletBuffer: [String] = []

        func flushParagraph() {
            let joined = paragraphBuffer.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
            paragraphBuffer = []
            guard !joined.isEmpty else { return }
            blocks.append(.paragraph(attributed(joined)))
        }

        func flushBullets() {
            guard !bulletBuffer.isEmpty else { return }
            blocks.append(.bullets(bulletBuffer.map(attributed)))
            bulletBuffer = []
        }

        while index < lines.count {
            let line = lines[index]
            let trimmed = line.trimmingCharacters(in: .whitespaces)

            if trimmed.hasPrefix("|"), looksLikeTable(from: index, in: lines) {
                flushParagraph()
                flushBullets()
                let (table, next) = parseTable(from: index, in: lines)
                blocks.append(table)
                index = next
                continue
            }

            if let heading = parseHeading(trimmed) {
                flushParagraph()
                flushBullets()
                blocks.append(heading)
                index += 1
                continue
            }

            if trimmed.hasPrefix("- ") || trimmed.hasPrefix("* ") {
                flushParagraph()
                let item = String(trimmed.dropFirst(2))
                bulletBuffer.append(item)
                index += 1
                continue
            }

            if trimmed.isEmpty {
                flushParagraph()
                flushBullets()
                index += 1
                continue
            }

            flushBullets()
            paragraphBuffer.append(line)
            index += 1
        }

        flushParagraph()
        flushBullets()
        return blocks
    }

    private static func parseHeading(_ line: String) -> MarkdownBlock? {
        if line.hasPrefix("### ") {
            return .heading(attributed(String(line.dropFirst(4))), level: 3)
        }
        if line.hasPrefix("## ") {
            return .heading(attributed(String(line.dropFirst(3))), level: 2)
        }
        if line.hasPrefix("# ") {
            return .heading(attributed(String(line.dropFirst(2))), level: 1)
        }
        return nil
    }

    private static func looksLikeTable(from index: Int, in lines: [String]) -> Bool {
        guard index + 1 < lines.count else { return false }
        let header = lines[index].trimmingCharacters(in: .whitespaces)
        let sep = lines[index + 1].trimmingCharacters(in: .whitespaces)
        return header.contains("|") && sep.contains("---")
    }

    private static func parseTable(from index: Int, in lines: [String]) -> (MarkdownBlock, Int) {
        let headers = splitRow(lines[index])
        var rowIndex = index + 2
        var rows: [[String]] = []
        while rowIndex < lines.count {
            let trimmed = lines[rowIndex].trimmingCharacters(in: .whitespaces)
            guard trimmed.hasPrefix("|") || trimmed.contains("|") else { break }
            if trimmed.isEmpty { break }
            rows.append(splitRow(lines[rowIndex]))
            rowIndex += 1
        }
        return (.table(headers: headers, rows: rows), rowIndex)
    }

    private static func splitRow(_ line: String) -> [String] {
        var cells = line.split(separator: "|", omittingEmptySubsequences: false).map {
            $0.trimmingCharacters(in: .whitespaces)
        }
        if cells.first?.isEmpty == true { cells.removeFirst() }
        if cells.last?.isEmpty == true { cells.removeLast() }
        return cells
    }

    private static func attributed(_ markdown: String) -> AttributedString {
        if let parsed = try? AttributedString(
            markdown: markdown,
            options: AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        ) {
            return parsed
        }
        return AttributedString(markdown)
    }
}

private struct MarkdownTableView: View {
    let headers: [String]
    let rows: [[String]]

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 0) {
                ForEach(Array(headers.enumerated()), id: \.offset) { _, header in
                    Text(header)
                        .font(.subheadline.weight(.semibold))
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(8)
                }
            }
            .background(Color(uiColor: .tertiarySystemFill))

            ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                Divider()
                HStack(alignment: .top, spacing: 0) {
                    ForEach(Array(row.enumerated()), id: \.offset) { index, cell in
                        Text(cellDisplay(cell))
                            .font(.subheadline)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(8)
                        if index < row.count - 1 {
                            Divider()
                        }
                    }
                }
            }
        }
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .stroke(Color(uiColor: .separator), lineWidth: 0.5)
        )
        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
    }

    private func cellDisplay(_ cell: String) -> String {
        switch cell.trimmingCharacters(in: .whitespaces) {
        case "✓", "yes", "Yes", "true": "✅"
        case "✗", "x", "X", "no", "No", "false": "❌"
        default: cell
        }
    }
}
