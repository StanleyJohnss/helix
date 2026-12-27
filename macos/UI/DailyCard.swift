import AppKit
import SwiftUI

/// Which card is on top. Every launch and every empty chat opens a random page,
/// and no page repeats until all of them have been on top.
@MainActor final class HelixDaily: ObservableObject {
    static let shared = HelixDaily()
    private static let preference = "HideDailyCard"
    private static let deckKey = "DailyCardDeck"

    @Published var shown: Bool {
        didSet {
            #if !HELIX_UI_TESTING
            UserDefaults.standard.set(!shown, forKey: Self.preference)
            #endif
        }
    }
    @Published private var page: HelixDailyCard
    /// Another card with something to say takes the pad's place for a while.
    @Published var cover: AnyView?
    /// Today's tip about the user's own chats, if they turned it on.
    @Published private(set) var tip: HelixDailyTip?
    @Published private(set) var tipOpen = false
    /// The tip has not been on top yet.
    @Published private(set) var tipWaiting = false
    @Published private(set) var usage: HelixObject = [:]
    private var deck: HelixDailyDeck
    /// The current page has not been on screen since it was drawn.
    private var fresh = true
    /// The page only made room for Settings.
    private var kept = false
    /// Pages left until a read tip comes up again.
    private var rest = 0
    typealias Send = @MainActor (String) async throws -> Any
    private struct Refresh { let opening: Bool, ask: Bool, send: Send }
    private var work: Task<Void, Never>?
    private var pending: Refresh?
    private var epoch = 0
    private var account = ""
    /// Pages whose sketch has already drawn itself since launch.
    fileprivate var drawn: Set<String> = []
    private var midnight: NSObjectProtocol?
    private var switched: NSObjectProtocol?

    static func initialVisibility(in defaults: UserDefaults) -> Bool {
        // Older versions saved the deck at launch, even before the first explicit choice.
        if defaults.object(forKey: preference) == nil && defaults.object(forKey: deckKey) == nil {
            defaults.set(true, forKey: preference)
        }
        return !defaults.bool(forKey: preference)
    }

    private init() {
        #if HELIX_UI_TESTING
        shown = true
        var deck = HelixDailyDeck()
        #else
        shown = Self.initialVisibility(in: .standard)
        var deck = HelixDailyDeck(UserDefaults.standard.stringArray(forKey: Self.deckKey) ?? [])
        #endif
        page = deck.draw()
        self.deck = deck
        save()
        // Yesterday's tip goes away. The page being read stays.
        midnight = NotificationCenter.default.addObserver(forName: .NSCalendarDayChanged, object: nil, queue: .main) { _ in
            Task { @MainActor in HelixDaily.shared.forget() }
        }
        // Settings posts this on the main thread. An empty chat then reads the new state.
        switched = NotificationCenter.default.addObserver(forName: .helixDailyTip, object: nil, queue: nil) { _ in
            MainActor.assumeIsolated { HelixDaily.shared.forget() }
        }
    }

    var card: HelixDailyCard {
        if tipOpen, let tip { return .personal(title: tip.title, text: tip.text) }
        return page
    }

    func keep() { kept = true }

    /// An empty chat has appeared, so it gets a page of its own.
    func open() {
        guard shown else { return }
        if kept { kept = false; return }
        if !fresh {
            tipOpen = false
            draw()
        }
        fresh = false
    }

    /// A waiting tip is always the next page. Later it comes up once per round.
    func next() {
        if tipOpen { tipOpen = false; return }
        draw()
        rest -= 1
        if tip != nil, tipWaiting || rest <= 0 { openTip() }
    }

    private func draw() {
        page = deck.draw(after: page.id)
        save()
    }

    private func save() {
        #if !HELIX_UI_TESTING
        UserDefaults.standard.set(deck.rest, forKey: Self.deckKey)
        #endif
    }

    /// Reads today's tip and, when `ask` allows it, has the service write one.
    /// Only an empty chat on screen calls this, so an unused day makes no request.
    /// `opening` means the pad has just appeared and nobody has read its page yet.
    func prepare(opening: Bool = false, ask: Bool = true, _ send: @escaping Send) async {
        // Behind a running request the user is already reading.
        let opening = (opening && work == nil) || pending?.opening == true
        pending = Refresh(opening: opening, ask: ask, send: send)
        // The work belongs to the pad. A view that goes away must not cancel it.
        if work == nil {
            work = Task {
                while let next = pending {
                    pending = nil
                    await refresh(next)
                }
                work = nil
            }
        }
        await work?.value
    }

