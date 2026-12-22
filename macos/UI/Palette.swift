import SwiftUI

/// The app's color tokens, read from the chosen theme.
extension Color {
    static var helixCanvas: Color { HelixStyle.current.colors.canvas }
    static var helixSidebar: Color { HelixStyle.current.colors.sidebar }
    static var helixSurface: Color { HelixStyle.current.colors.surface }
    static var helixPopover: Color { HelixStyle.current.colors.popover }
    static var helixWell: Color { HelixStyle.current.colors.well }
    static var helixConversation: Color { HelixStyle.current.colors.ink }
    static var helixOutput: Color { HelixStyle.current.colors.output }
    static var helixMuted: Color { HelixStyle.current.colors.muted }
    static var helixFaint: Color { HelixStyle.current.colors.faint }
    static var helixLine: Color { HelixStyle.current.colors.line }
    static var helixFrame: Color { HelixStyle.current.colors.frame }
    static var helixComposerLine: Color { HelixStyle.current.colors.composerLine }
    static var helixHover: Color { HelixStyle.current.colors.hover }
    static var helixPress: Color { HelixStyle.current.colors.press }
    static var helixSelection: Color { HelixStyle.current.colors.selection }
    static var helixTint: Color { HelixStyle.current.colors.tint }
    static var helixRowSelection: Color { HelixStyle.current.colors.rowSelection }
    static var helixRowSelectionInk: Color { HelixStyle.current.colors.rowSelectionInk }
    static var helixRowSelectionMark: Color { HelixStyle.current.colors.rowSelectionMark }
    static var helixBubble: Color { HelixStyle.current.colors.bubble }
    static var helixSend: Color { HelixStyle.current.colors.send }
    static var helixSendInk: Color { HelixStyle.current.colors.sendInk }
    static var helixKnob: Color { HelixStyle.current.colors.knob }
    static var helixMint: Color { HelixStyle.current.colors.mint }
    static var helixAzure: Color { HelixStyle.current.colors.azure }
    static var helixIris: Color { HelixStyle.current.colors.iris }
    static var helixRose: Color { HelixStyle.current.colors.rose }
    static var helixMoss: Color { HelixStyle.current.colors.moss }
    static var helixMachine: Color { HelixStyle.current.colors.machine }
    static var helixBad: Color { HelixStyle.current.colors.bad }
    static var helixAmber: Color { HelixStyle.current.colors.amber }
    static var helixAccentText: Color { HelixStyle.current.colors.accentText }
    static var helixSwitch: Color { HelixStyle.current.colors.toggle }
    static var helixComposer: Color { helixSurface }
    static var helixProjectStrip: Color { helixSidebar }
    static var helixControl: Color { helixMuted }
    static var helixPlaceholder: Color { helixMuted }
    static var helixChipText: Color { helixOutput }
    static var helixPanel: Color { helixTint }
    static var helixPanelLine: Color { helixLine }
    static var helixGuide: Color { helixLine }
    static var helixChip: Color { helixTint }
    static var helixPersistent: Color { helixIris }
}
