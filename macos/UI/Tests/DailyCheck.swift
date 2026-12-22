import SwiftUI

/// The pad has a fixed height, so text that is too long would be cut off.
/// Every day must have a card, and every claim needs a source.
@main private struct DailyCheck {
    static func main() {
        let cards = HelixDailyCard.all
        precondition(Set(cards.map(\.id)).count == cards.count, "Card IDs repeat")
        let box = CGRect(x: 0, y: 0, width: 100, height: 96)
        for card in cards {
            precondition(card.title.count <= 34, "\(card.id): long title")
            precondition(card.text.count <= 118, "\(card.id): long text (\(card.text.count))")
            precondition(card.isPhrase || card.source?.url.host != nil, "\(card.id): no source")
            switch card.page {
            case .sketch(let data), .line(let data):
                let path = HelixPen(data: data).path(in: box)
                precondition(!path.isEmpty && box.insetBy(dx: -1, dy: -1).contains(path.boundingRect), "\(card.id): bad sketch")
                // The reader stops at the first thing it can't parse, so compare the last point.
                let end = data.split(whereSeparator: { !"-.0123456789".contains($0) }).compactMap { Double($0) }.last
                precondition(path.currentPoint.map { abs($0.x - end!) < 0.01 || abs($0.y - end!) < 0.01 } == true, "\(card.id): unread sketch")
            case .figure, .phrase: break
            }
        }

        var calendar = Calendar(identifier: .gregorian)
        for zone in ["Europe/Paris", "Pacific/Kiritimati", "America/Los_Angeles"] {
            calendar.timeZone = TimeZone(identifier: zone)!
            // One year crosses both clock changes.
            let start = calendar.date(from: DateComponents(year: 2026, month: 12, day: 22))!
            let first = HelixDailyCard.index(on: start, calendar: calendar)
            for day in 0..<365 {
                let morning = calendar.date(byAdding: .day, value: day, to: start)!
                let night = calendar.date(bySettingHour: 23, minute: 59, second: 59, of: morning)!
                precondition(HelixDailyCard.index(on: morning, calendar: calendar) == (first + day) % cards.count, "\(zone): day skipped")
                precondition(HelixDailyCard.index(on: night, calendar: calendar) == (first + day) % cards.count, "\(zone): card changed before midnight")
            }
        }
        print("Passed \(cards.count) daily cards")
    }
}
