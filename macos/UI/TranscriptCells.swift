import AppKit
import Combine
import SwiftUI

/// Where the reader was: a part of a row, and how far below its top.
struct TranscriptPlace {
    let row: String, part: String, offset: CGFloat
    /// What the offset was measured in.
    var height: CGFloat = 0, width: CGFloat = 0, look = 0
}

/// What the views around the list have to know about it.
@MainActor @Observable final class HelixTranscriptState {
    /// The reader has left the end of the chat.
    fileprivate(set) var away = false
    @ObservationIgnored fileprivate weak var transcript: HelixTranscript?
    @ObservationIgnored fileprivate var pass = 0

    func jump() { transcript?.jump() }
}

/// The chat's messages. A streamed reply goes straight to the native list, so
/// nothing here is built again for it.
struct HelixTranscriptList: View {
    @ObservedObject var session: HelixSession
    let threadID: String
    let draft: HelixDraft
    @State private var state = HelixTranscriptState()

    var body: some View {
        let shown = session.current && !session.runs.isEmpty
        let _ = state.pass += 1
        TranscriptHost(session: session, threadID: threadID, draft: draft, state: state, pass: state.pass)
            .background { if shown { HelixBackdrop(color: .helixCanvas, decor: true) } }
            .overlay {
                if shown { TranscriptJump(state: state, passage: session.reading != nil) }
            }
            .clipped()
    }
}

private struct TranscriptJump: View {
    let state: HelixTranscriptState
    let passage: Bool

    var body: some View {
        GeometryReader { area in
            if (state.away || passage) && area.size.height >= 104 {
                // The list and the symmetrically padded composer share the
                // center of the chat column, even with either sidebar open.
                let bounds = area.frame(in: .local)
                let margin = max(TranscriptView.margin, (bounds.width - TranscriptView.column) / 2)
                let side: CGFloat = margin >= 44 ? 30 : 24
                HelixIconButton("arrow.down", "Jump to latest", id: "transcript.latest",
                                hint: "Scrolls to the newest message in this chat.",
                                size: side, circular: true) { state.jump() }
                    .background(Color.helixSurface, in: Circle())
                    .overlay(Circle().strokeBorder(Color.helixComposerLine))
                    .shadow(color: .black.opacity(0.08), radius: 4, y: 1)
                    .position(x: bounds.midX, y: bounds.maxY - 7 - side / 2)
            }
        }
    }
}

private struct TranscriptHost: NSViewRepresentable {
    let session: HelixSession
    let threadID: String
    let draft: HelixDraft
    let state: HelixTranscriptState
    /// SwiftUI leaves out an update to equal values, but the session has changed.
    let pass: Int

    func makeCoordinator() -> HelixTranscript { HelixTranscript() }
    func makeNSView(context: Context) -> TranscriptView { context.coordinator.view }
    func updateNSView(_ view: TranscriptView, context: Context) {
        state.transcript = context.coordinator
        context.coordinator.update(session, thread: threadID, draft: draft, state: state, environment: context.environment)
    }
    static func dismantleNSView(_ view: TranscriptView, coordinator: HelixTranscript) { coordinator.close() }
}

/// Turns the rows of the open chat into parts of the list, and keeps the
/// reader's place in its draft.
@MainActor final class HelixTranscript {
    /// A row as it was last made. While nothing it shows has changed, its parts
    /// are the same ones.
    @MainActor private final class Made {
        var tag = ""
        var record: HelixObject = [:], other: HelixObject = [:]
        var parts: [TranscriptPart] = []
        var pieces: MarkdownPieces?
        var parsing: DispatchWorkItem?
        /// Reads an answer into its parts.
        var read: (() -> Void)?
    }

    /// What was made of a chat, so that coming back makes nothing again.
    @MainActor private final class Memory {
        let look: Int
        var rows: [String: Made] = [:]
        /// Who shows the chat now. A row outlives the page it was made for.
        weak var owner: HelixTranscript?
        init(look: Int) { self.look = look }
    }

    private struct Look: Hashable {
        let type: HelixTypography, style: String, voiceOver: Bool, native: Bool, highlighted: Bool, bar: CGFloat
    }

    /// Everything the rows are made from.
    private struct Source: Equatable {
        var version: UInt64
        let connected: Bool, expanded: [String: Bool]
        let earlier: Bool, passage: Bool, loadingEarlier: Bool, loadingLater: Bool
    }

