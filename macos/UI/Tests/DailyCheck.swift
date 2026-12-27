import SwiftUI

/// The pad has a fixed height, so text that is too long would be cut off.
/// Every day must have a card, and every claim needs a source.
@main private struct DailyCheck {
    @MainActor static func main() async {
        visibility()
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
            case .figure, .phrase, .personal: break
            }
        }
        precondition(box.contains(HelixPen(data: HelixDailyCard.envelope).path(in: box).boundingRect), "Bad envelope")
        await personalTip()

        // Rounds are random, complete, and never show one page twice in a row.
        var deck = HelixDailyDeck()
        var last: String?
        var rounds: [[String]] = []
        for _ in 0..<200 {
            var round: [String] = []
            for _ in cards {
                // A relaunch continues the saved round.
                deck = HelixDailyDeck(deck.rest)
                let id = deck.draw(after: last).id
                precondition(id != last, "A page came up twice in a row")
                last = id
                round.append(id)
            }
            precondition(Set(round).count == cards.count, "A page repeated before the round ended")
            rounds.append(round)
        }
        precondition(Set(rounds).count == rounds.count && Set(rounds.map { $0[0] }).count > 5, "The order is not random")
        deck = HelixDailyDeck(["a page an update removed"])
        _ = deck.draw()
        precondition(deck.rest.count == cards.count - 1, "A removed page broke the deck")

        let daily = HelixDaily.shared
        daily.shown = false
        let before = daily.card.id
        daily.open()
        daily.shown = true
        daily.open()
        precondition(daily.card.id == before, "The first chat skipped a page")
        daily.open()
        let turned = daily.card.id
        precondition(turned != before, "A new chat opened the same page")
        daily.keep()
        daily.open()
        precondition(daily.card.id == turned, "Settings turned the page")
        print("Passed \(cards.count) daily cards")
    }

    @MainActor private static func visibility() {
        precondition(HelixDaily.shared.shown, "UI fixtures must start with the card visible")
        let suite = "helix.daily.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        precondition(!HelixDaily.initialVisibility(in: defaults), "A new profile shows the card")
        defaults.set(["next"], forKey: "DailyCardDeck")
        precondition(!HelixDaily.initialVisibility(in: defaults), "The card appeared on relaunch")
        defaults.removeObject(forKey: "HideDailyCard")
        precondition(HelixDaily.initialVisibility(in: defaults), "An upgrade hid the existing deck")
        defaults.set(true, forKey: "HideDailyCard")
        precondition(!HelixDaily.initialVisibility(in: defaults), "An upgrade showed a hidden card")
        defaults.removeObject(forKey: "DailyCardDeck")
        defaults.set(false, forKey: "HideDailyCard")
        precondition(HelixDaily.initialVisibility(in: defaults), "An explicit opt-in was lost")
    }

    /// A tip never replaces a page that is being read, and one off switch clears it.
    @MainActor private static func personalTip() async {
        let daily = HelixDaily.shared
        let tip: HelixObject = ["title": "Title", "text": "Text", "chats": [["id": "a", "title": "Chat"]]]
        let ready: HelixObject = ["enabled": true, "tip": tip, "usage": ["requests": 1]]
        let first = daily.card.id
        var sent: [String] = []
        func service(_ get: HelixObject, _ today: HelixObject = [:], opening: Bool = false, ask: Bool = true) async {
            sent = []
            await daily.prepare(opening: opening, ask: ask) { command in
                sent.append(command)
                return command == "tip.get" ? get : today
            }
        }
        await service(["enabled": false, "tip": NSNull(), "usage": NSNull()])
        precondition(sent == ["tip.get"] && daily.tip == nil, "Asked for a tip while off")
        await service(["enabled": true, "tip": NSNull(), "usage": NSNull()], ready, ask: false)
        precondition(sent == ["tip.get"] && daily.tip == nil, "Asked for a tip in the background")

        await service(["enabled": true, "tip": NSNull(), "usage": NSNull()], ready)
        precondition(sent == ["tip.get", "tip.today"] && daily.tipWaiting && daily.card.id == first, "The tip replaced a page")
        await service(ready)
        precondition(daily.tipWaiting && daily.card.id == first, "Coming back to Helix replaced a page")
        daily.next()
        precondition(daily.card.isPersonal && !daily.tipWaiting, "The tip is not the next page")
        daily.next()
        precondition(daily.card.id != first && !daily.card.isPersonal, "A page was skipped or shown twice")
        for _ in 1..<HelixDailyCard.all.count {
            daily.next()
            precondition(!daily.card.isPersonal, "A read tip came back too early")
        }
        daily.next()
        precondition(daily.card.isPersonal, "A read tip did not come back after a round")
        daily.next()
        let second = daily.card.id

        await service(ready)
        precondition(sent == ["tip.get"] && daily.card.id == second, "A read tip came back on its own")
        await service(["enabled": true, "tip": NSNull(), "usage": ["requests": 1]])
        precondition(sent == ["tip.get"] && daily.tip == nil, "Asked twice in one day")

        await service(ready, opening: true)
        precondition(daily.card.isPersonal, "A tip that was ready is not on top")
        NotificationCenter.default.post(name: .helixDailyTip, object: nil)
        precondition(daily.card.id == second && daily.usage.isEmpty, "The tip stayed after the switch went off")

        // The chat that asked goes away, and the next one opens during the request.
        var release: CheckedContinuation<Void, Never>?
        var stored: HelixObject = ["enabled": true, "tip": NSNull(), "usage": NSNull()]
        let send: HelixDaily.Send = { command in
            if command == "tip.today" {
                await withCheckedContinuation { release = $0 }
                try Task.checkCancellation()
                stored = ready
            }
            return stored
        }
        func request() async -> Task<Void, Never> {
            let task = Task { await daily.prepare(opening: true, send) }
            while release == nil { await Task.yield() }
            return task
        }
        let old = await request()
        old.cancel()
        let new = Task { await daily.prepare(opening: true, send) }
        await Task.yield()
        release?.resume()
        release = nil
        await new.value
        precondition(daily.tipWaiting && daily.card.id == second, "The next chat lost the tip or it replaced a page")

        // The account changes while a tip is on its way.
        daily.use(account: "a")
        precondition(daily.tip == nil && daily.usage.isEmpty, "Another account sees the tip")
        stored = ["enabled": true, "tip": NSNull(), "usage": NSNull()]
        let late = await request()
        daily.use(account: "b")
        release?.resume()
        await late.value
        precondition(daily.tip == nil, "A late tip reached another account")
    }
}
