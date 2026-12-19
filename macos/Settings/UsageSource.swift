import CryptoKit
import Foundation
import WebKit

struct UsageLimit: Decodable, Equatable, Identifiable {
    enum Period: String, Decodable {
        case fiveHours, weekly, monthly
        var label: String {
            switch self {
            case .fiveHours: "5-hour limit"
            case .weekly: "Weekly limit"
            case .monthly: "Monthly limit"
            }
        }
    }

    let period: Period
    let remaining: Double
    let reset: String?
    var id: Period { period }
    var percent: String { (remaining / 100).formatted(.percent.precision(.fractionLength(0...2))) }
}

struct WebAllowance {
    let account: String
    let limits: [UsageLimit]
    let observed: Date
    let validUntil: Date

    init(account: String, limits: [UsageLimit], observed: Date) {
        self.account = account
        self.limits = limits
        self.observed = observed
        var lifetime: TimeInterval = 300
        for limit in limits {
            guard let reset = limit.reset?.lowercased() else { continue }
            let duration = reset.drop(while: { !$0.isNumber })
            let digits = duration.prefix(while: \.isNumber)
            let units = duration.dropFirst(digits.count).drop(while: \.isWhitespace)
            guard let number = Double(digits) else { continue }
            if units == "s" || units.hasPrefix("sec") || units.hasPrefix("сек") { lifetime = min(lifetime, number) }
            if units == "m" || units.hasPrefix("min") || units.hasPrefix("мин") || units == "м" {
                lifetime = min(lifetime, number * 60)
            }
        }
        validUntil = observed.addingTimeInterval(lifetime)
    }

    func current(for account: String?, now: Date) -> Bool {
        account == self.account && now >= observed && now < validUntil
    }
}

// Network refreshes are independent of usage extraction and of model requests.
// Keep the gate across window closures so reopening cannot skip a Retry-After.
struct UsageRefreshGate {
    private(set) var earliest = Date.distantPast
    private(set) var failures = 0

    mutating func begin(now: Date) -> Bool {
        guard now >= earliest else { return false }
        earliest = now.addingTimeInterval(5)
        return true
    }

    mutating func success() { failures = 0 }

    mutating func failed(now: Date, retryAfter: String? = nil) {
        failures = min(6, failures + 1)
        var seconds = Double(15 << failures)
        if let value = retryAfter?.trimmingCharacters(in: .whitespacesAndNewlines) {
            if let delay = UInt64(value) {
                seconds = max(seconds, Double(delay))
            } else {
                let formatter = DateFormatter()
                formatter.locale = Locale(identifier: "en_US_POSIX")
                formatter.timeZone = TimeZone(secondsFromGMT: 0)
                formatter.dateFormat = "EEE, dd MMM yyyy HH:mm:ss z"
                if let date = formatter.date(from: value) {
                    seconds = max(seconds, date.timeIntervalSince(now))
                }
            }
        }
        earliest = max(earliest, now.addingTimeInterval(seconds))
    }
}

enum UsageSource {
    static let page = URL(string: "https://chatgpt.com/settings/usage")!

    // WebKit partitions use opaque IDs, separate from Helix Browser and from
    // every other ChatGPT registration, even for two workspaces at one email.
    static func storeID(for account: String) -> UUID {
        let digest = SHA256.hash(data: Data(("helix.usage.v1/" + account).utf8))
        var bytes = Array(digest.prefix(16))
        bytes[6] = bytes[6] & 15 | 0x80
        bytes[8] = bytes[8] & 63 | 0x80
        return bytes.withUnsafeBytes { UUID(uuid: $0.loadUnaligned(as: uuid_t.self)) }
    }

    enum Route { case usage, signIn, blocked }
    static func route(_ url: URL?) -> Route {
        guard let url, url.scheme?.lowercased() == "https", url.user == nil,
              url.password == nil, url.port == nil || url.port == 443 else { return .blocked }
        switch url.host?.lowercased() {
        case "auth.openai.com": return .signIn
        case "chatgpt.com":
            let path = url.path.lowercased()
            let hash = url.fragment?.lowercased() ?? ""
            if (path == "/settings/usage" && hash.isEmpty)
                || ((path == "/" || path.isEmpty) && hash == "settings/usage") { return .usage }
            if path.hasPrefix("/auth/") || path.hasPrefix("/api/auth/") || path == "/"
                || path.isEmpty || path == "/login" { return .signIn }
            return .blocked
        default: return .blocked
        }
    }

    @MainActor
    static func read(_ web: WKWebView) async throws -> [UsageLimit] {
        guard route(web.url) == .usage else { return [] }
        let raw = try await web.callAsyncJavaScript(
            visibleLimits, arguments: [:], in: nil,
            contentWorld: WKContentWorld.world(name: "org.helix.desktop.usage")
        )
        guard route(web.url) == .usage else { return [] }
        return try decode(raw)
    }

    static func decode(_ result: Any?) throws -> [UsageLimit] {
        guard let items = result as? [[String: Any]], items.count <= 3 else { return [] }
        let data = try JSONSerialization.data(withJSONObject: items)
        guard data.count < 1024 else { return [] }
        let limits = try JSONDecoder().decode([UsageLimit].self, from: data)
        guard Set(limits.map(\.period)).count == limits.count,
              limits.allSatisfy({ (0...100).contains($0.remaining) && ($0.reset?.count ?? 0) <= 60 }) else { return [] }
        return limits
    }

