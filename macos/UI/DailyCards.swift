import Foundation

/// One bundled page of the daily pad. Every claim has the page it was checked
/// against. Update the source together with the text.
struct HelixDailyCard: Identifiable {
    enum Page {
        /// A fact with a pencil sketch.
        case sketch(String)
        /// A fact with a large figure on graph paper.
        case figure(String)
        /// A tip drawn as one line in the colors of the logo.
        case line(String)
        /// A phrase to paste into a chat.
        case phrase
        /// A tip that Astra wrote from the user's own chats.
        case personal
    }

    struct Source {
        let name: String
        let url: URL
    }

    let id: String
    let page: Page
    let label: String
    let title: String
    let text: String
    var source: Source?

    var isPhrase: Bool { if case .phrase = page { true } else { false } }
    var isPersonal: Bool { if case .personal = page { true } else { false } }
    var spoken: String {
        let words = "\(label). \(title). \(text)"
        guard case .figure(let number) = page, !words.contains(number) else { return words }
        return words + " \(number)."
    }

    /// The tip as a page of the pad. An envelope, because it is addressed to one person.
    static func personal(title: String, text: String) -> Self {
        Self(id: "personal", page: .personal, label: "From Astra, about your chats", title: title, text: text)
    }

    static let envelope = "M14 78 L14 24 L86 24 L86 78 L14 78 M14 24 C28 38 40 48 45 52 C48 55 52 55 55 52 C60 48 72 38 86 24 M14 78 L36 54 M86 78 L64 54"

    private static func source(_ name: String, _ address: String) -> Source? {
        URL(string: address).map { Source(name: name, url: $0) }
    }

    private static func fact(_ id: String, _ year: String, _ page: Page, _ title: String, _ text: String,
                             _ name: String, _ address: String) -> HelixDailyCard {
        HelixDailyCard(id: id, page: page, label: "Fact, \(year)", title: title, text: text, source: source(name, address))
    }

    private static func tip(_ id: String, _ sketch: String, _ title: String, _ text: String,
                            _ name: String, _ address: String) -> HelixDailyCard {
        HelixDailyCard(id: id, page: .line(sketch), label: "Tip", title: title, text: text, source: source(name, address))
    }

    private static func phrase(_ id: String, _ title: String, _ text: String) -> HelixDailyCard {
        HelixDailyCard(id: id, page: .phrase, label: "Phrase to try", title: title, text: text)
    }

