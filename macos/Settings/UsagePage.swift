import WebKit

@MainActor
final class UsagePage: NSObject, WKScriptMessageHandler {
    private static let world = WKContentWorld.world(name: "org.helix.desktop.usage")
    private weak var web: WKWebView?
    private let name = "helixUsage_" + UUID().uuidString
    private let observedAt: Date
    private let update: ([UsageSource.Window]) -> Void

    static func isUsage(_ url: URL?) -> Bool {
        guard let url, url.scheme?.lowercased() == "https", url.user == nil, url.password == nil,
              url.host?.lowercased() == "chatgpt.com", url.port == nil || url.port == 443 else { return false }
        let path = url.path.lowercased()
        let hash = url.fragment?.lowercased() ?? ""
        return (path == "/settings/usage" && hash.isEmpty)
            || ((path == "/" || path.isEmpty) && hash == "settings/usage")
    }

    init(_ web: WKWebView, observedAt: Date, update: @escaping ([UsageSource.Window]) -> Void) {
        self.observedAt = observedAt
        self.update = update
        super.init()
        guard Self.isUsage(web.url) else { return }
        self.web = web
        let controller = web.configuration.userContentController
        controller.add(self, contentWorld: Self.world, name: name)
        // Subscribe and read in one script, including in offscreen views where
        // requestAnimationFrame may not run. Only changed readings cross IPC.
        web.callAsyncJavaScript("""
            const read = () => { \(Self.visibleLimits) };
            let previous;
            function publish() {
                const limits = read();
                const value = JSON.stringify(limits);
                if (value === previous) return;
                previous = value;
                webkit.messageHandlers[name]?.postMessage(limits);
            }
            const observer = new MutationObserver(publish);
            globalThis[name] = observer;
            observer.observe(document, {childList:true, subtree:true, characterData:true, attributes:true});
            publish();
            """, arguments: ["name": name], in: nil, in: Self.world, completionHandler: nil)
    }

