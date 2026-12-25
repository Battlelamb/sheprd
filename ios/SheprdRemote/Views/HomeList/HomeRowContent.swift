import SheprdRemoteCore
import SwiftUI
import UIKit

/// Everything a Home row shows and offers, worked out once when its agent
/// changes rather than each time the row scrolls into view: its words,
/// colors, and pictures (`face`), what a tap, swipe, or long press acts on,
/// and, once asked, its layout at a width.
///
/// `ChatRowLabel` and `AgentTerminalRowLabel` say the same in SwiftUI;
/// both read `RowText`, so the two lists cannot drift apart.
@MainActor
final class HomeRowContent {
    nonisolated static let terminalSymbol = "apple.terminal"

    /// What the row looks like. Two rows with equal faces draw the same,
    /// so an update that leaves a face as it was touches no cell.
    struct Face: Equatable {
        var title: String
        var unread: Bool
        var boldTitle: Bool? = nil
        /// The unread marker, colored by status.
        var rail: Home.AgentStatus?
        /// The rail is dashed: only background work goes on.
        var dashedRail = false
        /// A chat's status line and button; a terminal agent has none.
        var line: ChatStatusLine?
        var drafted = false
        var trailing = Trailing.none
        /// The symbol starting the preview line.
        var symbol: String?
        /// The preview text shown below the title.
        var detail: String
        /// The section already names the worktree when grouped.
        var place: Part?
        var hostname: String?
        var offline = false
        /// The preview is in the text's own color, not dimmed.
        var detailPrimary = false
        var pill: Pill?
        var tags: [String] = []
        /// What VoiceOver reads for the whole row.
        var accessibility = ""
        /// The title and preview are an agent's Markdown (`RowMarkdown`),
        /// not a terminal's screen.
        var markdown = false
    }

    enum Trailing: Equatable {
        case none
        /// How long ago it last answered (`LastAnswer.label`).
        case time(String, unread: Bool)
        case status(Home.AgentStatus)
    }

    struct Part: Equatable {
        var text: String
        /// A workspace whose pull request merged, in that state's color.
        var merged: Bool

        init?(_ workspace: Home.Workspace) {
            guard RowText.showsWorktree(workspace) else { return nil }
            text = workspace.label
            merged = workspace.merged
        }
    }

    enum Pill: Equatable {
        case pullRequest(UInt64, Home.PullRequest.Tone)
        case unopened

        var text: String {
            switch self {
            case let .pullRequest(number, _): "#\(number)"
            case .unopened: "+PR"
            }
        }

        var color: UIColor {
            switch self {
            case let .pullRequest(_, tone): UIColor(tone.color)
            case .unopened: UIColor(Home.PullRequest.Tone.waiting.color)
            }
        }

        /// The words' color (`Tokens.ToneInk`).
        var ink: UIColor {
            switch self {
            case let .pullRequest(_, tone): UIColor(tone.ink)
            case .unopened: UIColor(Home.PullRequest.Tone.waiting.ink)
            }
        }

        /// The state's glyph before the number, as `PullRequestPill` draws it.
        var symbol: String? {
            switch self {
            case let .pullRequest(_, tone): tone.symbol
            case .unopened: nil
            }
        }
    }

    let id: String
    let face: Face
    /// The status the edge index colors it by.
    let status: Home.AgentStatus
    /// What a tap opens.
    let route: Route?
    let read: ReadTarget?
    let favorite: FavoriteTarget?
    let close: CloseTarget?
    /// A chat, which a swipe can ask to summarize.
    let summarize: PaneKey?
    /// A chat waiting on a question, drawn as `AnswerCard` instead.
    let card: ChatItem?

    private var strings: (style: ObjectIdentifier, title: NSAttributedString, detail: NSAttributedString, place: NSAttributedString)?
    private var measured: (key: LayoutKey, layout: HomeRowLayout)?
    private var measuredCard: (key: LayoutKey, problem: String?, layout: HomeCardLayout)?

