import AppKit
import SwiftUI

/// The Mac owns these settings even while the service is stopped.
struct HelixVoicePanel: View {
    @State private var settings = HelixVoicePreferences.current

    var body: some View {
        SettingsGroup("Voice input") {
            SettingsRow("Recognition", detail: settings.engine == .apple
                        ? "Uses the speech model on this Mac. Click the microphone to start or hold it while speaking."
                        : "Use a trusted local whisper-cli. Metal and Core ML depend on your build and model.") {
                Picker("Recognition engine", selection: $settings.engine) {
                    ForEach(HelixVoicePreferences.Engine.allCases, id: \.self) { engine in
                        Text(engine.title).tag(engine)
                    }
                }.labelsHidden()
            }
            if settings.engine == .whisper {
                path("Whisper executable", file: $settings.executable, prompt: "Choose whisper-cli")
                path("Model", file: $settings.model, prompt: "Choose Model")
            }
            SettingsRow("Language", detail: settings.engine == .apple
                        ? "Auto follows your Russian or English keyboard."
                        : "Auto detects speech with a multilingual model.") {
                Picker("Dictation language", selection: $settings.language) {
                    ForEach(HelixVoicePreferences.Language.allCases, id: \.self) { language in
                        Text(language.title).tag(language)
                    }
                }.pickerStyle(.segmented).labelsHidden().frame(width: 144)
            }
        }
        .onChange(of: settings) { _, value in HelixVoicePreferences.current = value }
    }

    private func path(_ name: String, file: Binding<String>, prompt: String) -> some View {
        HStack(spacing: 8) {
            Text(name).fontWeight(.medium)
            TextField(name, text: file, prompt: Text("Choose a local file…"))
                .labelsHidden().textFieldStyle(.roundedBorder)
                .help(file.wrappedValue.isEmpty ? prompt : file.wrappedValue)
            Button("Choose…") {
                let panel = NSOpenPanel()
                panel.canChooseDirectories = false
                panel.prompt = prompt
                let initial = file.wrappedValue.isEmpty ? nil
                    : URL(fileURLWithPath: (file.wrappedValue as NSString).expandingTildeInPath).deletingLastPathComponent()
                panel.directoryURL = initial
                panel.begin { result in
                    if result == .OK, let url = panel.url { file.wrappedValue = url.path }
                }
            }
            .accessibilityLabel(prompt)
        }
    }
}