    let view = TranscriptView()
    private weak var session: HelixSession?
    private weak var draft: HelixDraft?
    private weak var state: HelixTranscriptState?
    private var thread = ""
    private var look = 0
    private var type = HelixTypography()
    private var voiceOver = false
    private var native = true
    private var highlighted = true
    private var source: Source?
    /// The parts of a row changed, but not its record.
    private var dirty = false
    private var rows: [HelixRow] = []
    private var memory: Memory?
    private static var memories: [(thread: String, memory: Memory)] = []
    private static var made = 0
    private var stream: AnyCancellable?, bars: AnyCancellable?
    private var located: String?
    private var seeking: Task<Void, Never>?
    #if HELIX_UI_TESTING
    private var click: NSObjectProtocol?
    #endif

    init() {
        view.placed = { [weak self] in self?.placed() }
        view.hovered = { [weak self] row, inside in self?.memory?.rows[row]?.pieces?.hover.inside = inside }
        stream = HelixStream.shared.changed.sink { [weak self] records in
            if let self, !self.stream(records) { self.refresh() }
        }
        // Another kind of scroll bars gives wide blocks another height.
        bars = NotificationCenter.default.publisher(for: NSScroller.preferredScrollerStyleDidChangeNotification).sink { [weak self] _ in
            self?.session?.objectWillChange.send()
        }
        #if HELIX_UI_TESTING
        view.streamed = { [weak self] in self?.streamed ?? 0 }
        view.compare = { [weak self] in self?.compare() }
        view.hovers = {
            Self.memories.flatMap { $0.memory.rows.filter { $0.value.pieces?.hover.inside == true }.map(\.key) }
        }
        // A click on a turn's line, for checks that cannot use the mouse.
        click = NotificationCenter.default.addObserver(forName: .helixClickTurn, object: nil, queue: nil) { [weak self] note in
            MainActor.assumeIsolated {
                guard let self, let click = note.object as? HelixTurnClick,
                      let row = self.rows.last(where: { $0.id.hasPrefix("run-") }) else { return }
                click.place = { [weak self] in self?.view.position(of: row.id) }
                click.before = click.place()
                click.open = row.isOpen(self.draft?.expanded ?? [:])
                self.toggle(row)
            }
        }
        #endif
    }

    func close() {
        seeking?.cancel()
        (stream, bars) = (nil, nil)
        #if HELIX_UI_TESTING
        if let click { NotificationCenter.default.removeObserver(click) }
        #endif
    }

    // MARK: Updates

    func update(_ session: HelixSession, thread: String, draft: HelixDraft, state: HelixTranscriptState, environment: EnvironmentValues) {
        self.session = session
        self.state = state
        type = environment.helixType
        voiceOver = environment.accessibilityVoiceOverEnabled || HelixPerf.voiceOver
        native = environment.helixNativeText
        highlighted = environment.colorSchemeContrast != .increased
        var hasher = Hasher()
        hasher.combine(Look(type: type, style: HelixStyle.current.renderID, voiceOver: voiceOver, native: native, highlighted: highlighted,
                            bar: MarkdownSideways.bar))
        let look = hasher.finalize()
        let opened = thread != self.thread || draft !== self.draft
        if opened || look != self.look {
            if opened { seeking?.cancel(); seeking = nil; located = nil }
            // The place is already in the draft. This empties the view.
            self.draft = nil
            view.clear(switching: !self.thread.isEmpty && thread != self.thread)
            (self.thread, self.draft, self.look) = (thread, draft, look)
            view.look = look
            pinned = draft.pinned
            source = nil
            memory = nil
            rows = []
            pending = true
        }
        view.use(environment, mountsAll: voiceOver)
        guard session.current else { return }
        if pending {
            pending = false
            remember()
            refresh(place: session.locating ?? (draft.pinned ? nil : draft.visibleRow))
        } else if let row = session.locating, row != located {
            refresh(place: row)
        } else {
            refresh()
        }
        located = session.locating
        if session.locating != nil {
            // A view update cannot publish.
            DispatchQueue.main.async { [weak session, located] in
                if let session, session.locating == located { session.locating = nil }
            }
        }
    }

