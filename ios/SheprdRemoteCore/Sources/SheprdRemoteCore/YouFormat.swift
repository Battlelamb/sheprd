import Foundation

/// The Usage screen's You page numbers, written as the desktop writes them.
public enum YouFormat {
    private static let hour: Int64 = 3_600_000

    /// `42 min` under an hour, `3.4 h` under ten, `163 h` above.
    public static func duration(_ milliseconds: Int64) -> String {
        let ms = max(milliseconds, 0)
        if ms < hour { return "\(ms / 60_000) min" }
        let hours = Double(ms) / Double(hour)
        return hours < 10 ? String(format: "%.1f h", hours) : String(format: "%.0f h", hours)
    }

    /// A daily average as people say it: `25 min` under an hour, else
    /// `3.4 h`.
    public static func perDay(_ milliseconds: Int64) -> String {
        let minutes = max(milliseconds, 0) / 60_000
        if minutes < 60 { return "\(minutes) min" }
        return String(format: "%.1f h", Double(milliseconds) / Double(hour))
    }

    /// Agent hours per hour of yours, `2.4×`, or `Not enough yet`.
    public static func leverage(_ totals: YouTotals) -> String {
        guard let value = totals.leverage else { return "Not enough yet" }
        return String(format: "%.1f×", value)
    }

    /// `▲ 25% vs previous 365d`; nil with nothing before to compare with.
    public static func change(now: Int64, before: Int64, range: YouSummary.Range) -> String? {
        guard before > 0 else { return nil }
        let percent = Double(now - before) / Double(before) * 100
        let arrow = percent >= 0 ? "▲" : "▼"
        let magnitude = abs(percent).rounded()
        let text = magnitude >= 1000 ? UsageFormat.grouped(Int64(magnitude)) : String(Int(magnitude))
        return "\(arrow) \(text)% vs previous \(range.rawValue)"
    }

    /// `1,284`.
    public static func count(_ value: Int64) -> String { UsageFormat.grouped(value) }

    /// `640 m` under a kilometre, `3.2 km` above.
    public static func distance(meters: Double) -> String {
        guard meters.isFinite, meters > 0 else { return "0 m" }
        if meters < 1000 { return "\(Int(meters.rounded())) m" }
        return String(format: "%.1f km", meters / 1000)
    }

    /// A share of 0...1 with one decimal: `86.8%`.
    public static func precisePercent(_ share: Double) -> String {
        guard share.isFinite, share > 0 else { return "0%" }
        return String(format: "%.1f%%", share * 100)
    }

    /// `41 days`, or `One day`.
    public static func streak(_ days: Int64) -> String {
        days == 1 ? "One day" : "\(count(days)) days"
    }

    /// A command's action name in words: `NewWorktree` reads `New Worktree`,
    /// `OpenURL` reads `Open URL`. A namespace before `::` is dropped.
    public static func commandName(_ name: String) -> String {
        let bare = name.components(separatedBy: "::").last ?? name
        let letters = Array(bare)
        var words = ""
        for (index, letter) in letters.enumerated() {
            if index > 0, letter.isUppercase {
                let previous = letters[index - 1]
                let next = index + 1 < letters.count ? letters[index + 1] : nil
                let startsWord = previous.isLowercase || previous.isNumber
                    || (previous.isUppercase && next?.isLowercase == true)
                if startsWord { words.append(" ") }
            }
            words.append(letter)
        }
        return words
    }

    /// Where a prompt was sent from, as a person reads it; a device a newer
    /// Sheprd names shows as it came.
    public static func device(_ label: String) -> String {
        switch label {
        case "desktop": "Sheprd desktop"
        case "phone_app": "Sheprd on a phone"
        case "terminal": "Sheprd terminal"
        case "other": "Straight in the agent"
        default: label
        }
    }

    /// The text shared with the card: `My last 30 days with Sheprd: 2,876
    /// prompts, 2.4× leverage (387 agent hours to my 164), 1.9 h a day, a
    /// 30-day streak. https://sheprd.org`. The leverage clause is left out
    /// while leverage is unknown, the daily one under a minute a day, the
    /// streak's at a day or less. Mirrors `habits::share::text`.
    public static func shareText(_ summary: YouSummary) -> String {
        let totals = summary.totals
        let period = switch summary.range {
        case .week: "week"
        case .month: "last 30 days"
        case .quarter: "last 90 days"
        case .year: "year"
        }
        var clauses = ["\(count(totals.prompts)) prompts"]
        if let leverage = totals.leverage {
            clauses.append(String(format: "%.1f× leverage", leverage)
                + " (\(wholeHours(totals.agentMs)) agent hours to my \(wholeHours(totals.activeMs)))")
        }
        if summary.daily.days > 0, summary.daily.activeMs >= 60_000 {
            clauses.append("\(perDay(summary.daily.activeMs)) a day")
        }
        if summary.streak.current > 1 {
            clauses.append("a \(summary.streak.current)-day streak")
        }
        return "My \(period) with Sheprd: \(clauses.joined(separator: ", ")). https://sheprd.org"
    }

    /// Whole hours, at least one for any time at all.
    private static func wholeHours(_ milliseconds: Int64) -> Int64 {
        milliseconds > 0 ? max(milliseconds / hour, 1) : 0
    }

    /// The footnote under the In the app card.
    public static func appNote(_ app: YouApp) -> String {
        if let since = app.since, !since.isEmpty {
            return "Counted inside Sheprd since \(since), never which keys"
        }
        return "Sheprd on the computer starts counting clicks and keys when it runs; only counts, never which keys"
    }
}