    func cancel() {
        guard let web else { return }
        self.web = nil
        web.configuration.userContentController.removeScriptMessageHandler(forName: name, contentWorld: Self.world)
        web.callAsyncJavaScript("globalThis[name]?.disconnect(); delete globalThis[name];",
                                arguments: ["name": name], in: nil, in: Self.world, completionHandler: nil)
    }

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard let web, message.webView === web, message.frameInfo.isMainFrame, Self.isUsage(web.url),
              let rows = message.body as? [[String: Any]] else { return }
        update(windows(rows))
    }

    private func windows(_ rows: [[String: Any]]) -> [UsageSource.Window] {
        return rows.compactMap { row in
            guard let name = row["period"] as? String, let period = UsageSource.Period(rawValue: name),
                  let remaining = row["remaining"] as? Double, (0...100).contains(remaining) else { return nil }
            let reset = (row["reset"] as? String).flatMap {
                UsageReset.parse($0, at: observedAt, period: period)
            }
            if let reset, reset <= observedAt { return nil }
            let minutes: Int? = switch period {
            case .fiveHours: 300
            case .weekly: 10080
            default: nil
            }
            return UsageSource.Window(period: period, used: 100 - remaining, remaining: remaining,
                resetsAt: reset, observedAt: observedAt, windowMinutes: minutes)
        }
    }

    // Only rendered labels in the Usage panel qualify. The result has a fixed
    // vocabulary and contains no page HTML, identity, form or account data.
    private static let visibleLimits = #"""
    const path = location.pathname.toLowerCase().replace(/\/$/, "");
    if (location.origin !== "https://chatgpt.com" ||
        !((path === "/settings/usage" && !location.hash) ||
          (!path && location.hash.toLowerCase() === "#settings/usage"))) return [];
    // A background web view has a layout but no visible window. Read rendered
    // labels, including those below the fold, without scrolling or clicking.
    const excluded = "form,input,textarea,nav,aside,[contenteditable],[data-message-author-role]," +
        "[data-message-id],article,script,style,noscript,[hidden],[aria-hidden=true]";
    function rendered(el) {
        return el && !el.closest(excluded) && el.checkVisibility({checkOpacity:true, checkVisibilityCSS:true});
    }
    // Settings can overlay a conversation. Prefer its dialog to the page
    // behind it and ignore unrelated credit, billing and activity cards.
    const panels = selector => [...document.querySelectorAll(selector)].filter(rendered);
    const dialogs = panels('[role=dialog],dialog');
    const roots = dialogs.length ? dialogs : panels('main,[role=main],[role=tabpanel]');
    const root = roots.find(el => roots.every(other => el.contains(other)));
    if (!root || root.querySelector('[data-message-id],input[type=password],textarea')) return [];
    const periods = [
        ['fiveHours', /^(?:(?:current|rolling|last) )?(?:(?:5|five)[ -]?(?:hours?|h)\b)|^(?:(?:лимит|ограничение) (?:за |на )?)?5[ -]?(?:час|ч(?:$|\s))/i],
        ['weekly', /^(?:weekly\b|7[ -]days?\b|(?:(?:лимит|ограничение) (?:за |на )?)?(?:недел|еженедел|7[ -]дн))/i],
        ['monthly', /^(?:monthly\b|(?:(?:лимит|ограничение) (?:за |на )?)?(?:месяц|месяч|ежемесяч))/i]
    ];
    const normal = text => text.replace(/[‐‑‒–—]/g,"-").replace(/\s+/g," ").trim();
    const direction = "(remaining|left|used|consumed|осталось|доступно|использовано|израсходовано)";
    const value = "([0-9]{1,3}(?:[.,][0-9]{1,2})?)\\s*%";
    const after = new RegExp("(?:^|[^0-9.,-])"+value+"\\s*"+direction+"(?=$|[\\s.,)])", "i");
    const before = new RegExp("(?:^|\\s)"+direction+"\\s*:?\\s*"+value, "i");
    const reset = /(?:resets?|сброс(?:ится)?|обновление|обновится)\s*:?\s*(.{1,60})$/i;
    function safeStamp(line) {
        const value = line.replace(after," ").replace(before," ").trim().match(reset)?.[1];
        if (!value || !/\d/.test(value) || /[^0-9a-zа-яё\s,.·:+/-]/i.test(value)) return null;
        const words = value.match(/\d+|[a-zа-яё]+/gi);
        const word = /^(?:\d{1,4}|am|pm|at|on|in|tomorrow|today|seconds?|minutes?|hours?|days?|secs?|mins?|hrs?|[dhms]|and|utc|gmt|mon(?:day)?|tue(?:sday)?|wed(?:nesday)?|thu(?:rsday)?|fri(?:day)?|sat(?:urday)?|sun(?:day)?|jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|jun(?:e)?|jul(?:y)?|aug(?:ust)?|sep(?:tember)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?|через|в|и|завтра|сегодня|день|дн(?:я|ей)?|мин(?:ут[ауы]?)?|ч(?:ас(?:а|ов)?)?|сек(?:унд[ауы]?)?|[дмсг]|пн|вт|ср|чт|пт|сб|вс|янв(?:аря)?|фев(?:раля)?|мар(?:та)?|апр(?:еля)?|мая|июн(?:я)?|июл(?:я)?|авг(?:уста)?|сен(?:тября)?|окт(?:ября)?|ноя(?:бря)?|дек(?:абря)?)$/i;
        return words && words.every(t => word.test(t)) ? value.replace(/[·\s]+$/,"") : null;
    }
    const rows = new Map();
    const walk = document.createTreeWalker(root,NodeFilter.SHOW_TEXT);
    const texts = [];
    for (let node; node=walk.nextNode();) {
        const el = node.parentElement;
        if (!rendered(el)) continue;
        const text = normal(node.data);
        if (text) texts.push({el,text});
    }
    for (const {el,text} of texts) {
        const period = periods.find(([,pattern]) => pattern.test(text));
        if (!period) continue;
        const key = period[0];
        let row = null;
        for (let card=el; card && root.contains(card); card=card.parentElement) {
            const chunks = texts.filter(t => card.contains(t.el)).map(t => t.text);
            const line = chunks.join(" ");
            if (chunks.filter(t => periods.some(([,p]) => p.test(t))).length > 1 ||
                (line.match(/%/g)||[]).length > 1) break;
            if (/\b(?:credits?|apps?|billing|tokens?|budget|api)\b|кредит|приложени|бюджет/i.test(line)) break;
            const a = line.match(after), b = line.match(before);
            if (!a && !b) continue;
            const label = a ? a[2] : b[1];
            const number = Number((a ? a[1] : b[2]).replace(",","."));
            if (number > 100 || (a && b && a[2].toLowerCase() !== b[1].toLowerCase())) break;
            const remaining = /^(used|consumed|использовано|израсходовано)$/i.test(label) ? 100-number : number;
            const time = safeStamp(line);
            row = {period:key,remaining,reset:time};
            if (time) break;
        }
        if (row) rows.set(key,rows.has(key)?null:row);
    }
    return periods.map(([key]) => rows.get(key)).filter(Boolean);
    """#
}

private enum UsageReset {
    static func parse(_ raw: String, at start: Date, period: UsageSource.Period) -> Date? {
        let text = raw.lowercased().replacing(#/[\s,·]+/#, with: " ").trimmingCharacters(in: .whitespaces)
        guard !text.isEmpty, text.count <= 60 else { return nil }
        let horizon: TimeInterval = switch period {
        case .fiveHours: 5 * 3600 + 60
        case .weekly: 8 * 86400
        case .monthly: 32 * 86400
        case .primary, .secondary: 0
        }
        if let duration = duration(text) {
            return duration <= horizon ? start.addingTimeInterval(duration) : nil
        }

        // A time without a date denotes the next occurrence. Never turn a
        // stale clock into a multi-day estimate outside this period.
        guard let clock = text.wholeMatch(of: #/(?:(.+?) )?([0-9]{1,2}):([0-5][0-9])(?: *([ap]m))?(?: *(utc|gmt)(?:([+-])([0-9]{1,2})(?::?([0-5][0-9]))?)?)?/#),
              var hour = Int(clock.2), let minute = Int(clock.3), hour < 24 else { return nil }
        if let meridiem = clock.4 {
            guard (1...12).contains(hour) else { return nil }
            hour = hour % 12 + (meridiem == "pm" ? 12 : 0)
        }
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = .current
        if clock.5 != nil {
            let hours = Int(clock.7 ?? "0") ?? 0
            let minutes = Int(clock.8 ?? "0") ?? 0
            let offset = (hours * 3600 + minutes * 60) * (clock.6 == "-" ? -1 : 1)
            guard abs(offset) <= 14 * 3600, let explicit = TimeZone(secondsFromGMT: offset) else { return nil }
            calendar.timeZone = explicit
        }
        let words = (clock.1 ?? "").split(separator: " ").map { $0.trimmingCharacters(in: CharacterSet(charactersIn: ".")) }
            .filter { !["on", "at", "в", "г"].contains($0) }
        let day = calendar.startOfDay(for: start)
        let target: Date?
        if words.isEmpty || words == ["today"] || words == ["сегодня"] || words == ["tomorrow"] || words == ["завтра"] {
            let tomorrow = words == ["tomorrow"] || words == ["завтра"]
            let current = 60 * calendar.component(.hour, from: start) + calendar.component(.minute, from: start)
            let next = tomorrow || (words.isEmpty && hour * 60 + minute < current)
            guard let date = calendar.date(byAdding: .day, value: next ? 1 : 0, to: day) else { return nil }
            target = time(hour, minute, on: date, calendar: calendar)
        } else {
            target = dated(words, hour: hour, minute: minute, start: start, calendar: calendar)
        }
        guard let target, target.timeIntervalSince(start) <= horizon else { return nil }
        return target
    }

    private static func duration(_ text: String) -> TimeInterval? {
        var rest = text.replacing(#/^(?:in|через) /#, with: "")[...]
        var total = 0
        var previous = Int.max
        while !rest.isEmpty {
            guard let part = rest.prefixMatch(of: #/([0-9]{1,4}) *(days?|d|hours?|hrs?|h|minutes?|mins?|m|seconds?|secs?|s|день|дня|дней|дн|д|часов|часа?|ч|минут[ауы]?|мин|м|секунд[ауы]?|сек|с)/#),
                  let number = Int(part.1) else { return nil }
            let multiplier = switch part.2.first {
            case "d", "д": 86400
            case "h", "ч": 3600
            case "m", "м": 60
            default: 1
            }
            guard multiplier < previous else { return nil }
            previous = multiplier
            total += multiplier * number
            rest = rest[part.range.upperBound...].drop(while: \.isWhitespace)
            if let join = rest.prefixMatch(of: #/(?:and|и) /#) { rest = rest[join.range.upperBound...] }
        }
        return TimeInterval(total)
    }

    private static func time(_ hour: Int, _ minute: Int, on day: Date, calendar: Calendar) -> Date? {
        guard let date = calendar.date(bySettingHour: hour, minute: minute, second: 0, of: day, matchingPolicy: .strict),
              calendar.isDate(day, inSameDayAs: date) else { return nil }
        return date
    }

    private static func dated(_ fields: [String], hour: Int, minute: Int, start: Date, calendar: Calendar) -> Date? {
        let weekdays = ["sun", "mon", "tue", "wed", "thu", "fri", "sat", "вс", "пн", "вт", "ср", "чт", "пт", "сб"]
        let months = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
                      "янв", "фев", "мар", "апр", "мая", "июн", "июл", "авг", "сен", "окт", "ноя", "дек"]
        var words = fields
        let weekday = weekdays.firstIndex(of: String(words[0].prefix(3))).map { $0 % 7 + 1 }
        if let weekday {
            words.removeFirst()
            if words.isEmpty {
                return calendar.nextDate(after: start, matching: DateComponents(hour: hour, minute: minute, weekday: weekday),
                                         matchingPolicy: .strict)
            }
        }
        if words.count == 1, let iso = words[0].wholeMatch(of: #/([0-9]{4})-([0-9]{2})-([0-9]{2})/#),
           let year = Int(iso.1), let month = Int(iso.2), let day = Int(iso.3) {
            let date = DateComponents(year: year, month: month, day: day, hour: hour, minute: minute, weekday: weekday)
            guard let value = calendar.date(from: date), calendar.date(value, matchesComponents: date) else { return nil }
            return value
        }
        guard words.count == 2 || words.count == 3 else { return nil }
        if Int(words[0]) != nil { words.swapAt(0, 1) }
        guard let month = months.firstIndex(of: String(words[0].prefix(3))).map({ $0 % 12 + 1 }),
              let day = Int(words[1]), (1...31).contains(day) else { return nil }
        let year = calendar.component(.year, from: start)
        let years = words.count == 3 ? [Int(words[2]) ?? 0] : [year, year + 1]
        for y in years where (2000...9999).contains(y) {
            let components = DateComponents(year: y, month: month, day: day, hour: hour, minute: minute)
            if let date = calendar.date(from: components), calendar.date(date, matchesComponents: components),
               weekday == nil || weekday == calendar.component(.weekday, from: date),
               years.count == 1 || date >= start || calendar.isDate(date, inSameDayAs: start) { return date }
        }
        return nil
    }
}
