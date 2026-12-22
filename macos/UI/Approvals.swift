import SwiftUI

/// The card is native SwiftUI and is the only place that sends "approval.decide".
/// Web content has no path to it (see PreviewMessages in Artifacts/WebPreview.swift).
@MainActor struct HelixApproval: View {
    @Environment(\.helixType) private var type
    @ObservedObject var session: HelixSession
    let approval: HelixObject
    @State private var failure: String?

    private var sending: Bool { session.working.contains(approval.recordID) }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label {
                Text(verbatim: approval.string("title", "Approval needed")).font(type.regular(14).weight(.semibold))
            } icon: {
                HelixStrand(state: .ask)
            }
            Text(verbatim: HelixApprovals.explanation(approval))
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            let detail = approval.string("detail")
            if !detail.isEmpty {
                // Scrolls instead of truncating, so every package is visible.
                ScrollView(.vertical) {
                    Text(verbatim: detail)
                        .font(.system(size: 12, design: .monospaced))
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(8)
                }
                .frame(maxHeight: 130)
                .fixedSize(horizontal: false, vertical: true)
                .background(Color.helixSurface, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            }
            if let failure {
                Label(failure, systemImage: "exclamationmark.circle")
                    .font(.callout).foregroundStyle(Color.helixBad)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: 8) {
                Button("Deny") { decide("deny") }.buttonStyle(HelixSoftButtonStyle())
                Spacer(minLength: 0)
                if HelixApprovals.allowsTask(approval) {
                    Button("Allow for this task") { decide("task") }.buttonStyle(HelixSoftButtonStyle())
                }
                Button("Allow once") { decide("once") }.buttonStyle(.helixPrimary)
            }
            .disabled(sending)
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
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