    static let all: [HelixDailyCard] = [
        fact("maze", "1950", .sketch(Sketch.maze), "The clever part was the floor",
             "Claude Shannon’s mouse learned its way through a maze. Its “brain” was a set of telephone relays under the floor.",
             "MIT Technology Review", "https://www.technologyreview.com/2018/12/19/138508/mighty-mouse/"),
        tip("finish", Sketch.flag, "Say what done looks like",
            "Name the result you would accept: a file, a format, a test that passes. Then Helix can check its own work.",
            "Claude Code docs", "https://code.claude.com/docs/en/best-practices"),
        fact("menace", "1961", .figure("304"), "A computer made of matchboxes",
             "Donald Michie filled 304 matchboxes with colored beads. Together they learned to play noughts and crosses.",
             "Matthew Scroggs", "https://www.mscroggs.co.uk/blog/19"),
        phrase("questions", "Before a big task",
               "Before you start, ask me the questions whose answers would change your plan."),
        fact("moth", "1947", .sketch(Sketch.moth), "The bug in the logbook",
             "Harvard engineers taped a moth into their log as the “first actual case of bug being found.” The word was older.",
             "Smithsonian", "https://web.archive.org/web/2021/https://americanhistory.si.edu/collections/search/object/nmah_334663"),
        tip("edges", Sketch.sandwich, "Mind the middle",
            "In a long input, models often use the start and the end best. Keep the key instruction out of the filling.",
            "Liu et al., 2023", "https://arxiv.org/abs/2307.03172"),
        fact("move37", "2016", .figure("37"), "The move nobody expected",
             "AlphaGo put the odds of a human playing move 37 at one in 10,000. It played it, and won the game.",
             "Google Arts & Culture", "https://artsandculture.google.com/story/kQXBk0X1qEe5KA"),
        phrase("assumptions", "When an answer looks too smooth",
               "List the assumptions you made. Which one are you least sure about, and how could we check it?"),
        fact("eliza", "1966", .sketch(Sketch.door), "Could you leave the room?",
             "Joseph Weizenbaum’s secretary asked him to step out after a few exchanges with ELIZA, his simple chat program.",
             "ELIZA Archaeology", "https://sites.google.com/view/elizaarchaeology/blog/3-weizenbaums-secretary"),
        tip("neutral", Sketch.scales, "Hide your favorite",
            "Models can lean toward the opinion you state. Ask “Which is better, and why?” before you say what you think.",
            "Sharma et al., 2023", "https://arxiv.org/abs/2310.13548"),
        fact("turing", "1950", .figure("105621"), "Turing’s machine got it wrong",
             "Asked for 34957 + 70764, the imagined machine in his paper thinks for 30 seconds and misses by 100. Try it.",
             "Turing, 1950", "https://courses.cs.umbc.edu/471/papers/turing.pdf"),
        phrase("options", "Before you commit to one way",
               "Give me three different approaches with their trade-offs. Recommend one. Don’t build anything yet."),
        fact("hans", "1907", .sketch(Sketch.shoe), "The horse that read the room",
             "Clever Hans seemed to do sums. He was following tiny movements his questioners did not know they made.",
             "Pfungst, Clever Hans", "https://www.gutenberg.org/ebooks/33936"),
        tip("letters", Sketch.berry, "Let it count with code",
            "Letters inside words are a known weak spot of language models. Ask for a short script to count them.",
            "Shin & Kaneko, 2024", "https://arxiv.org/abs/2405.11357"),
        fact("transformer", "2017", .figure("12 h"), "Half a day of training",
             "The first base Transformers trained for 12 hours on 8 GPUs. The paper: “Attention Is All You Need.”",
             "Vaswani et al., 2017", "https://arxiv.org/abs/1706.03762"),
        phrase("example", "When the format matters",
               "Here is an example of what I want. Match its structure and tone, not its content:"),
        fact("robot", "1920", .sketch(Sketch.robot), "Robots began on stage",
             "The word comes from Karel Čapek’s play R.U.R. His brother Josef suggested it, from the Czech for forced labor.",
             "SF Dictionary", "https://sfdictionary.com/view/1648/robot"),
        tip("fresh", Sketch.page, "New topic, new chat",
            "Irrelevant details can pull answers off course. A fresh chat starts with only what matters now.",
            "Shi et al., 2023", "https://arxiv.org/abs/2302.00093"),
        fact("toronto", "2011", .figure("?????"), "What is Toronto?????",
             "Watson beat two Jeopardy! champions, yet gave that answer in the category U.S. Cities. It was Chicago.",
             "IBM", "https://www.ibm.com/history/watson-jeopardy"),
        phrase("unknown", "When facts matter",
               "If you can’t find it, say so. Mark anything you inferred instead of read."),
        fact("cat", "2012", .sketch(Sketch.cat), "It found cats by itself",
             "Google showed a network frames from 10 million YouTube videos, with no labels. One part learned to spot cats.",
             "Le et al., 2012", "https://arxiv.org/abs/1112.6209"),
        tip("positive", Sketch.sign, "Point the way",
            "Say what to do instead of what to avoid. “Write in short paragraphs” says more than “no long blocks.”",
            "Anthropic docs", "https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/claude-prompting-best-practices"),
        fact("lovelace", "1843", .figure("1843"), "A composer without hands",
             "Ada Lovelace wrote that an engine might compose music, if the rules of harmony could be put in its terms.",
             "Notes on the Engine", "https://www.fourmilab.ch/babbage/sketch.html"),
        phrase("premortem", "Before you ship it",
               "Assume this failed a month from now. What are the three most likely reasons, and what would catch each one early?"),
        fact("breath", "2023", .figure("80.2%"), "Take a deep breath",
             "An AI-written prompt opens with that line. PaLM 2 got 80.2% in math with it, 71.8% with “think step by step.”",
             "Yang et al., 2023", "https://arxiv.org/abs/2309.03409"),
        tip("interview", Sketch.checks, "Let it interview you",
            "For a big task, have the model ask about what you have not decided yet. Answer the list, then start.",
            "Claude Code docs", "https://code.claude.com/docs/en/best-practices"),
        fact("deepblue", "1997", .figure("200M"), "Chess at full speed",
             "Deep Blue could weigh 200 million positions a second when it beat world champion Garry Kasparov.",
             "IBM", "https://www.ibm.com/history/deep-blue"),
        phrase("review", "When you want an honest review",
               "Review this as if someone else wrote it. Start with the biggest problem and quote the exact line."),
        fact("summer", "1955", .figure("10 × 2"), "AI’s first summer project",
             "Ten people, two months. The proposal hoped for “a significant advance” on at least one of AI’s problems.",
             "Dartmouth proposal", "http://jmc.stanford.edu/articles/dartmouth/dartmouth.pdf"),
        tip("quotes", Sketch.lens, "Ask for the exact words",
            "For long documents, ask the model to pull out the relevant quotes first, then answer from them.",
            "Anthropic docs", "https://platform.claude.com/docs/en/test-and-evaluate/strengthen-guardrails/reduce-hallucinations")
    ]
}