    /// The open chat has not been shown yet.
    private var pending = true
    /// What `draft.pinned` was when this list last read or wrote it. Another value is
    /// a request, such as a message sent from further up, and waits for `refresh`.
    private var pinned = true

    /// Take up what was made of this chat before.
    private func remember() {
        if let index = Self.memories.firstIndex(where: { $0.thread == thread }) {
            let known = Self.memories.remove(at: index)
            if known.memory.look == look { memory = known.memory }
        }
        let memory = memory ?? Memory(look: look)
        self.memory = memory
        memory.owner = self
        Self.memories.append((thread, memory))
        if Self.memories.count > 8 { Self.memories.removeFirst() }
    }

    /// Show what changed. `place` is a row to go to, and `held` one that stays
    /// where it is in the window.
    private func refresh(place: String? = nil, holding held: String? = nil) {
        guard let session, let draft, memory != nil, session.current, session.threadID == thread else { return }
        let next = Source(version: session.snapshotVersion, connected: session.connected, expanded: draft.expanded,
                          earlier: session.showsEarlier, passage: session.reading != nil,
                          loadingEarlier: session.loadingEarlier, loadingLater: session.loadingLater)
        view.canFollow = !next.passage
        let changed = next != source
        defer { source = next }
        if changed {
            if source.map({ $0.version != next.version || $0.connected != next.connected || $0.expanded != next.expanded }) ?? true {
                rows = HelixPerf.time("rows") { HelixRow.make(session, expanded: draft.expanded) }
                view.rail.lanes = HelixRow.lanes(in: rows)
            }
        }
        view.isHidden = rows.isEmpty
        if let place { return locate(place) }
        pinned = draft.pinned
        if pinned != view.following, !next.passage { view.setFollowing(pinned) }
        if changed || dirty {
            let next = HelixPerf.time("parts") { parts() }
            HelixPerf.time("list") { view.show(next, holding: held) }
        }
        dirty = false
    }

    /// Take the last version of each row in this display frame. A snapshot
    /// catching up to a preview needs no second parse or redraw.
    private func stream(_ records: [HelixObject]?) -> Bool {
        guard let session, let draft, let memory, let source, !dirty, session.current, session.threadID == thread, session.reading == nil,
              draft.pinned == pinned, let records, !records.isEmpty else { return false }
        var next = source
        next.version = session.snapshotVersion
        guard source.version &+ 1 == next.version, source.expanded == draft.expanded, source.connected == session.connected,
              source.earlier == session.showsEarlier, source.loadingEarlier == session.loadingEarlier else { return false }
        var changed: [Int] = []
        for record in records {
            let id = record.number("id")
            guard let index = rows.lastIndex(where: { $0.record.number("id") == id && $0.id.hasPrefix("event-") }) else {
                // Child text belongs to the agent's own transcript. The
                // parent's card changes on stage transitions and completion.
                if record.object("data").flag("streaming"),
                   session.run(id: record.string("run"))?.string("parent").isEmpty == false { continue }
                return false
            }
            let old = rows[index].record
            if old.string("text").utf8.count == record.string("text").utf8.count,
               (old as NSDictionary).isEqual(to: record) { continue }
            switch rows[index].kind {
            case .note, .answer: break
            default: return false
            }
            guard old.string("kind") == record.string("kind"), old.string("run") == record.string("run"), !record.string("text").isEmpty,
                  !record.object("data").flag("public_research"), memory.rows[rows[index].id]?.pieces != nil else { return false }
            rows[index] = HelixRow(id: rows[index].id, kind: rows[index].kind, record: record, owner: rows[index].owner,
                                   nested: rows[index].nested, expansionPrefix: rows[index].expansionPrefix)
            changed.append(index)
        }
        self.source = next
        #if HELIX_UI_TESTING
        streamed += 1
        #endif
        for row in changed.map({ rows[$0] }) {
            let old = memory.rows[row.id], made = make(row, old)
            memory.rows[row.id] = made
            // Without a reader on the side the parts are new at once.
            if let old, made !== old, made.parts.map(\.entry) != old.parts.map(\.entry) { redraw(made, row.id) }
        }
        return true
    }

    #if HELIX_UI_TESTING
    /// How many snapshots took the way above.
    private var streamed = 0

