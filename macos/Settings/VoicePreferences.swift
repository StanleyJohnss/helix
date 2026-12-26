import Foundation

struct HelixVoicePreferences: Equatable, Sendable {
    enum Engine: String, CaseIterable, Sendable {
        case apple, whisper
        var title: String { self == .apple ? "Apple Speech" : "Local Whisper" }
    }

    enum Language: String, CaseIterable, Sendable {
        case auto, ru, en
        var title: String { self == .auto ? "Auto" : rawValue.uppercased() }

        /// Apple takes one locale per recognition request. A multilingual
        /// Whisper model can instead detect the language from its recording.
        func locale(keyboard: String?, preferred: [String] = Locale.preferredLanguages) -> String {
            switch self {
            case .ru: return "ru-RU"
            case .en: return "en-US"
            case .auto:
                for candidate in [keyboard].compactMap({ $0 }) + preferred {
                    switch Locale(identifier: candidate).language.languageCode?.identifier {
                    case "ru": return "ru-RU"
                    case "en": return "en-US"
                    default: continue
                    }
                }
                return "en-US"
            }
        }
    }

    var engine: Engine = .apple
    var language: Language = .auto
    var executable = ""
    var model = ""

    static var current: Self {
        get {
            #if HELIX_UI_TESTING
            return fixture
            #else
            let defaults = UserDefaults.standard
            return Self(engine: defaults.string(forKey: "VoiceEngine").flatMap(Engine.init) ?? .apple,
                        language: defaults.string(forKey: "VoiceLanguage").flatMap(Language.init) ?? .auto,
                        executable: defaults.string(forKey: "VoiceCLI") ?? "",
                        model: defaults.string(forKey: "VoiceModel") ?? "")
            #endif
        }
        set {
            #if HELIX_UI_TESTING
            fixture = newValue
            #else
            let defaults = UserDefaults.standard
            defaults.set(newValue.engine.rawValue, forKey: "VoiceEngine")
            defaults.set(newValue.language.rawValue, forKey: "VoiceLanguage")
            defaults.set(newValue.executable, forKey: "VoiceCLI")
            defaults.set(newValue.model, forKey: "VoiceModel")
            #endif
        }
    }

    #if HELIX_UI_TESTING
    private static var fixture = Self()
    #endif
}
