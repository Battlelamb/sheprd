import SheprdFleetLog
import SheprdRemoteCore

extension ChatTableController {
    static let hostedID = "ChatHosted"

    /// The message a Markdown block's row is part of.
    static func markdownEntry(_ id: String) -> String? {
        let parts = id.split(separator: "/")
        return parts.count == 3 && parts[0] == "md" ? String(parts[1]) : nil
    }

    static func idString(_ id: ChatTurnRow.ID) -> String {
        switch id {
        case let .divider(e): "div/\(e)"
        case let .prompt(e): "prompt/\(e)"
        case let .steps(e): "steps/\(e)"
        case let .entry(e): "entry/\(e)"
        case let .markdownBlock(e, i): "md/\(e)/\(i)"
        case let .changes(e): "changes/\(e)"
        case let .showFullHere(e): "showFull/\(e)"
        }
    }

    static func entryID(from id: ChatTurnRow.ID) -> EntryId {
        switch id {
        case let .divider(e), let .prompt(e), let .steps(e), let .entry(e),
             let .markdownBlock(e, _), let .changes(e), let .showFullHere(e):
            return e
        }
    }

    static func reuseID(for kind: ItemKind) -> String {
        switch kind {
        case .divider:
            ChatDividerCell.reuseID
        case let .prompt(_, _, _, _, _, brief, _):
            brief == nil ? ChatPromptCell.reuseID : Self.hostedID
        case .steps:
            ChatStepsCell.reuseID
        case .tool, .agentMessage, .showFullHere, .loadMore, .truncated, .secret, .queued, .outgoing:
            Self.hostedID
        case let .markdownBlock(block):
            switch block {
            case .paragraph, .heading, .list: ChatTextBlockCell.reuseID
            case .quote: ChatQuoteCell.reuseID
            case let .code(language, text, closed):
                HTMLFence.isHTML(language) || ComponentFence.runs(language, text, closed: closed)
                    || FenceDiagram.draws(language: language, source: text, closed: closed) ? Self.hostedID : ChatCodeCell.reuseID
            case .rule: ChatDividerCell.reuseID
            case .table: Self.hostedID
            }
        case let .changes(_, _, expanded):
            expanded ? Self.hostedID : ChatChangesCollapsedCell.reuseID
        case let .entry(entry):
            switch entry.kind {
            case .thought: ChatLabelCell.reuseID
            default: Self.hostedID
            }
        case .problem:
            ChatTextBlockCell.reuseID
        }
    }
}