    private func refresh(_ request: Refresh) async {
        let epoch = epoch
        // Without the service the bundled cards stay.
        guard let saved = try? await request.send("tip.get") as? HelixObject, epoch == self.epoch else { return }
        show(saved, open: request.opening)
        guard request.ask, saved.flag("enabled"), saved.object("tip").isEmpty, saved.object("usage").isEmpty,
              let fresh = try? await request.send("tip.today") as? HelixObject, epoch == self.epoch else { return }
        show(fresh, open: false)
    }

    /// Another account must not see the tip, even before the service answers.
    func use(account: String) {
        guard account != self.account else { return }
        self.account = account
        forget()
    }

    /// Replies that are still on their way no longer apply.
    private func forget() {
        epoch += 1
        show([:], open: false)
    }

    private func show(_ reply: HelixObject, open: Bool) {
        usage = reply.object("usage")
        let new = HelixDailyTip(reply)
        if new != tip {
            let same = new?.title == tip?.title && new?.text == tip?.text
            tip = new
            if new == nil { tipOpen = false; tipWaiting = false; return }
            // Otherwise only a chat was renamed.
            if !same { tipWaiting = true }
        }
        if open, tipWaiting { openTip() }
    }

    private func openTip() {
        tipOpen = true
        tipWaiting = false
        rest = HelixDailyCard.all.count
    }

    #if HELIX_UI_TESTING
    func open(_ id: String) -> Bool {
        guard let card = HelixDailyCard.all.first(where: { $0.id == id }) else { return false }
        page = card
        tipOpen = false
        return true
    }
    #endif
}

struct HelixDailyTip: Equatable {
    struct Chat: Equatable, Identifiable {
        let id: String
        let title: String
    }

    let title: String
    let text: String
    let chats: [Chat]

    init?(_ reply: HelixObject) {
        let tip = reply.object("tip")
        title = tip.string("title")
        text = tip.string("text")
        chats = tip.rows("chats").map { Chat(id: $0.recordID, title: $0.string("title")) }
        if title.isEmpty || text.isEmpty { return nil }
    }
}

/// A pad bound by the coil. The binding never changes, the paper does.
struct HelixDailyPad: View {
    static let width: CGFloat = 460
    private static let leaf: CGFloat = 138
    /// The wire reaches this far above the top edge of the paper.
    private static let rise: CGFloat = 13
    var settings: () -> Void = {}
    @ObservedObject private var daily = HelixDaily.shared
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var turning: HelixDailyCard?
    @State private var angle = 0.0

    var body: some View {
        if let cover = daily.cover { cover } else { pad }
    }

    private var pad: some View {
        ZStack(alignment: .topTrailing) {
            ForEach([2, 1], id: \.self) { depth in
                sheet.fill(Color.helixSidebar).overlay(sheet.stroke(Color.helixComposerLine))
                    .padding(.horizontal, CGFloat(depth) * 4)
                    .offset(y: CGFloat(depth) * 4)
            }
            page(daily.card).id(daily.card.id)
            if let turning {
                page(turning)
                    .rotation3DEffect(.degrees(angle), axis: (x: 1, y: 0, z: 0), anchor: .top, perspective: 0.35)
                    .allowsHitTesting(false)
                    .accessibilityHidden(true)
                    // A new leaf starts flat even while the last one is still turning.
                    .id(turning.id)
            }
            HStack(spacing: 0) {
                HelixIconButton("arrow.right", daily.tipWaiting ? "Next: a tip for you" : "Next card", id: "daily.next",
                                hint: "Shows another card.", size: 24, action: turn)
                    .overlay(alignment: .topTrailing) {
                        if daily.tipWaiting {
                            Circle().fill(Color.helixMint).frame(width: 6, height: 6).padding(1)
                                .allowsHitTesting(false).accessibilityHidden(true)
                        }
                    }
                HelixIconButton("xmark", "Hide daily card", id: "daily.hide",
                                hint: "You can bring the card back in Appearance.", size: 24) { daily.shown = false }
            }
            .foregroundStyle(Color.helixControl)
            .padding(.top, 14).padding(.trailing, 10)
        }
        .frame(height: Self.leaf)
        .overlay(alignment: .top) {
            HelixBinding().frame(height: 24).offset(y: -Self.rise).accessibilityHidden(true)
        }
        .padding(.top, Self.rise).padding(.bottom, 8)
        .frame(maxWidth: Self.width)
        .multilineTextAlignment(.leading)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Daily card")
    }