    init(
        id: String, face: Face, status: Home.AgentStatus, route: Route?, read: ReadTarget?, favorite: FavoriteTarget?,
        close: CloseTarget?, summarize: PaneKey?, card: ChatItem?
    ) {
        self.id = id
        self.face = face
        self.status = status
        self.route = route
        self.read = read
        self.favorite = favorite
        self.close = close
        self.summarize = summarize
        self.card = card
    }

    /// Whether `other` draws as this does and offers the same.
    func looks(like other: HomeRowContent) -> Bool {
        face == other.face && status == other.status && route == other.route && read == other.read && favorite == other.favorite
            && close == other.close && card == other.card
    }

    // MARK: Building

    /// `row` as Home lists it: `grouped` under its workspace's section,
    /// which names it, with `pullRequest` the badge GitHub gave its
    /// workspace, at `now`.
    static func make(_ row: HomeRow, grouped: Bool, pullRequest: Home.PullRequest?, now: Date, offline: Bool = false, luau: LuauAgents? = nil) -> HomeRowContent {
        let pill: Pill? = pullRequest.map { .pullRequest($0.number, $0.tone) } ?? unopened(row.workspace)
        switch row {
        case let .chat(item):
            return chat(item, id: row.id, grouped: grouped, pill: pill, row: row, now: now, offline: offline, luau: luau)
        case let .agent(item):
            return agent(item, id: row.id, grouped: grouped, pill: pill, row: row, now: now, offline: offline, luau: luau)
        }
    }

    private static func unopened(_ workspace: Home.Workspace) -> Pill? {
        workspace.unopenedCommits != nil ? .unopened : nil
    }

    private static func chat(_ item: ChatItem, id: String, grouped: Bool, pill: Pill?, row: HomeRow, now: Date, offline: Bool, luau: LuauAgents?) -> HomeRowContent {
        let title = RowText.title(of: item)
        let (symbol, said) = RowText.detail(of: item)
        let detail = said ?? RowText.emptyLine(item)
        let place = grouped ? nil : Part(item.workspace)
        let line = item.statusLine
        var trailing = Trailing.none
        if !line.carriesTime, let date = item.lastAnswer {
            trailing = .time(LastAnswer.label(date, now: now), unread: item.unread)
        }
        let tags = item.workspace.rowLabels(agent: item.chat.labels)
        var face = Face(
            title: title, unread: item.unread, rail: (line.rail ?? .idle).unreadRail(unread: item.unread),
            dashedRail: item.unread && line.dashedRail, line: line,
            drafted: item.drafted, trailing: trailing, symbol: symbol, detail: detail, place: place,
            hostname: item.computer.name, offline: offline, detailPrimary: item.unread, pill: pill, tags: tags, markdown: true
        )
        luau?.bind(&face, terminal: false)
        face.accessibility = spoken(face, status: line.spoken, lastAnswer: item.lastAnswer)
        let close = CloseTarget.chat(item.key, title: item.chat.title)
        return HomeRowContent(
            id: id, face: face, status: row.status, route: .chat(item.key, title: item.chat.title), read: row.readTarget,
            favorite: row.favoriteTarget, close: close, summarize: item.key, card: item.question == nil ? nil : item
        )
    }

    private static func agent(_ item: TerminalItem, id: String, grouped: Bool, pill: Pill?, row: HomeRow, now: Date, offline: Bool, luau: LuauAgents?) -> HomeRowContent {
        let detail = RowText.terminalPreview(of: item, showsWorkspace: !grouped)
        let place = grouped ? nil : Part(item.workspace)
        let status = item.agent?.status ?? .unknown
        var trailing = Trailing.none
        if item.needsYou || item.working {
            trailing = .status(status)
        } else if let date = item.changed {
            trailing = .time(LastAnswer.label(date, now: now), unread: item.unread)
        }
        let tags = item.workspace.rowLabels(agent: item.agent?.labels)
        var face = Face(
            title: item.title, unread: item.unread, rail: status.unreadRail(unread: item.unread),
            trailing: trailing, symbol: terminalSymbol, detail: detail, place: place,
            hostname: item.computer.name, offline: offline, detailPrimary: item.unread, pill: pill, tags: tags
        )
        luau?.bind(&face, terminal: true)
        face.accessibility = spoken(face, status: status == .idle || status == .unknown ? nil : status.label, lastAnswer: item.changed)
        return HomeRowContent(
            id: id, face: face, status: row.status, route: item.route, read: row.readTarget, favorite: row.favoriteTarget,
            close: item.closeTarget, summarize: nil, card: nil
        )
    }