    /// The first difference between what is shown and what making it anew gives.
    private func compare() -> (rows: String, parts: String)? {
        guard let session, let draft, let memory else { return nil }
        func row(_ row: HelixRow) -> String { "\(row.id) \(row.kind) \(row.owner) \(row.nested) \(row.record as NSDictionary)" }
        func difference(_ a: [String], _ b: [String]) -> String {
            guard a != b else { return "" }
            let index = zip(a, b).enumerated().first { $1.0 != $1.1 }?.offset ?? min(a.count, b.count)
            return "\(index): \(a.indices.contains(index) ? a[index] : "none") INSTEAD OF \(b.indices.contains(index) ? b[index] : "none")"
        }
        let fresh = HelixRow.make(session, expanded: draft.expanded)
        let wanted = fresh.flatMap { row -> [String] in
            let shown = memory.rows[row.id], made = make(row, nil)
            if shown?.read == nil { made.read?() }
            return made.parts.map(TranscriptView.description)
        }
        let listed = view.parts.filter { !$0.entry.passing }
        return (difference(rows.map(row), fresh.map(row)), difference(listed.map(TranscriptView.description), wanted))
    }
    #endif

    private func placed() {
        guard let draft, session?.threadID == thread, memory != nil else { return }
        if draft.pinned == pinned {
            pinned = view.following && session?.reading == nil
            draft.pinned = pinned
        }
        if !view.following, let place = view.place {
            draft.visibleRow = place.row
            draft.place = place
        }
        let away = !view.following
        if let state, state.away != away {
            DispatchQueue.main.async { [weak self, weak state] in
                guard let self, let state else { return }
                state.away = !self.view.following
            }
        }
    }

    // MARK: Going to a row

    private static func target(_ target: String, in rows: [HelixRow]) -> String? {
        if rows.contains(where: { $0.id == target }) { return target }
        if target.hasPrefix("message-"), let event = Int64(target.dropFirst(8)) {
            // Search indexes the original answer event, even when the pair is anchored to its question.
            if let pair = rows.first(where: {
                if case .question(let reply) = $0.kind { return reply == event }
                return false
            }) { return pair.id }
            // The first message of a task is a row of its own kind.
            return (rows.first { $0.record.number("id") == event }
                ?? rows.last { (1..<event).contains($0.record.number("id")) })?.id
        }
        // A plain answer has no disclosure. A scheduled-task link can still
        // land on its prompt without requesting every earlier page.
        guard target.hasPrefix("run-") else { return nil }
        let owner = String(target.dropFirst(4))
        return rows.first(where: { $0.owner == owner })?.id
    }

    private func locate(_ row: String) {
        guard let session, let draft else { return }
        let saved = draft.visibleRow == row && draft.place?.row == row ? draft.place : nil
        (draft.pinned, pinned) = (false, false)
        if let target = Self.target(row, in: rows) {
            seeking?.cancel()
            seeking = nil
            let place = target == row ? saved : nil
            // A place inside an answer needs its parts.
            if place != nil { memory?.rows[target]?.read?() }
            var parts = parts()
            if let place, !parts.contains(where: { $0.entry.id == place.part }) {
                memory?.rows[target]?.read?()
                parts = self.parts()
            }
            view.show(parts, at: place ?? TranscriptPlace(row: target, part: "", offset: 0))
            return
        }
        view.show(parts())
        view.setFollowing(false)
        guard session.showsEarlier, !row.hasPrefix("question-"), !row.hasPrefix("message-") else { return }
        // Hidden or regrouped activities inside the loaded range cannot
        // be restored by requesting older pages.
        if row.hasPrefix("event-") || row.hasPrefix("operation-") || row.hasPrefix("group-"),
           let suffix = row.split(separator: "-").last, let id = Int64(suffix),
           let first = session.shownEvents.first, id >= first.number("id") { return }
        seeking?.cancel()
        // Old schedule links and a restored reading position can
        // point behind the initial page. Never page for an Ask.
        seeking = Task { [weak self, weak session] in
            while let self, let session, !Task.isCancelled, session.threadID == self.thread, self.draft?.pinned == false,
                  session.showsEarlier, await session.loadEarlier() {
                guard !Task.isCancelled, session.threadID == self.thread, self.draft?.pinned == false else { return }
                self.refresh()
                if Self.target(row, in: self.rows) != nil { return self.locate(row) }
            }
        }
    }