    private var sheet: UnevenRoundedRectangle {
        UnevenRoundedRectangle(topLeadingRadius: 5, bottomLeadingRadius: 14, bottomTrailingRadius: 14,
                               topTrailingRadius: 5, style: .continuous)
    }

    private func page(_ card: HelixDailyCard) -> some View {
        HelixDailyPage(card: card, settings: settings)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Color.helixSurface)
            .clipShape(sheet)
            .overlay(sheet.strokeBorder(Color.helixComposerLine))
    }

    private func turn() {
        let old = daily.card
        daily.next()
        AccessibilityNotification.Announcement(daily.card.spoken).post()
        guard !reduceMotion else { return }
        turning = old
        angle = 0
        withAnimation(.timingCurve(0.4, 0, 0.7, 0.4, duration: 0.38)) { angle = 90 } completion: {
            // A second click takes the pad over. Only the last page clears it.
            if turning?.id == old.id { turning = nil }
        }
    }
}

/// One wire wound through the top edge, in the colors of the logo.
private struct HelixBinding: View {
    private static let gap: CGFloat = 15.5

    var body: some View {
        GeometryReader { area in
            let count = max(1, Int((area.size.width - 36) / Self.gap))
            let start = (area.size.width - CGFloat(count - 1) * Self.gap) / 2
            let holes = Path { path in
                for index in 0..<count {
                    path.addEllipse(in: CGRect(x: start + CGFloat(index) * Self.gap - 2.6, y: 19.4, width: 5.2, height: 5.2))
                }
            }
            let wire = Path { path in
                for index in 0..<count {
                    let x = start + CGFloat(index) * Self.gap
                    path.move(to: CGPoint(x: x, y: 22))
                    path.addCurve(to: CGPoint(x: x + 3.5, y: 2.5), control1: CGPoint(x: x - 5, y: 14), control2: CGPoint(x: x - 3, y: 2))
                    path.addCurve(to: CGPoint(x: x + 7, y: 13), control1: CGPoint(x: x + 8, y: 3), control2: CGPoint(x: x + 8, y: 9))
                }
            }
            holes.fill(Color.helixWell)
            holes.stroke(Color.helixComposerLine, lineWidth: 0.75)
            wire.stroke(LinearGradient(colors: HelixDailySketch.coil, startPoint: .leading, endPoint: .trailing),
                        style: StrokeStyle(lineWidth: 2.6, lineCap: .round))
        }
        .allowsHitTesting(false)
    }
}

/// Every kind of card has its own paper: a pencil sketch, a figure on graph
/// paper, a tip in one colored line, or a phrase on ruled paper.
private struct HelixDailyPage: View {
    let card: HelixDailyCard
    let settings: () -> Void
    @Environment(\.helixType) private var type
    @Environment(\.openURL) private var openURL
    @State private var copied = false
    @State private var why = false