    /// Use the final layout so VoiceOver follows edited text and omitted footer slots.
    private static func spoken(_ face: Face, status: String?, lastAnswer: Date?) -> String {
        var words: [String] = []
        if face.unread { words.append(String(localized: "Unread")) }
        words.append(face.markdown ? RowMarkdown.plain(face.title) : face.title)
        if let status { words.append(status) }
        if face.drafted { words.append(String(localized: "Draft not sent")) }
        if case .time = face.trailing, let lastAnswer {
            words.append(String(localized: "Last answered \(lastAnswer.formatted(.relative(presentation: .named)))"))
        }
        words.append(face.markdown ? RowMarkdown.plain(face.detail) : String(localized: "Terminal: \(face.detail)"))
        if let place = face.place { words.append(place.text) }
        if let hostname = face.hostname { words.append(hostname) }
        if face.offline { words.append(String(localized: "Offline")) }
        switch face.pill {
        case let .pullRequest(number, tone)?: words.append(String(localized: "Pull request \(number), \(tone.label)"))
        case .unopened?: words.append(String(localized: "No pull request"))
        case nil: break
        }
        words += face.tags
        return words.joined(separator: ", ")
    }

    // MARK: Drawing

    /// The title, preview, and footer place as the row's labels draw them in `style`.
    func text(_ style: HomeRowStyle) -> (title: NSAttributedString, detail: NSAttributedString, place: NSAttributedString) {
        if let strings, strings.style == ObjectIdentifier(style) { return (strings.title, strings.detail, strings.place) }
        let titleFont = (face.boldTitle ?? face.unread) ? style.titleBold : style.title
        let title = face.markdown
            ? RowMarkdownText.attributed(face.title, font: titleFont, color: .label)
            : NSAttributedString(string: face.title, attributes: [.font: titleFont, .foregroundColor: UIColor.label])
        let color: UIColor = face.detailPrimary ? .label : .secondaryLabel
        let detailBase: [NSAttributedString.Key: Any] = [.font: style.detail, .foregroundColor: color]
        let detail = NSMutableAttributedString()
        if let symbol = face.symbol, let image = style.art.symbol(symbol, font: style.detail) {
            detail.append(NSAttributedString(attachment: NSTextAttachment(image: image.withTintColor(color))))
            detail.append(NSAttributedString(string: " ", attributes: detailBase))
            detail.addAttributes([.font: style.detail], range: NSRange(location: 0, length: detail.length))
        }
        detail.append(face.markdown
            ? RowMarkdownText.attributed(face.detail, font: style.detail, color: color)
            : NSAttributedString(string: face.detail, attributes: detailBase))

        let workspace = face.place
        let ink: UIColor = workspace?.merged == true ? UIColor(Home.PullRequest.Tone.merged.ink) : .secondaryLabel
        let place = NSAttributedString(string: workspace?.text ?? "", attributes: [.font: style.caption, .foregroundColor: ink])
        strings = (ObjectIdentifier(style), title, detail, place)
        return (title, detail, place)
    }

    /// The last answer time or terminal status.
    var trailingText: String? {
        switch face.trailing {
        case .none: nil
        case let .time(text, _): text
        case let .status(status): status.label
        }
    }

    /// Where everything sits in a row `width` wide whose content starts
    /// `leading` from its edge and ends `trailing` before the other, kept
    /// until the style or size changes, so a row scrolling back into view,
    /// and the table asking its height, cost nothing.
    func layout(_ style: HomeRowStyle, width: CGFloat, leading: CGFloat, trailing: CGFloat) -> HomeRowLayout {
        let key = LayoutKey(style: ObjectIdentifier(style), width: width, leading: leading, trailing: trailing)
        if let measured, measured.key == key { return measured.layout }
        let layout = HomeRowLayout(self, style: style, width: width, leading: leading, trailing: trailing)
        measured = (key, layout)
        return layout
    }

