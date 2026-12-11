import SwiftUI

/// The chat's text size, in points: one number the transcript derives every text style
/// from (messages, thinking, Markdown headings, code), so a reader can make the
/// conversation larger without the sidebar and controls growing with it.
///
/// Stored in UserDefaults under `key`; changed from View ▸ Bigger/Smaller/Actual Size
/// (⌘= ⌘- ⌘0) and from Settings ▸ Chat.
enum ChatTextSize {
    static let key = "chatTextSize"
    /// macOS body text.
    static let standard: Double = 13
    static let range: ClosedRange<Double> = 10...24
    static let step: Double = 1

    static func clamped(_ size: Double) -> Double {
        min(max(size, range.lowerBound), range.upperBound)
    }
}

private struct ChatTextSizeKey: EnvironmentKey {
    static let defaultValue = CGFloat(ChatTextSize.standard)
}

extension EnvironmentValues {
    /// The transcript's base text size; set once on the transcript by `TranscriptView`.
    var chatTextSize: CGFloat {
        get { self[ChatTextSizeKey.self] }
        set { self[ChatTextSizeKey.self] = newValue }
    }
}

/// View menu items for the chat text size.
struct ChatTextSizeCommands: Commands {
    @AppStorage(ChatTextSize.key) private var size = ChatTextSize.standard

    var body: some Commands {
        CommandGroup(after: .toolbar) {
            Divider()
            Button("Bigger Text") { size = ChatTextSize.clamped(size + ChatTextSize.step) }
                .keyboardShortcut("=", modifiers: .command)
                .disabled(size >= ChatTextSize.range.upperBound)
            Button("Smaller Text") { size = ChatTextSize.clamped(size - ChatTextSize.step) }
                .keyboardShortcut("-", modifiers: .command)
                .disabled(size <= ChatTextSize.range.lowerBound)
            Button("Actual Size") { size = ChatTextSize.standard }
                .keyboardShortcut("0", modifiers: .command)
                .disabled(size == ChatTextSize.standard)
            Divider()
        }
    }
}