/// Drawings on a 100 × 96 grid, read by `HelixPen`.
private enum Sketch {
    static let maze = "M2 90H98V8H14V72H80V26H32V54H46M46 54C46 46 53 41 60 43C64 44 68 48 69 51C66 54 62 54 58 54H46M46 54C39 54 42 61 48 59C54 57 57 62 53 65M59 43C59 37 66 37 65 42M64 49V49.1"
    static let moth = "M50 84C44 70 44 52 50 36C56 52 56 70 50 84M50 40C38 18 16 12 6 22C4 38 18 50 46 54C28 52 18 66 20 76C32 82 44 70 47 56M50 40C62 18 84 12 94 22C96 38 82 50 54 54C72 52 82 66 80 76C68 82 56 70 53 56M50 36C47 26 42 18 34 14M50 36C53 26 58 18 66 14"
    static let door = "M4 86H96M24 86V8H76V86M24 8L58 18V94L24 86M50 54V58"
    static let shoe = "M24 88H38C24 56 28 26 50 26C72 26 76 56 62 88H76C96 50 90 8 50 8C10 8 4 50 24 88M20 56V56.1M22 36V36.1M34 22V22.1M66 22V22.1M78 36V36.1M80 56V56.1"
    static let robot = "M20 36H80V80H20V36M50 36V20M50 20C44 20 44 11 50 11C56 11 56 20 50 20M20 50H11V64H20M80 50H89V64H80M38 58C31 58 31 48 38 48C45 48 45 58 38 58M62 58C55 58 55 48 62 48C69 48 69 58 62 58M36 69H64M43 66V72M50 66V72M57 66V72"
    static let cat = "M18 86C8 62 10 36 14 12L36 27C45 24 55 24 64 27L86 12C90 36 92 62 82 86M36 46V52M64 46V52M46 60H54L50 65V70C48 75 41 75 40 71M50 70C52 75 59 75 60 71M28 62L6 58M28 69L7 73M72 62L94 58M72 69L93 73"
    static let flag = "M4 82C20 82 24 60 38 60C52 60 54 74 66 74C78 74 80 44 80 12C72 6 64 16 52 11C56 18 56 25 52 33C64 38 72 29 80 34"
    static let berry = "M50 28C34 18 16 26 18 46C20 66 40 86 50 90C60 86 80 66 82 46C84 26 66 18 50 28M50 28C42 30 34 28 28 20C36 16 44 18 50 26C48 16 52 8 60 4M50 28C58 30 66 28 72 20C64 16 56 18 50 26M34 44V49M50 42V47M66 44V49M42 58V63M58 58V63M50 72V77"
    static let sandwich = "M12 42C12 14 88 14 88 42H12M6 51C13 60 20 60 27 51C34 60 43 60 50 51C57 60 66 60 73 51C80 60 87 60 94 51M12 66H88V72C88 80 84 82 78 82H22C16 82 12 80 12 72V66M36 28V28.1M50 25V25.1M64 30V30.1"
    static let scales = "M50 10V86M32 86H68M18 26H82M18 26L6 56H30L18 26M82 26L70 56H94L82 26M6 56C8 68 28 68 30 56M70 56C72 68 92 68 94 56"
    static let lens = "M42 74C2 74 2 12 42 12C82 12 82 74 42 74M66 64L92 90M26 34H58M26 44H52M26 54H46"
    static let page = "M22 8H60L80 28V90H22V8M60 8V28H80M51 44V72M37 58H65"
    static let checks = "M8 20L16 28L30 10M44 20H92M8 50L16 58L30 40M44 50H80M8 80L16 88L30 70M44 80H88"
    static let sign = "M44 92V12M44 18H80L94 31L80 44H44M44 54H20L8 65L20 76H44M30 92H60"
}

/// The bundled pages in random order. Each one comes up once before any repeats,
/// also across launches when `rest` is saved.
struct HelixDailyDeck {
    /// Page IDs that have not been on top in this round.
    private(set) var rest: [String]

    init(_ saved: [String] = []) { rest = saved }

    mutating func draw(after last: String? = nil) -> HelixDailyCard {
        // An update may have removed a page that was saved.
        while let id = rest.popLast() {
            if id != last, let card = HelixDailyCard.all.first(where: { $0.id == id }) { return card }
        }
        rest = HelixDailyCard.all.map(\.id).shuffled()
        // A new round must not open with the page that has just been on top.
        if rest.last == last { rest.swapAt(0, rest.count - 1) }
        let id = rest.removeLast()
        return HelixDailyCard.all.first { $0.id == id }!
    }
}