    /// The card's layout from `make`, kept while the style, width, and
    /// problem hold.
    func cachedCard(_ style: HomeRowStyle, width: CGFloat, problem: String?, make: () -> HomeCardLayout) -> HomeCardLayout {
        let key = LayoutKey(style: ObjectIdentifier(style), width: width, leading: 0, trailing: 0)
        if let measuredCard, measuredCard.key == key, measuredCard.problem == problem { return measuredCard.layout }
        let layout = make()
        measuredCard = (key, problem, layout)
        return layout
    }

    private struct LayoutKey: Equatable {
        let style: ObjectIdentifier
        let width: CGFloat
        let leading: CGFloat
        let trailing: CGFloat
    }
}

/// The frames of a Home row's parts, in its content view.
struct HomeRowLayout {
    var height: CGFloat = HomeRowStyle.minimumHeight
    var rail = CGRect.zero
    var title = CGRect.zero
    var draft = CGRect.zero
    var time = CGRect.zero
    /// The status line's glyph and words, empty without one.
    var glyph = CGRect.zero
    var status = CGRect.zero
    var detail = CGRect.zero
    var place = CGRect.zero
    var hostname = CGRect.zero
    var offline = CGRect.zero
    var pill = CGRect.zero
    var tags: [CGRect] = []
    /// The button last in the row, empty without one.
    var button = CGRect.zero
    /// The centered disclosure chevron.
    var accessory = CGRect.zero
    /// Where the separator under the row starts: under the text.
    var separator: CGFloat = 0

