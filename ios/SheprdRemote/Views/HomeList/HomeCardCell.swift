import SheprdRemoteCore
import SwiftUI
import UIKit

/// Lightweight capsule button backed by a pre-rendered stretchable bitmap:
/// zero `UIVisualEffectView` / `CABackdropLayer` subviews so cell reuse
/// (`prepareForReuse`) never walks deep glass hierarchies.
final class CardPillButton: UIButton {
    private var lastTitle: String?
    private var lastProminent: Bool?
    private var lastCompact: Bool?
    private var lastStyleID: ObjectIdentifier?

    override var isHighlighted: Bool {
        didSet { alpha = isHighlighted ? 0.65 : (isEnabled ? 1 : 0.45) }
    }

    override var isEnabled: Bool {
        didSet { alpha = isEnabled ? (isHighlighted ? 0.65 : 1) : 0.45 }
    }

    /// At least `Tokens.Size.tapTargetIOS` to tap, around a shorter capsule.
    override func point(inside point: CGPoint, with event: UIEvent?) -> Bool {
        let target = Tokens.Size.tapTargetIOS
        return bounds.insetBy(dx: min((bounds.width - target) / 2, 0), dy: min((bounds.height - target) / 2, 0)).contains(point)
    }

    func configure(title: String, prominent: Bool, compact: Bool, style: HomeRowStyle) {
        let styleID = ObjectIdentifier(style)
        guard title != lastTitle || prominent != lastProminent || compact != lastCompact || styleID != lastStyleID else {
            return
        }
        lastTitle = title
        lastProminent = prominent
        lastCompact = compact
        lastStyleID = styleID
        setBackgroundImage(style.art.cardButton(prominent: prominent), for: .normal)
        setTitle(title, for: .normal)
        setTitleColor(prominent ? .white : .label, for: .normal)
        titleLabel?.font = style.cardTitle
        titleLabel?.textAlignment = .center
        titleLabel?.numberOfLines = compact ? 1 : 0
        titleLabel?.lineBreakMode = compact ? .byTruncatingTail : .byWordWrapping
    }
}

/// A chat's question with its options as buttons, answered in place, as
/// `AnswerCard` shows it, in UIKit so a list of them scrolls as fast as
/// plain rows. Its title and question open the chat.
final class HomeCardCell: UITableViewCell {
    static let reuseID = "HomeCard"

    private let back = UIImageView()
    private let rail = makeStaticLayer()
    private let title = UILabel()
    private let status = UILabel()
    private let subtitle = UILabel()
    private let offline = UIImageView()
    private let question = UILabel()
    private let opener = UIControl()
    private let problem = UILabel()
    let labels = HomeLabelButtons()
    private var buttons: [CardPillButton] = []
    private var options: [PermissionOption] = []
    private var layout: HomeCardLayout?

