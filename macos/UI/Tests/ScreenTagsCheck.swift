import Foundation

@main enum ScreenTagsCheck {
    static func main() {
        // An earlier paste failed after the next one was already numbered.
        // UTF-16 offsets must survive a tag shrinking from two digits to one.
        let text = "👩🏽‍💻 例 [Screen 1] и [Screen 2] [Screen 10] [Screen 0] [Screen 11]"
        let edited = HelixScreenTags.removing(1, from: text, count: 10)
        precondition(edited == "👩🏽‍💻 例  и [Screen 1] [Screen 9] [Screen 0] [Screen 11]")

        // File paths include documents. A reserved paste and an existing
        // image each occupy a position in the receiving draft.
        let restored = HelixScreenTags.retracted(
            "Сравни [Screen 2] и [Screen 1]", paths: ["a.png", "readme.txt", "b.png"],
            screens: [nil, "b.png", "other.png", "a.png"])
        precondition(restored == "Сравни [Screen 2] и [Screen 4]")
        print("Screen references survived paste removal and follow-up retraction.")
    }
}