    @MainActor
    init(_ content: HomeRowContent, style: HomeRowStyle, width: CGFloat, leading: CGFloat, trailing: CGFloat) {
        let face = content.face
        let text = content.text(style)
        let textX = leading
        let chevronSize = style.chevron?.size ?? .zero
        let accessoryX = width - trailing - chevronSize.width
        let right = accessoryX - HomeRowStyle.chevronGap
        let available = max(right - textX, 0)
        separator = textX

        // Only a chat can show a separate last-answer time beside the title.
        var used: CGFloat = 0
        let timeFont = Self.timeFont(face, style)
        let timeWidth = content.trailingText.map { TextMeasure.width($0, font: timeFont) } ?? 0
        if face.line != nil, timeWidth > 0 { used += timeWidth + HomeRowStyle.itemGap }
        let draftSize = face.drafted ? (style.art.symbol("pencil.circle.fill", font: style.footnote)?.size ?? .zero) : .zero
        if face.drafted { used += draftSize.width + HomeRowStyle.itemGap }
        let titleWidth = max(available - used, 0)
        let titleHeight = TextMeasure.height(text.title, width: titleWidth, lines: style.titleLines)

        let detailHeight = TextMeasure.height(text.detail, width: available, lines: style.detailLines)
        let footer = HomeRowFooter(face, workspace: text.place, style: style, width: available, terminalWidth: face.line == nil ? timeWidth : 0)

        // Tags wrap under the footer (or preview when no footer shows).
        var tagFrames: [CGRect] = []
        var origin = CGPoint.zero
        var lineHeight: CGFloat = 0
        for tag in face.tags {
            var size = Self.tag(tag, style).size
            size.width = min(size.width, available)
            if origin.x > 0, origin.x + size.width > available {
                origin = CGPoint(x: 0, y: origin.y + lineHeight + HomeRowStyle.tagGap)
                lineHeight = 0
            }
            tagFrames.append(CGRect(origin: origin, size: size))
            origin.x += size.width + HomeRowStyle.tagGap
            lineHeight = max(lineHeight, size.height)
        }
        let tagsHeight = tagFrames.isEmpty ? 0 : origin.y + lineHeight

        let buttonSize: CGSize = face.line?.action.map { style.buttonSize($0.title, prominent: false, width: .greatestFiniteMagnitude) } ?? .zero

        var column = titleHeight + HomeRowStyle.lineGap + detailHeight
        if footer.height > 0 { column += HomeRowStyle.lineGap + 1 + footer.height }
        if tagsHeight > 0 { column += HomeRowStyle.lineGap + 2 + tagsHeight }
        if buttonSize.height > 0 { column += HomeRowStyle.buttonGap + buttonSize.height }
        height = ceil(max(HomeRowStyle.minimumHeight, column + HomeRowStyle.verticalPadding * 2))
        let top = floor((height - column) / 2)

        if style.differentiateWithoutColor {
            let side = HomeRowStyle.railSymbolSide
            rail = CGRect(
                x: leading - HomeRowStyle.railSymbolInset,
                y: round(top + (style.title.lineHeight - side) / 2),
                width: side,
                height: side
            )
        } else {
            rail = CGRect(
                x: leading - HomeRowStyle.railInset,
                y: top + 2,
                width: HomeRowStyle.railWidth,
                height: max(column - 4, 16)
            )
        }
        title = CGRect(x: textX, y: top, width: titleWidth, height: titleHeight)
        var x = right
        let timeBaseline = top + style.title.ascender
        if face.line != nil, timeWidth > 0 {
            x -= timeWidth
            let y = timeBaseline - timeFont.ascender
            time = CGRect(x: x, y: round(y), width: timeWidth, height: ceil(timeFont.lineHeight))
            x -= HomeRowStyle.itemGap
        }
        if face.drafted {
            x -= draftSize.width
            draft = CGRect(x: x, y: round(top + (style.title.lineHeight - draftSize.height) / 2), width: draftSize.width, height: draftSize.height)
        }
        let detailY = top + titleHeight + HomeRowStyle.lineGap
        detail = CGRect(x: textX, y: detailY, width: available, height: detailHeight)
        var cursorY = detail.maxY
        if footer.height > 0 {
            let y = cursorY + HomeRowStyle.lineGap + 1
            func position(_ rect: CGRect) -> CGRect {
                rect == .zero ? .zero : rect.offsetBy(dx: textX, dy: y)
            }
            place = position(footer.place)
            hostname = position(footer.hostname)
            offline = position(footer.offline)
            pill = position(footer.pill)
            glyph = position(footer.glyph)
            if face.line == nil {
                time = position(footer.status)
            } else {
                status = position(footer.status)
            }
            cursorY = y + footer.height
        }
        let tagsY = cursorY + HomeRowStyle.lineGap + 2
        tags = tagFrames.map { $0.offsetBy(dx: textX, dy: tagsY) }
        if buttonSize.height > 0 {
            let contentEnd = tagsHeight > 0 ? tagsY + tagsHeight : cursorY
            button = CGRect(
                x: textX, y: contentEnd + HomeRowStyle.buttonGap, width: min(buttonSize.width, available), height: buttonSize.height
            )
        }
        accessory = CGRect(origin: CGPoint(x: accessoryX, y: (height - chevronSize.height) / 2), size: chevronSize)
    }

    static let pillVertical: CGFloat = 2

    @MainActor
    static func timeFont(_ face: HomeRowContent.Face, _ style: HomeRowStyle) -> UIFont {
        switch face.trailing {
        case .time(_, unread: true): style.timeBold
        case .time(_, unread: false), .status, .none: style.time
        }
    }

    @MainActor
    static func pill(_ pill: HomeRowContent.Pill, _ style: HomeRowStyle) -> UIImage {
        style.art.pill(pill.text, font: style.pill, color: pill.color, ink: pill.ink, horizontal: Tokens.Space.m, vertical: pillVertical, symbol: pill.symbol)
    }

    @MainActor
    static func tag(_ tag: String, _ style: HomeRowStyle) -> UIImage {
        style.art.pill(tag, font: style.tag, color: UIColor(RepositoryAvatar.tint(tag.lowercased())), ink: UIColor(Tokens.repoInk(for: tag.lowercased())), horizontal: Tokens.Space.m, vertical: 3)
    }
}