    /// An earlier page comes in above what was loaded. That can be below the message
    /// and the line of a turn whose first steps are missing.
    private func holdForPage() {
        // A page shorter than the window has never been scrolled.
        view.setFollowing(false)
        guard let first = session?.shownEvents.first?.number("id") else { return }
        if let row = rows.first(where: { $0.record.number("id") >= first }) { view.hold(row: row.id) }
    }

    func jump() {
        seeking?.cancel()
        seeking = nil
        // Leaving a passage can refresh the list synchronously, even in
        // the live chat. Keep the old position until follow measures the jump.
        session?.leavePassage()
        draft?.pinned = true
        pinned = true
        view.canFollow = true
        view.follow()
    }

    // MARK: Rows

    /// The clicked line stays where it is. A chat that follows its end would
    /// otherwise scroll there and take the line off the screen.
    private func toggle(_ row: HelixRow) {
        guard let draft else { return }
        view.unfolded = CACurrentMediaTime()
        // The row may be an older copy of the one on screen.
        (rows.first { $0.id == row.id } ?? row).flip(draft)
        refresh(holding: row.id)
    }

    private func parts() -> [TranscriptPart] {
        guard let session, let memory else { return [] }
        var parts: [TranscriptPart] = []
        parts.reserveCapacity(rows.count + 8)
        if session.showsEarlier {
            parts.append(button("earlier", "chevron.up", loading: session.loadingEarlier) { [weak self] in
                self?.holdForPage()
                await self?.session?.prependActivity()
            })
        }
        var kept: [String: Made] = [:]
        kept.reserveCapacity(rows.count)
        for row in rows {
            let made = make(row, memory.rows[row.id])
            kept[row.id] = made
            parts += made.parts
        }
        memory.rows = kept
        if session.reading != nil {
            parts.append(button("later", "chevron.down", loading: session.loadingLater) { [weak self] in await self?.session?.loadLater() })
        }
        return parts
    }

    private static func next() -> Int {
        made += 1
        return made
    }

    private static func same(_ a: HelixObject, _ b: HelixObject) -> Bool {
        // A record that did not change is the same dictionary.
        unsafeBitCast(a, to: UInt.self) == unsafeBitCast(b, to: UInt.self) || (a as NSDictionary).isEqual(to: b)
    }

