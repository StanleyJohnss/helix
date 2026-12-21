import SwiftUI

/// The card is native SwiftUI and is the only place that sends "approval.decide".
/// Web content has no path to it (see PreviewMessages in Artifacts/WebPreview.swift).
@MainActor struct HelixApproval: View {
    @Environment(\.helixType) private var type
    @ObservedObject var session: HelixSession
    let approval: HelixObject
    @State private var failure: String?

    private var unconfined: Bool { approval.string("class") == "unconfined" }
    private var sending: Bool { session.working.contains(approval.recordID) }
    private var tint: Color { unconfined ? .red : .secondary }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label {
                Text(verbatim: approval.string("title", "Approval needed")).font(type.regular(14).weight(.semibold))
            } icon: {
                Image(systemName: unconfined ? "exclamationmark.triangle.fill" : "arrow.down.circle")
                    .foregroundStyle(unconfined ? Color.red : Color.secondary)
            }
            Text(verbatim: HelixApprovals.explanation(approval))
                .font(.callout)
                .foregroundStyle(unconfined ? Color.red : Color.secondary)
                .fixedSize(horizontal: false, vertical: true)
            let detail = approval.string("detail")
            if !detail.isEmpty {
                // Scrolls instead of truncating, so the exact command is always visible.
                ScrollView(.vertical) {
                    Text(verbatim: detail)
                        .font(.system(size: 12, design: .monospaced))
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(8)
                }
                .frame(maxHeight: 130)
                .fixedSize(horizontal: false, vertical: true)
                .background(.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 6))
            }
            if let failure {
                Label(failure, systemImage: "exclamationmark.circle")
                    .font(.callout).foregroundStyle(.red)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: 8) {
                Button("Deny") { decide("deny") }
                    .keyboardShortcut(.cancelAction)
                Spacer(minLength: 0)
                if HelixApprovals.allowsTask(approval) {
                    Button("Allow for this task") { decide("task") }
                }
                Button("Allow once") { decide("once") }
                    .tint(unconfined ? .red : nil)
            }
            .disabled(sending)
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(unconfined ? Color.red.opacity(0.55) : Color.primary.opacity(0.12)))
        .accessibilityElement(children: .contain)
    }

    private func decide(_ decision: String) {
        failure = nil
        Task {
            do { try await session.decide(approval, decision) }
            catch { failure = error.localizedDescription }
        }
    }
}