    var body: some View {
        HStack(spacing: 18) {
            switch card.page {
            case .sketch(let path): HelixDailySketch(id: card.id, path: path, style: .pencil)
            case .line(let path): HelixDailySketch(id: card.id, path: path, style: .coil)
            case .personal: HelixDailySketch(id: card.id, path: HelixDailyCard.envelope, style: .mint)
            case .figure(let text):
                Text(verbatim: text)
                    .font(type.heading(38)).monospacedDigit()
                    .foregroundStyle(Color.helixConversation)
                    .lineLimit(1).minimumScaleFactor(0.4)
                    .frame(width: 92)
                    .accessibilityHidden(true)
            case .phrase: EmptyView()
            }
            VStack(alignment: .leading, spacing: 0) {
                VStack(alignment: .leading, spacing: card.isPhrase ? 0 : 3) {
                    Text(verbatim: card.title)
                        .font(type.heading(15)).foregroundStyle(Color.helixConversation)
                        .lineLimit(1).minimumScaleFactor(0.85)
                        .padding(.trailing, 42)
                        .frame(height: card.isPhrase ? HelixDailyPaper.rule : nil)
                    Text(verbatim: card.text)
                        .font(card.isPhrase ? .system(size: 12.5, design: .monospaced) : type.regular(13))
                        .lineSpacing(card.isPhrase ? 5 : 3)
                        .foregroundStyle(Color.helixOutput)
                        .lineLimit(card.isPersonal ? 3 : nil).minimumScaleFactor(card.isPersonal ? 0.8 : 1)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.top, card.isPhrase ? 3 : 0)
                }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(card.spoken)
                HStack(spacing: 5) {
                    Text(verbatim: card.label).accessibilityHidden(true)
                    if card.isPhrase {
                        Text(verbatim: "·").accessibilityHidden(true)
                        Button(copied ? "Copied" : "Copy phrase") {
                            HelixFormat.copy(card.text)
                            copied = true
                        }
                        .buttonStyle(HelixDailyLink())
                    }
                    if card.isPersonal {
                        Text(verbatim: "·").accessibilityHidden(true)
                        Button("Why this tip?") { why = true }
                            .buttonStyle(HelixDailyLink())
                            .popover(isPresented: $why, arrowEdge: .bottom) {
                                HelixDailyReason(chats: HelixDaily.shared.tip?.chats ?? []) { why = false; settings() }
                            }
                    }
                    if let source = card.source {
                        Text(verbatim: "·").accessibilityHidden(true)
                        Button("\(source.name) ↗") { openURL(source.url) }
                            .buttonStyle(HelixDailyLink())
                            .help(source.url.absoluteString)
                            .accessibilityLabel("Source: \(source.name). Opens in your browser")
                    }
                }
                .font(type.regular(11)).foregroundStyle(Color.helixMuted)
                .lineLimit(1)
                .padding(.top, card.isPhrase ? 6 : 8)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.top, card.isPhrase ? HelixDailyPaper.start : 14)
        }
        .padding(.leading, card.isPhrase ? 48 : 20).padding(.trailing, 20)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: card.isPhrase ? .topLeading : .leading)
        .background { HelixDailyPaper(page: card.page) }
        .task(id: copied) {
            guard copied else { return }
            try? await Task.sleep(for: .seconds(1.5))
            copied = false
        }
    }
}

/// What the tip was written from. Titles are the user's text, so they stay plain.
private struct HelixDailyReason: View {
    let chats: [HelixDailyTip.Chat]
    let settings: () -> Void
    @Environment(\.helixType) private var type

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Written from \(chats.count) of your chats").font(type.heading(13))
            VStack(alignment: .leading, spacing: 5) {
                ForEach(chats) { Text(verbatim: $0.title).lineLimit(1).truncationMode(.tail) }
            }
            .foregroundStyle(Color.helixOutput)
            Text("Astra got each title and the start of your latest message. It had no tools and saw no replies or files.")
                .foregroundStyle(Color.helixMuted)
                .fixedSize(horizontal: false, vertical: true)
            Button("Turn off in Settings…", action: settings)
        }
        .font(type.regular(12))
        .multilineTextAlignment(.leading)
        .padding(16)
        .frame(width: 280, alignment: .leading)
    }
}

private struct HelixDailyLink: ButtonStyle {
    @State private var hover = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .underline(hover)
            .foregroundStyle(hover || configuration.isPressed ? Color.helixConversation : Color.helixMuted)
            .contentShape(Rectangle())
            .onHover { hover = $0 }
    }
}

private struct HelixDailyPaper: View {
    /// Text on ruled paper sits on the rules: 20 points per line from here down.
    static let start: CGFloat = 24
    static let rule: CGFloat = 20
    let page: HelixDailyCard.Page