    private func make(_ row: HelixRow, _ old: Made?) -> Made {
        guard let session, let draft else { return Made() }
        let open = row.isOpen(draft.expanded)
        var other: HelixObject = [:], tag = "\(open) \(row.nested) ", estimate: CGFloat = 26, kept = false, at = row.record.number("at")
        switch row.kind {
        case .user:
            // Sent bubbles already move with the composer as the draft clears.
            // Skip the entrance used by incoming rows, including for follow-ups.
            at = 0
            tag += "user \(HelixRewindAction.handler(session: session, row: row) != nil)"
            estimate = MarkdownBlock.height(row.record.string("text")) + 60
        case .said:
            at = 0
            tag += "said"
            estimate = MarkdownBlock.height(row.record.string("text")) + 39
        case .step: tag += "step"
        case .note, .answer: tag += "answer"
        case .summary: tag += "summary"
        case .research: tag += "research"
        case .question:
            tag += "question"
            let replies = row.record.object("answers")
            estimate = row.record.rows("items").reduce(CGFloat(8)) { total, item in
                let reply = (replies[item.recordID] as? String).map { MarkdownBlock.height($0) + 4 } ?? 0
                return total + MarkdownBlock.height(item.string("title")) + reply + 10
            }
            if row.record.string("run") != row.owner { estimate += 26 }
        case .edits(let turn):
            tag += "edits"
            estimate = 61 + 26 * CGFloat(turn.preview.count + (turn.more > 0 ? 1 : 0))
        case .artifact: tag += "artifact"; estimate = 320; kept = true
        case .error: tag += "error"
        case .wake: tag += "wake"
        case .halt: tag += "halt \(session.runs.count) \(row.record.string("status"))"
        case .header(let disclosure): tag += "header \(disclosure)"; at = 0
        case .tail(let disclosure): tag += "tail \(disclosure)"; at = 0
        case .agent(let agent):
            tag += "agent \(agent.hue) \(row.followsAgent) \(HelixStopButton.available(agent, in: session))"
            tag += " \(agent.status) \(agent.title) \(agent.record.string("summary")) \(String(describing: agent.progress))"
            other = agent.record
            estimate = 56
        case .continued(let agent): tag += "continued \(agent.hue)"; other = agent.record; estimate = 22
        case .returned(let agent): tag += "returned \(agent.hue)"; other = agent.record; estimate = 22
        case .group(let group): tag += "group \(group.kind) \(group.failures) \(group.running) \(group.title)"
        case .command(let operation): tag += "command \(operation.status)"
        }
        if let old, old.tag == tag, Self.same(old.record, row.record), Self.same(old.other, other) { return old }

        let made = Made()
        (made.tag, made.record, made.other, made.pieces) = (tag, row.record, other, old?.pieces)
        switch row.kind {
        case .note, .answer:
            let item = row.record, data = item.object("data")
            let commentary = item.string("kind") == "commentary", streaming = data.flag("streaming")
            if !streaming, old?.record.object("data").flag("streaming") == true { view.finishReveals(in: row.id) }
            let actionsHeight: CGFloat = commentary || streaming ? 0 : 28
            if voiceOver || !native {
                estimate = MarkdownBlock.height(item.string("text")) + actionsHeight + (commentary ? 0 : 4)
                break
            }
            let pieces = made.pieces ?? MarkdownPieces()
            made.pieces = pieces
            let type = type, highlighted = highlighted
            let text = item.string("text"), citations = data.rows("citations")
            let cut = { (blocks: [MarkdownBlock]?) -> [TranscriptPart] in
                let list = pieces.make(text, citations: citations, commentary: commentary, streaming: streaming,
                                       answeredAt: item.answeredAt, type: type, highlighted: highlighted, blocks: blocks)
                return list.enumerated().map { index, piece in
                    let entry = TranscriptEntry(id: row.id + "#" + piece.id, row: row.id,
                                                gap: piece.gap + (index > 0 ? 0 : commentary ? 13 : 17),
                                                content: piece.content, estimate: piece.height)
                    let content: TranscriptPart.Content = switch piece.shown {
                    case .native(let segment): .text(segment)
                    case .code(let code, let gap, let lead): .code(code, gap: gap, lead: lead)
                    case .table(let grid, let gap, let lead): .table(grid, gap: gap, lead: lead)
                    case .hosted(let view): .hosted(view)
                    }
                    return TranscriptPart(entry: entry, inset: row.inset, at: at, streaming: streaming, content: content)
                }
            }
            if let old, old.read == nil, source != nil {
                // The row contains the whole reply so far. Skip queued parses
                // of older prefixes and reject an obsolete result already in flight.
                old.parsing?.cancel()
                made.parts = old.parts
                made.parsing = pieces.read(text, citations: citations, streaming: streaming) { [weak memory, weak made] blocks in
                    guard let memory, let made, memory.rows[row.id] === made else { return }
                    made.parsing = nil
                    let parts = cut(blocks)
                    // Another chat may be open by now. This one still has to be complete.
                    if let owner = memory.owner, owner.memory === memory { owner.show(parts, for: made, row: row.id) } else { made.parts = parts }
                }
            } else if streaming || old != nil && old?.read == nil {
                made.parts = cut(nil)
            } else {
                made.read = { [weak made] in
                    made?.read = nil
                    made?.parts = cut(nil)
                }
                let entry = TranscriptEntry(id: row.id, row: row.id, gap: commentary ? 13 : 17, content: Self.next(),
                                            estimate: MarkdownBlock.height(item.string("text")) + actionsHeight, folded: true)
                made.parts = [TranscriptPart(entry: entry, inset: row.inset, at: at, content: .folded { [weak made] in
                    made?.read?()
                    return made?.parts ?? []
                })]
            }
            return made
        default: break
        }
        // Nested cells include their top gap so the guide runs through it.
        let gap: CGFloat = row.nested ? 0 : row.followsAgent ? 6 : 13
        let entry = TranscriptEntry(id: row.id, row: row.id, gap: gap, content: Self.next(), estimate: estimate + (row.nested ? 8 : 0))
        made.parts = [TranscriptPart(entry: entry, inset: row.inset, kept: kept, at: at, content: .hosted { [weak memory, weak session, weak draft] in
            guard let session, let draft else { return AnyView(EmptyView()) }
            let view = HelixRowView(session: session, draft: draft, row: row, open: open) { memory?.owner?.toggle(row) }
            if row.nested {
                return AnyView(view.padding(.leading, 15).padding(.top, 8).overlay(alignment: .leading) { HelixStepGuide() })
            }
            return AnyView(view)
        })]
        return made
    }

