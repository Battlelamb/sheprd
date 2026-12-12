import SwiftUI

// The chat's composer. Now: four separate pieces, + circle, field, mic
// circle, voice circle. A: one capsule holding everything, as ChatGPT
// does. B: a two-row card, the text above, its tools and the agent's model
// below, as Claude's app does. C: Messages, + apart and the send arrow
// inside the field. D: one large morphing button beside a plain field,
// dictation left to the keyboard.
// State 0 is empty; state 1 has two lines typed.

private enum ComposerSample {
    static let typed = "Check how the NX600 detects a lost connection while the Livebox stays up, then"
}

private struct ComposerChrome<Bar: View>: View {
    @ViewBuilder var bar: Bar

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    Text("Make the router fail over when the fibre drops, even if the Livebox stays on.")
                        .padding(14)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(.tint.opacity(0.12), in: .rect(cornerRadius: 18))
                    Text(.init(SampleAnswer.intro))
                    CodeBlock(language: "rust", code: SampleAnswer.code)
                    Text(.init(SampleAnswer.outro))
                }
                .padding(.horizontal, 16)
                .padding(.top, 8)
            }
            .defaultScrollAnchor(.bottom)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .principal) {
                    VStack(spacing: 0) {
                        Text("Router failover").font(.headline)
                        Text("Opus 5.5 · High · Bypass permissions").font(.caption).foregroundStyle(.secondary)
                    }
                }
            }
            .safeAreaBar(edge: .bottom) { bar }
        }
    }
}

/// What is in the field: the placeholder, or the typed lines.
private struct FieldText: View {
    let typing: Bool