    var body: some View {
        Canvas { context, size in
            var rules = Path()
            func line(_ x0: CGFloat, _ y0: CGFloat, _ x1: CGFloat, _ y1: CGFloat) {
                rules.move(to: CGPoint(x: x0, y: y0))
                rules.addLine(to: CGPoint(x: x1, y: y1))
            }
            switch page {
            case .figure:
                // Squares fade out before the text starts.
                for x in stride(from: 11.5, through: 126.5, by: 11.5) { line(x, 0, x, size.height) }
                for y in stride(from: 11.5, to: size.height, by: 11.5) { line(0, y, 126.5, y) }
                context.stroke(rules, with: .linearGradient(Gradient(colors: [.helixLine, .helixLine, .clear]),
                    startPoint: .zero, endPoint: CGPoint(x: 126.5, y: 0)), lineWidth: 1)
            case .phrase:
                for y in stride(from: Self.start + Self.rule - 0.5, to: size.height - 6, by: Self.rule) { line(0, y, size.width, y) }
                context.stroke(rules, with: .color(.helixLine), lineWidth: 1)
                var margin = Path()
                margin.move(to: CGPoint(x: 35.5, y: 0))
                margin.addLine(to: CGPoint(x: 35.5, y: size.height))
                context.stroke(margin, with: .color(.helixRose.opacity(0.45)), lineWidth: 1)
            case .personal:
                context.fill(Path(CGRect(origin: .zero, size: size)), with: .color(.helixMint.opacity(0.07)))
            case .sketch, .line: break
            }
        }
        .accessibilityHidden(true)
    }
}

/// A drawing in one weight. It draws itself once per launch.
struct HelixDailySketch: View {
    enum Style { case pencil, coil, mint }
    static var coil: [Color] { [.helixMint, .helixAzure, .helixIris, .helixRose] }
    let id: String
    let path: String
    let style: Style
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var end: CGFloat = 0

    var body: some View {
        HelixPen(data: path)
            .trim(from: 0, to: end)
            .stroke(ink, style: StrokeStyle(lineWidth: 1.8, lineCap: .round, lineJoin: .round))
            .frame(width: 92, height: 88)
            .accessibilityHidden(true)
            .onAppear {
                if reduceMotion || HelixDaily.shared.drawn.contains(id) { end = 1; return }
                HelixDaily.shared.drawn.insert(id)
                withAnimation(.timingCurve(0.3, 0, 0.2, 1, duration: 0.9)) { end = 1 }
            }
    }

    private var ink: AnyShapeStyle {
        switch style {
        case .pencil: AnyShapeStyle(Color.helixOutput)
        case .coil: AnyShapeStyle(LinearGradient(colors: Self.coil, startPoint: .topLeading, endPoint: .bottomTrailing))
        case .mint: AnyShapeStyle(Color.helixMint)
        }
    }
}

/// Absolute M, L, H, V and C commands on a 100 × 96 grid.
struct HelixPen: Shape {
    let data: String

    func path(in rect: CGRect) -> Path {
        var path = Path()
        var at = CGPoint.zero
        let scan = Scanner(string: data)
        scan.charactersToBeSkipped = CharacterSet(charactersIn: " ,")
        var command: Character = "M"
        while !scan.isAtEnd {
            if let next = scan.scanCharacters(from: .uppercaseLetters)?.last { command = next }
            func point() -> CGPoint? {
                guard let x = scan.scanDouble(), let y = scan.scanDouble() else { return nil }
                return CGPoint(x: x, y: y)
            }
            switch command {
            case "M":
                guard let next = point() else { return path }
                at = next
                path.move(to: at)
                continue
            case "L":
                guard let next = point() else { return path }
                at = next
            case "H":
                guard let x = scan.scanDouble() else { return path }
                at.x = x
            case "V":
                guard let y = scan.scanDouble() else { return path }
                at.y = y
            case "C":
                guard let first = point(), let second = point(), let next = point() else { return path }
                at = next
                path.addCurve(to: at, control1: first, control2: second)
                continue
            default: return path
            }
            path.addLine(to: at)
        }
        let scale = min(rect.width / 100, rect.height / 96)
        return path.applying(CGAffineTransform(translationX: rect.midX - 50 * scale, y: rect.midY - 48 * scale)
            .scaledBy(x: scale, y: scale))
    }
}
