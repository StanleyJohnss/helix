import AppKit
import SwiftUI

/// Which card is on top today. The date picks it, so every launch on the same
/// day opens the same page. Turning pages lasts until midnight or a relaunch.
@MainActor final class HelixDaily: ObservableObject {
    static let shared = HelixDaily()
    private static let preference = "HideDailyCard"

    @Published var shown: Bool {
        didSet {
            #if !HELIX_UI_TESTING
            UserDefaults.standard.set(!shown, forKey: Self.preference)
            #endif
        }
    }
    @Published private(set) var index: Int
    /// Pages whose sketch has already drawn itself since launch.
    fileprivate var drawn: Set<String> = []
    private var midnight: NSObjectProtocol?

    private init() {
        #if HELIX_UI_TESTING
        shown = true
        #else
        shown = !UserDefaults.standard.bool(forKey: Self.preference)
        #endif
        index = HelixDailyCard.index(on: .now)
        midnight = NotificationCenter.default.addObserver(forName: .NSCalendarDayChanged, object: nil, queue: .main) { _ in
            Task { @MainActor in HelixDaily.shared.index = HelixDailyCard.index(on: .now) }
        }
    }

    var card: HelixDailyCard { HelixDailyCard.all[index] }

    func next() { index = (index + 1) % HelixDailyCard.all.count }

    #if HELIX_UI_TESTING
    func open(_ id: String) -> Bool {
        guard let place = HelixDailyCard.all.firstIndex(where: { $0.id == id }) else { return false }
        index = place
        return true
    }
    #endif
}

/// A pad bound by the coil. The binding never changes, the paper does.
struct HelixDailyPad: View {
    static let width: CGFloat = 460
    private static let leaf: CGFloat = 138
    /// The wire reaches this far above the top edge of the paper.
    private static let rise: CGFloat = 13
    @ObservedObject private var daily = HelixDaily.shared
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var turning: HelixDailyCard?
    @State private var angle = 0.0

    var body: some View {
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
                HelixIconButton("arrow.right", "Next card", size: 24, action: turn)
                HelixIconButton("xmark", "Hide daily card", size: 24) { daily.shown = false }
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
        HelixDailyPage(card: card)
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
    @Environment(\.helixType) private var type
    @Environment(\.openURL) private var openURL
    @State private var copied = false

    var body: some View {
        HStack(spacing: 18) {
            switch card.page {
            case .sketch(let path): HelixDailySketch(id: card.id, path: path, colored: false)
            case .line(let path): HelixDailySketch(id: card.id, path: path, colored: true)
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
            case .sketch, .line: break
            }
        }
        .accessibilityHidden(true)
    }
}

/// A drawing in one weight. It draws itself once per launch.
struct HelixDailySketch: View {
    static let coil: [Color] = [.helixMint, .helixAzure, .helixIris, .helixRose]
    let id: String
    let path: String
    let colored: Bool
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var end: CGFloat = 0

    var body: some View {
        HelixPen(data: path)
            .trim(from: 0, to: end)
            .stroke(colored
                ? AnyShapeStyle(LinearGradient(colors: Self.coil, startPoint: .topLeading, endPoint: .bottomTrailing))
                : AnyShapeStyle(Color.helixOutput),
                style: StrokeStyle(lineWidth: 1.8, lineCap: .round, lineJoin: .round))
            .frame(width: 92, height: 88)
            .accessibilityHidden(true)
            .onAppear {
                if reduceMotion || HelixDaily.shared.drawn.contains(id) { end = 1; return }
                HelixDaily.shared.drawn.insert(id)
                withAnimation(.timingCurve(0.3, 0, 0.2, 1, duration: 0.9)) { end = 1 }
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