    // Only visible text in the Usage panel is eligible. The result has a fixed
    // vocabulary and contains no page HTML, identity, form or account data.
    static let visibleLimits = #"""
    const path = location.pathname.toLowerCase().replace(/\/$/, "");
    if (location.origin !== "https://chatgpt.com" || document.visibilityState !== "visible" ||
        !((path === "/settings/usage" && !location.hash) ||
          (!path && location.hash.toLowerCase() === "#settings/usage"))) return [];
    const excluded = "form,input,textarea,nav,aside,[contenteditable],[data-message-author-role],[data-message-id],article,script,style,noscript,[hidden],[aria-hidden=true]";
    function visible(el) {
        if (!el || el.closest(excluded) || !el.checkVisibility({checkOpacity:true,checkVisibilityCSS:true})) return false;
        const r = el.getBoundingClientRect();
        const x = Math.max(0, r.left) + (Math.min(innerWidth,r.right) - Math.max(0,r.left)) / 2;
        const y = Math.max(0, r.top) + (Math.min(innerHeight,r.bottom) - Math.max(0,r.top)) / 2;
        return r.width > 0 && r.height > 0 && r.right > 0 && r.bottom > 0 && r.left < innerWidth && r.top < innerHeight &&
            el.contains(document.elementFromPoint(x, y));
    }
    const panelSelector = '[role=tabpanel], [role=dialog], dialog, main, [role=main]';
    const panels = [...document.querySelectorAll(panelSelector)].filter(visible);
    const topic = /^((?:(?:your|chatgpt|plan) )?usage(?: & billing| and billing| limits| dashboard)?|general usage limits|plan limits|rate limits|использование(?: и оплата)?|лимиты(?: использования| плана)?|общие лимиты использования)$/i;
    const roots = panels.filter(panel => {
        if (panel.querySelector('[data-message-author-role],[data-message-id],input[type=password],textarea,[contenteditable=true]')) return false;
        return [...panel.querySelectorAll('h1,h2,h3,h4,[role=heading],[role=tab][aria-selected=true]')]
            .some(h => visible(h) && topic.test(h.innerText.trim()));
    });
    const root = roots.find(x => !roots.some(y => y !== x && x.contains(y)));
    if (!root || roots.some(other => !other.contains(root))) return [];
    const periods = [
        ['fiveHours', /^(?:(?:current|rolling|last) )?(?:5[ -]?(?:hours?|h)\b|five[ -]hours?\b)|^(?:лимит (?:за |на )?)?5[ -]?(?:час|ч(?:$|\s))/i],
        ['weekly', /^(?:weekly\b|7[ -]days?\b|(?:лимит (?:за |на )?)?недел|еженедел)/i],
        ['monthly', /^(?:monthly\b|(?:лимит (?:за |на )?)?месяч|ежемесяч|за месяц)/i]
    ];
    const normal = text => text.replace(/[‐‑‒–—]/g,"-").replace(/\s+/g," ").trim();
    const direction = "(remaining|left|used|consumed|осталось|доступно|использовано|израсходовано)";
    const value = "([0-9]{1,3}(?:[.,][0-9]{1,2})?)\\s*%";
    const after = new RegExp("(?:^|[^0-9.,-])"+value+"\\s*"+direction+"(?=$|[\\s.,)])", "i");
    const before = new RegExp("(?:^|\\s)"+direction+"\\s*:?\\s*"+value, "i");
    const reset = /(?:resets?|сброс(?:ится)?|обновление)\s*:?\s*(.{1,60})$/i;
    function safeStamp(line) {
        const value = line.replace(after," ").replace(before," ").trim().match(reset)?.[1];
        if (!value || !/\d/.test(value) || /[^0-9a-zа-яё\s,.·:+/-]/i.test(value)) return null;
        const words = value.match(/\d+|[a-zа-яё]+/gi);
        const word = /^(?:\d{1,4}|am|pm|at|on|in|tomorrow|today|seconds?|minutes?|hours?|days?|secs?|mins?|hrs?|[hms]|utc|gmt|mon(?:day)?|tue(?:sday)?|wed(?:nesday)?|thu(?:rsday)?|fri(?:day)?|sat(?:urday)?|sun(?:day)?|jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|jun(?:e)?|jul(?:y)?|aug(?:ust)?|sep(?:tember)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?|через|в|завтра|сегодня|дн(?:я|ей)?|мин(?:ут[уы]?)?|ч(?:ас(?:а|ов)?)?|сек(?:унд[уы]?)?|[дмг]|пн|вт|ср|чт|пт|сб|вс|янв(?:аря)?|фев(?:раля)?|мар(?:та)?|апр(?:еля)?|мая|июн(?:я)?|июл(?:я)?|авг(?:уста)?|сен(?:тября)?|окт(?:ября)?|ноя(?:бря)?|дек(?:абря)?)$/i;
        return words && words.every(t => word.test(t)) ? value.replace(/[·\s]+$/,"") : null;
    }
    const rows = new Map();
    const walk = document.createTreeWalker(root,NodeFilter.SHOW_TEXT);
    const texts = [];
    for (let node, n=0; node=walk.nextNode();) {
        if (++n > 2500) return [];
        const el = node.parentElement;
        if (!el || el.closest(excluded) || node.length > 140 || !visible(el)) continue;
        const text = normal(node.data);
        if (text) texts.push({el,text});
    }
    for (const {el,text} of texts) {
        const period = periods.find(([,pattern]) => pattern.test(text));
        if (!period || text.length > 100) continue;
        const key = period[0];
        let row = null;
        for (let card=el, depth=0; card && root.contains(card) && depth<6; depth++,card=card.parentElement) {
            const chunks = texts.filter(t => card.contains(t.el)).map(t => t.text);
            const line = chunks.join(" ");
            if (line.length > 240 || chunks.filter(t => periods.some(([,p]) => p.test(t))).length > 1 ||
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