    var body: some View {
        if typing {
            Text(ComposerSample.typed).lineLimit(1...5)
                .frame(maxWidth: .infinity, alignment: .leading)
        } else {
            Text("Message Claude").foregroundStyle(.tertiary)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

/// What ships today.
struct ComposerNow: View {
    let state: Int

    var body: some View {
        ComposerChrome {
            HStack(alignment: .bottom, spacing: 10) {
                Button {} label: { Image(systemName: "plus").font(.title3.weight(.medium)).frame(width: 36, height: 36) }
                    .buttonStyle(.glass).buttonBorderShape(.circle)
                FieldText(typing: state == 1)
                    .padding(.horizontal, 16).padding(.vertical, 11)
                    .frame(minHeight: 44)
                    .glassEffect(.regular, in: .rect(cornerRadius: 22))
                Button {} label: { Image(systemName: "mic").frame(width: 36, height: 36) }
                    .buttonStyle(.glass).buttonBorderShape(.circle)
                Button {} label: {
                    Image(systemName: state == 1 ? "arrow.up" : "waveform").font(.body.bold()).frame(width: 36, height: 36)
                }
                .buttonStyle(.glassProminent).buttonBorderShape(.circle)
            }
            .padding(.horizontal, 16).padding(.bottom, 6)
        }
    }
}

/// A: one capsule, + at its start, mic and the voice or send circle at
/// its end.
struct ComposerCapsule: View {
    let state: Int

    var body: some View {
        let typing = state == 1
        ComposerChrome {
            HStack(alignment: .bottom, spacing: 6) {
                Image(systemName: "plus").font(.title3.weight(.regular))
                    .frame(width: 40, height: 40)
                FieldText(typing: typing).padding(.vertical, 9)
                if !typing {
                    Image(systemName: "mic").font(.title3)
                        .foregroundStyle(.secondary)
                        .frame(width: 36, height: 40)
                }
                Image(systemName: typing ? "arrow.up" : "waveform")
                    .font(.body.weight(.bold))
                    .foregroundStyle(.black)
                    .frame(width: 36, height: 36)
                    .background(.white, in: .circle)
                    .padding(.bottom, 2)
            }
            .padding(.leading, 6).padding(.trailing, 6).padding(.vertical, 2)
            .glassEffect(.regular, in: .rect(cornerRadius: typing ? 22 : 26))
            .padding(.horizontal, 16).padding(.bottom, 6)
        }
    }
}

/// B: a card, the text on top and a row of tools under it, with the model
/// and thinking level a tap away.
struct ComposerCard: View {
    let state: Int

    var body: some View {
        let typing = state == 1
        ComposerChrome {
            VStack(alignment: .leading, spacing: 10) {
                FieldText(typing: typing).padding(.horizontal, 6)
                HStack(spacing: 8) {
                    Image(systemName: "plus").font(.body.weight(.medium))
                        .frame(width: 34, height: 34)
                        .overlay(Circle().stroke(.quaternary))
                    HStack(spacing: 4) {
                        Text("Opus 5.5 · High")
                        Image(systemName: "chevron.down").font(.caption2.weight(.bold))
                    }
                    .font(.subheadline).foregroundStyle(.secondary)
                    .padding(.horizontal, 12).frame(height: 34)
                    .overlay(Capsule().stroke(.quaternary))
                    Spacer()
                    Image(systemName: "mic").font(.body).foregroundStyle(.secondary)
                        .frame(width: 34, height: 34)
                    Image(systemName: typing ? "arrow.up" : "waveform")
                        .font(.body.weight(.bold)).foregroundStyle(.white)
                        .frame(width: 34, height: 34)
                        .background(.tint, in: .circle)
                }
            }
            .padding(12)
            .glassEffect(.regular, in: .rect(cornerRadius: 26))
            .padding(.horizontal, 12).padding(.bottom, 6)
        }
    }
}

/// C: Messages. + on its own; the field holds the mic, which gives way to
/// the send arrow once there is text; voice mode beside it while empty.
struct ComposerMessages: View {
    let state: Int

    var body: some View {
        let typing = state == 1
        ComposerChrome {
            HStack(alignment: .bottom, spacing: 8) {
                Button {} label: { Image(systemName: "plus").font(.title3.weight(.medium)).frame(width: 40, height: 40) }
                    .buttonStyle(.glass).buttonBorderShape(.circle)
                HStack(alignment: .bottom, spacing: 6) {
                    FieldText(typing: typing).padding(.vertical, 10)
                    if typing {
                        Image(systemName: "arrow.up").font(.subheadline.weight(.bold)).foregroundStyle(.white)
                            .frame(width: 30, height: 30)
                            .background(.tint, in: .circle)
                            .padding(.bottom, 5)
                    } else {
                        Image(systemName: "mic").foregroundStyle(.secondary)
                            .frame(width: 30, height: 40)
                    }
                }
                .padding(.leading, 14).padding(.trailing, 6)
                .frame(minHeight: 40)
                .glassEffect(.regular, in: .rect(cornerRadius: 20))
                if !typing {
                    Button {} label: { Image(systemName: "waveform").font(.body.bold()).frame(width: 40, height: 40) }
                        .buttonStyle(.glassProminent).buttonBorderShape(.circle)
                }
            }
            .padding(.horizontal, 16).padding(.bottom, 6)
        }
    }
}

/// D: the fewest pieces. + inside the field; one large button beside it
/// that is voice while empty and send once typed; the keyboard's own mic
/// dictates.
struct ComposerMorph: View {
    let state: Int

    var body: some View {
        let typing = state == 1
        ComposerChrome {
            HStack(alignment: .bottom, spacing: 10) {
                HStack(alignment: .bottom, spacing: 4) {
                    Image(systemName: "plus").font(.title3).foregroundStyle(.secondary)
                        .frame(width: 36, height: 48)
                    FieldText(typing: typing).padding(.vertical, 13)
                }
                .padding(.leading, 6).padding(.trailing, 16)
                .frame(minHeight: 48)
                .glassEffect(.regular, in: .rect(cornerRadius: 24))
                Button {} label: {
                    Image(systemName: typing ? "arrow.up" : "waveform")
                        .font(.title3.weight(.bold)).frame(width: 48, height: 48)
                        .contentTransition(.symbolEffect(.replace))
                }
                .buttonStyle(.glassProminent).buttonBorderShape(.circle)
            }
            .padding(.horizontal, 16).padding(.bottom, 6)
        }
    }
}