    /// The next text of an answer. A block that needs a SwiftUI tree comes with the
    /// next frame, so that neither takes long.
    private func show(_ next: [TranscriptPart], for made: Made, row: String) {
        let old = Dictionary(made.parts.map { ($0.entry.id, $0) }) { first, _ in first }
        func fresh(_ part: TranscriptPart) -> Bool { old[part.entry.id]?.entry.content != part.entry.content }
        func hosted(_ part: TranscriptPart) -> Bool { if case .hosted = part.content { true } else { false } }
        guard let first = next.firstIndex(where: { fresh($0) && hosted($0) }), first > 0, next[..<first].contains(where: fresh) else {
            made.parts = next
            return redraw(made, row)
        }
        made.parts = Array(next[..<first]) + (old[next[first].entry.id].map { [$0] } ?? [])
        redraw(made, row)
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.008) { [weak self, weak made, weak memory] in
            guard let made, let memory, memory.rows[row] === made else { return }
            made.parts = next
            if let self, self.memory === memory { self.redraw(made, row) }
        }
    }

    /// The parts of one row changed, and nothing around them. The list changes at
    /// most once in a frame of the display; what comes sooner waits for the next.
    private func redraw(_ made: Made, _ row: String) {
        let now = CACurrentMediaTime(), frame = 1 / Double(view.window?.screen?.maximumFramesPerSecond ?? 60)
        guard waiting.isEmpty, now - drawn >= frame else {
            if waiting.isEmpty {
                DispatchQueue.main.asyncAfter(deadline: .now() + max(0, drawn + frame - now)) { [weak self] in
                    guard let self else { return }
                    let rows = self.waiting
                    (self.waiting, self.drawn) = ([:], CACurrentMediaTime())
                    // A row that changed again since comes with its own text.
                    for (row, made) in rows where self.memory?.rows[row] === made { self.draw(made, row) }
                }
            }
            waiting[row] = made
            return
        }
        drawn = now
        draw(made, row)
    }

    private var drawn: CFTimeInterval = 0
    private var waiting: [String: Made] = [:]

    private func draw(_ made: Made, _ row: String) {
        if !dirty, memory?.rows[row] === made, HelixPerf.time("list", { view.show(made.parts, for: row) }) { return }
        dirty = true
        refresh()
    }

    private func button(_ side: String, _ symbol: String, loading: Bool, load: @escaping () async -> Void) -> TranscriptPart {
        let connected = session?.connected == true
        let entry = TranscriptEntry(id: side, row: side, gap: 13,
                                    content: "\(side) \(loading) \(connected)".hashValue, estimate: 28, passing: true)
        return TranscriptPart(entry: entry, content: .hosted {
            AnyView(HelixPageButton(side: side, symbol: symbol, loading: loading, load: load).disabled(loading || !connected))
        })
    }
}

/// Loads the activity before or after what the chat shows.
struct HelixPageButton: View {
    let side: String
    let symbol: String
    let loading: Bool
    let load: () async -> Void

    var body: some View {
        Button {
            Task { await load() }
        } label: {
            HStack(spacing: 6) {
                if loading { ProgressView().controlSize(.mini).accessibilityHidden(true) }
                else { Image(systemName: symbol).accessibilityHidden(true) }
                Text(loading ? "Loading \(side) activity…" : "Show \(side) activity")
            }
            .font(.callout)
            .padding(.horizontal, 12).padding(.vertical, 6)
            .background(Color.helixTint, in: Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("helix.chat.page.\(side)")
        .accessibilityHint("Loads another page while keeping your place.")
        .frame(maxWidth: .infinity)
    }
}

#if HELIX_UI_TESTING
extension Notification.Name { static let helixClickTurn = Notification.Name("helixClickTurn") }
@MainActor final class HelixTurnClick {
    var before: CGFloat?
    var open = false
    var place: () -> CGFloat? = { nil }
}
#endif
