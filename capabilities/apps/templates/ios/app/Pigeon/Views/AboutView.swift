import SwiftUI

/// What the app is: its icon, name, version and build. The whole of an app without sign-in, and
/// the head of the sign-in and settings screens of one with it. It makes no network call.
struct AboutView: View {
    let settings: AppSettings

    var body: some View {
        Centred {
            AppMark(settings: settings)
        }
    }
}

/// The app's icon with its name, version and build, read out as one thing.
struct AppMark: View {
    let settings: AppSettings
    /// The icon grows with the text, up to a size that leaves room for the name.
    @ScaledMetric(relativeTo: .largeTitle) private var scaled: CGFloat = 112

    private var side: CGFloat { min(scaled, 176) }

    var body: some View {
        VStack(spacing: Tokens.spacingL) {
            Image("Mark")
                .resizable()
                .interpolation(.high)
                .frame(width: side, height: side)
                .clipShape(shape)
                .overlay(shape.strokeBorder(Color.primary.opacity(0.08), lineWidth: 1))
                .shadow(color: Color.black.opacity(0.16), radius: 18, y: 10)
            VStack(spacing: Tokens.spacingS) {
                Text(verbatim: settings.name)
                    .font(.largeTitle.bold())
                    .foregroundStyle(Tokens.ink)
                Text(verbatim: "Version \(settings.version) (\(settings.build))")
                    .font(.subheadline)
                    .monospacedDigit()
                    .foregroundStyle(Tokens.muted)
            }
            .multilineTextAlignment(.center)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(
            Text(verbatim: "\(settings.name), version \(settings.version), build \(settings.build)")
        )
        .accessibilityAddTraits(.isHeader)
    }

    /// The home screen's icon shape.
    private var shape: RoundedRectangle {
        RoundedRectangle(cornerRadius: side * 0.2237, style: .continuous)
    }
}

/// Content in the middle of the screen, over the app's background; it scrolls once large text
/// makes it taller than the screen.
struct Centred<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View {
        GeometryReader { screen in
            ScrollView {
                content
                    .padding(Tokens.spacingL)
                    .frame(maxWidth: 520)
                    .frame(maxWidth: .infinity, minHeight: screen.size.height)
            }
            .scrollBounceBehavior(.basedOnSize)
        }
        .background {
            Tokens.background
                .overlay(
                    LinearGradient(
                        colors: [Color.accentColor.opacity(0.14), Color.accentColor.opacity(0)],
                        startPoint: .top, endPoint: .center)
                )
                .ignoresSafeArea()
        }
    }
}

#Preview {
    AboutView(settings: .bundled)
}