    var open: () -> Void = {}
    /// Says the width it was laid out at (`HomeRowCell.reportsGeometry`).
    var reportsGeometry: ((RowGeometry) -> Void)?
    var answer: (PermissionOption) -> Void = { _ in }

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        backgroundConfiguration = .clear()
        selectionStyle = .none
        back.isUserInteractionEnabled = false
        rail.cornerRadius = HomeRowStyle.railWidth / 2
        title.textColor = .label
        status.text = Home.AgentStatus.blocked.label
        status.textAlignment = .right
        subtitle.textColor = .secondaryLabel
        offline.contentMode = .scaleAspectFit
        question.numberOfLines = 0
        question.textColor = .label
        problem.numberOfLines = 0
        problem.textColor = .systemRed
        opener.addTarget(self, action: #selector(opened), for: .touchUpInside)
        opener.isAccessibilityElement = true
        opener.accessibilityTraits = .button
        opener.accessibilityHint = String(localized: "Opens the chat")
        contentView.addSubview(back)
        contentView.layer.addSublayer(rail)
        for view in [title, status, subtitle, offline, question, problem, opener] {
            contentView.addSubview(view)
        }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    /// Shows `item`'s `asked` question laid out by `layout`, its buttons off
    /// while an answer is on its way.
    func show(_ item: ChatItem, asked: Permission, layout: HomeCardLayout, state: HomeCardState, style: HomeRowStyle) {
        self.layout = layout
        let traits = traitCollection
        let scale = traits.displayScale
        back.image = style.art.card()
        rail.contentsScale = scale
        rail.backgroundColor = UIColor(Home.AgentStatus.blocked.color).resolvedColor(with: traits).cgColor
        title.font = style.cardTitle
        title.text = item.chat.title
        status.font = style.captionSemibold
        status.textColor = UIColor(Home.AgentStatus.blocked.ink)
        subtitle.attributedText = HomeCardLayout.subtitleText(item, style: style)
        question.font = style.title
        question.text = asked.title
        problem.font = style.footnote
        problem.text = state.problem
        problem.isHidden = state.problem == nil
        offline.image = layout.offline.isEmpty ? nil : style.offlineImage
        var place = HomeCardLayout.subtitle(item)
        if !layout.offline.isEmpty { place += ", " + String(localized: "Offline") }
        opener.accessibilityLabel = [item.chat.title, place, asked.title].joined(separator: ", ")

        labels.show(HomeCardLayout.tags(item), in: contentView, style: style)

        options = asked.options
        let compact = HomeCardLayout.compact(asked)
        while buttons.count < options.count {
            let button = CardPillButton(type: .custom)
            button.tag = buttons.count
            button.addTarget(self, action: #selector(tapped(_:)), for: .touchUpInside)
            contentView.addSubview(button)
            buttons.append(button)
        }
        for (index, button) in buttons.enumerated() {
            button.isHidden = index >= options.count
            guard index < options.count else { continue }
            let option = options[index]
            let prominent = compact && option.kind == .allowOnce
            button.configure(title: option.name, prominent: prominent, compact: compact, style: style)
            button.isEnabled = !state.sending
        }
        setNeedsLayout()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        reportsGeometry?(RowGeometry(cell: self))
        guard let layout else { return }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        back.frame = layout.card
        rail.frame = layout.rail
        title.frame = layout.title
        status.frame = layout.status
        subtitle.frame = layout.subtitle
        offline.frame = layout.offline
        question.frame = layout.question
        opener.frame = layout.opener
        problem.frame = layout.problem
        labels.place(layout.tags)
        for (button, frame) in zip(buttons, layout.buttons) { button.frame = frame }
        CATransaction.commit()
    }

    @objc private func opened() { open() }

    @objc private func tapped(_ button: UIButton) {
        guard options.indices.contains(button.tag) else { return }
        answer(options[button.tag])
    }
}

/// A card's answer on its way, or why it was not sent; kept by the list,
/// as a card's cell goes to another row once scrolled away.
struct HomeCardState: Equatable {
    var sending = false
    var problem: String?
}

/// Where a question card's parts sit, in its row.
struct HomeCardLayout {
    var height: CGFloat = 0
    var card = CGRect.zero
    var rail = CGRect.zero
    var title = CGRect.zero
    var status = CGRect.zero
    var subtitle = CGRect.zero
    var offline = CGRect.zero
    var tags: [CGRect] = []
    var question = CGRect.zero
    /// What a tap opens the chat from: the title down to the question.
    var opener = CGRect.zero
    var buttons: [CGRect] = []
    var problem = CGRect.zero

    /// Inside the card's edge (wider on the leading side for the status rail).
    private static let padding: CGFloat = 14
    private static let leadingPadding: CGFloat = 18
    /// Between the card's parts.
    private static let spacing: CGFloat = 10
    /// Between buttons on one line.
    private static let buttonGap: CGFloat = 8
    /// Above and below the card, in its row.
    private static let outside: CGFloat = 4

    @MainActor
    init(_ item: ChatItem, asked: Permission, style: HomeRowStyle, width: CGFloat, problem: String?, offline: Bool) {
        let pad = Self.padding
        let lead = Self.leadingPadding
        let inner = max(width - lead - pad, 0)
        var y = Self.outside + pad

        let titleHeight = ceil(style.cardTitle.lineHeight)
        let statusHeight = ceil(style.captionSemibold.lineHeight)
        let statusWidth = min(TextMeasure.width(Home.AgentStatus.blocked.label, font: style.captionSemibold), inner)
        let subtitleHeight = ceil(style.caption.lineHeight)
        let titleWidth = max(inner - statusWidth - 8, 0)
        title = CGRect(x: lead, y: y, width: titleWidth, height: titleHeight)
        let statusY = round(y + style.cardTitle.ascender - style.captionSemibold.ascender)
        status = CGRect(x: lead + inner - statusWidth, y: statusY, width: statusWidth, height: statusHeight)
        subtitle = CGRect(x: lead, y: title.maxY + 2, width: inner, height: subtitleHeight)
        if offline {
            let textWidth = TextMeasure.width(Self.subtitle(item), font: style.caption)
            subtitle.size.width = min(inner, textWidth + HomeRowStyle.glyphGap + style.offlineWidth)
            self.offline = style.reserveOfflineIcon(in: &subtitle)
        }
        y = subtitle.maxY + Self.spacing

        var origin = CGPoint.zero
        var lineHeight: CGFloat = 0
        for tag in Self.tags(item) {
            var size = HomeRowLayout.tag(tag, style).size
            size.width = min(size.width, inner)
            if origin.x > 0, origin.x + size.width > inner {
                origin = CGPoint(x: 0, y: origin.y + lineHeight + HomeRowStyle.tagGap)
                lineHeight = 0
            }
            tags.append(CGRect(origin: CGPoint(x: lead + origin.x, y: y + origin.y), size: size))
            origin.x += size.width + HomeRowStyle.tagGap
            lineHeight = max(lineHeight, size.height)
        }
        if !tags.isEmpty { y += origin.y + lineHeight + Self.spacing }

        let text = NSAttributedString(string: asked.title, attributes: [.font: style.title])
        let questionHeight = TextMeasure.height(text, width: inner, lines: 0)
        question = CGRect(x: lead, y: y, width: inner, height: questionHeight)
        opener = CGRect(x: 0, y: Self.outside, width: width, height: question.maxY - Self.outside)
        y += questionHeight + Self.spacing

        let options = asked.options
        if Self.compact(asked) {
            let sizes = options.map { style.buttonSize($0.name, prominent: $0.kind == .allowOnce, width: .greatestFiniteMagnitude) }
            let gaps = Self.buttonGap * CGFloat(max(options.count - 1, 0))
            let natural = sizes.reduce(0) { $0 + $1.width } + gaps
            let even = options.isEmpty ? 0 : (inner - gaps) / CGFloat(options.count)
            let height = sizes.map(\.height).max() ?? 0
            var x = lead
            for size in sizes {
                let width = natural > inner ? even : size.width
                buttons.append(CGRect(x: x, y: y, width: width, height: height))
                x += width + Self.buttonGap
            }
            y += height
        } else {
            for (index, option) in options.enumerated() {
                if index > 0 { y += Self.spacing }
                let size = style.buttonSize(option.name, prominent: false, width: inner)
                buttons.append(CGRect(x: lead, y: y, width: inner, height: size.height))
                y += size.height
            }
        }

        if let problem {
            y += Self.spacing
            let said = NSAttributedString(string: problem, attributes: [.font: style.footnote])
            let problemHeight = TextMeasure.height(said, width: inner, lines: 0)
            self.problem = CGRect(x: lead, y: y, width: inner, height: problemHeight)
            y += problemHeight
        }
        y += pad
        card = CGRect(x: 0, y: Self.outside, width: width, height: y - Self.outside)
        rail = CGRect(x: 6, y: card.minY + 14, width: HomeRowStyle.railWidth, height: max(card.height - 28, 16))
        height = ceil(y + Self.outside)
    }

    /// Permissions fit on one line; a question's answers get a line each.
    static func compact(_ asked: Permission?) -> Bool {
        guard let asked else { return true }
        return asked.options.allSatisfy { $0.kind != .other } && asked.options.count <= 4
    }

    static func subtitle(_ item: ChatItem) -> String { "\(item.workspace.label) · \(item.computer.name)" }

    @MainActor
    static func subtitleText(_ item: ChatItem, style: HomeRowStyle) -> NSAttributedString {
        let base: [NSAttributedString.Key: Any] = [.font: style.caption, .foregroundColor: UIColor.secondaryLabel]
        let out = NSMutableAttributedString()
        var wsAttrs = base
        if item.workspace.merged { wsAttrs[.foregroundColor] = UIColor(Home.PullRequest.Tone.merged.ink) }
        out.append(NSAttributedString(string: item.workspace.label, attributes: wsAttrs))
        out.append(NSAttributedString(string: " · \(item.computer.name)", attributes: base))
        return out
    }

    static func tags(_ item: ChatItem) -> [String] { item.workspace.rowLabels(agent: item.chat.labels) }
}

extension HomeRowStyle {
    /// A card's button's size for `title`, in at most `width`, computed
    /// purely from font metrics (no UIButton / glass configuration overhead).
    func buttonSize(_ title: String, prominent: Bool, width: CGFloat) -> CGSize {
        let key = "\(width)/\(title)"
        if let size = buttonSizes[key] { return size }
        let hPad: CGFloat = 14
        let vPad: CGFloat = 9
        let minH: CGFloat = 36
        let compact = width == .greatestFiniteMagnitude
        let size: CGSize
        if compact {
            let textW = TextMeasure.width(title, font: cardTitle)
            size = CGSize(width: ceil(textW + hPad * 2), height: max(minH, ceil(cardTitle.lineHeight + vPad * 2)))
        } else {
            let innerW = max(width - hPad * 2, 20)
            let attr = NSAttributedString(string: title, attributes: [.font: cardTitle])
            let textH = TextMeasure.height(attr, width: innerW, lines: 0)
            size = CGSize(width: ceil(width), height: max(minH, ceil(textH + vPad * 2)))
        }
        buttonSizes[key] = size
        return size
    }
}

extension HomeRowContent {
    /// The card's layout at `width`, with `problem` under its buttons,
    /// kept as long as both and the style hold.
    func cardLayout(_ style: HomeRowStyle, width: CGFloat, problem: String?) -> HomeCardLayout? {
        guard let card, let asked = card.question else { return nil }
        return cachedCard(style, width: width, problem: problem) {
            HomeCardLayout(card, asked: asked, style: style, width: width, problem: problem, offline: face.offline)
        }
    }
}