/// The worktree shares its line only with the PR. Below, keep the host
/// opposite the status, wrapping the status if the host would disappear.
@MainActor
private struct HomeRowFooter {
    var height: CGFloat
    var place = CGRect.zero
    var hostname = CGRect.zero
    var offline = CGRect.zero
    var pill = CGRect.zero
    var glyph = CGRect.zero
    var status = CGRect.zero

    init(_ face: HomeRowContent.Face, workspace: NSAttributedString, style: HomeRowStyle, width: CGFloat, terminalWidth: CGFloat) {
        let gap = HomeRowStyle.itemGap
        let caption = ceil(style.caption.lineHeight)
        let badge = face.pill.map { HomeRowLayout.pill($0, style).size } ?? .zero
        let roomForName = badge.width > 0 ? max(0, width - badge.width - gap) : width
        let stackBadge = face.place != nil && badge.width > 0 && roomForName < 4 * style.caption.pointSize
        let nameWidth = stackBadge ? width : roomForName
        let nameHeight = TextMeasure.height(workspace, width: nameWidth, lines: 0)
        height = stackBadge ? nameHeight + HomeRowStyle.lineGap + badge.height : max(nameHeight, badge.height)
        if badge.width > 0 {
            let y = stackBadge ? height - badge.height : round((height - badge.height) / 2)
            pill = CGRect(x: max(0, width - badge.width), y: y, width: min(width, badge.width), height: badge.height)
        }
        if nameHeight > 0 {
            let y = stackBadge ? 0 : round((height - nameHeight) / 2)
            place = CGRect(x: 0, y: y, width: nameWidth, height: nameHeight)
        }

        let name = face.hostname.map { TextMeasure.width($0, font: style.captionSemibold) } ?? 0
        let hostWidth = name + (face.offline ? style.offlineWidth + (name > 0 ? HomeRowStyle.glyphGap : 0) : 0)
        let lineWidth = face.line.map {
            style.glyphSide + HomeRowStyle.glyphGap + Self.wordsWidth($0, style.status)
        } ?? terminalWidth
        guard hostWidth > 0 || lineWidth > 0 else { return }
        if height > 0 { height += HomeRowStyle.lineGap }
        let lineHeight = face.line == nil ? ceil(HomeRowLayout.timeFont(face, style).lineHeight)
            : max(ceil(style.status.lineHeight), style.glyphSide)
        let room = lineWidth > 0 ? max(0, width - lineWidth - gap) : width
        let wrap = lineWidth > 0 && room < hostWidth
        let rowHeight = wrap || lineWidth == 0 ? caption : max(caption, lineHeight)
        if hostWidth > 0 {
            hostname = CGRect(x: 0, y: height + round((rowHeight - caption) / 2),
                              width: min(hostWidth, wrap ? width : room), height: caption)
            if face.offline { offline = style.reserveOfflineIcon(in: &hostname) }
        }
        height += rowHeight
        guard lineWidth > 0 else { return }
        if wrap { height += HomeRowStyle.lineGap + lineHeight }
        let y = height - lineHeight
        var x = max(0, width - lineWidth)
        if face.line != nil {
            let side = min(width, style.glyphSide)
            glyph = CGRect(x: x, y: y + round((lineHeight - side) / 2), width: side, height: side)
            x = min(width, glyph.maxX + HomeRowStyle.glyphGap)
        }
        status = CGRect(x: x, y: y, width: width - x, height: lineHeight)
    }

    /// Reserve changes of unit so a ticking clock never changes row height.
    private static func wordsWidth(_ line: ChatStatusLine, _ font: UIFont) -> CGFloat {
        let now = Date.now
        var width = TextMeasure.width(line.text(at: now), font: font)
        switch line.clock {
        case .none: break
        case let .running(start):
            // Allow for "59m 59s" even while the clock still reads "1s".
            let beforeHour = start.addingTimeInterval(60 * 60 - 1)
            width = max(width, TextMeasure.width(line.text(at: beforeHour), font: font))
        case let .ago(date):
            let beforeHour = date.addingTimeInterval(59 * 60)
            width = max(width, TextMeasure.width(line.text(at: beforeHour), font: font))
        }
        return width
    }
}
