import SwiftUI
import UIKit

/// The hand-written half of the theme: the generated `ParlaTokens.swift` holds
/// every value, this file only turns them into SwiftUI.
/// Text at a token size that still follows Dynamic Type.
private struct ParlaFont: ViewModifier {
    @ScaledMetric private var size: CGFloat
    private let weight: Font.Weight
    private let design: Font.Design

    init(size: CGFloat, weight: Font.Weight, relativeTo style: Font.TextStyle, design: Font.Design) {
        _size = ScaledMetric(wrappedValue: size, relativeTo: style)
        self.weight = weight
        self.design = design
    }

    func body(content: Content) -> some View {
        content.font(.system(size: size, weight: weight, design: design))
    }
}

extension View {
    func parlaFont(
        _ size: CGFloat,
        _ weight: Font.Weight = .regular,
        relativeTo style: Font.TextStyle = .body,
        design: Font.Design = .default
    ) -> some View {
        modifier(ParlaFont(size: size, weight: weight, relativeTo: style, design: design))
    }

    /// The Liquid Glass surface on iOS 26 and later, tinted when asked to; a
    /// solid fill (the tint, or a raised surface) below 26.
    @ViewBuilder
    func parlaGlass<S: InsettableShape>(in shape: S, tint: Color? = nil) -> some View {
        if #available(iOS 26, *) {
            if let tint {
                self.glassEffect(.regular.tint(tint).interactive(), in: shape)
            } else {
                self.glassEffect(.regular.interactive(), in: shape)
            }
        } else if let tint {
            self.background(tint, in: shape)
        } else {
            self.background(.regularMaterial, in: shape)
                .overlay(shape.strokeBorder(ParlaTokens.borderDefault, lineWidth: ParlaTokens.mobileBorderWidth))
        }
    }

    /// Drops the soft blur iOS 26 draws at the top of a scroll view, which
    /// shows as a thin line under the status bar on our flat screens.
    @ViewBuilder
    func parlaNoTopScrollEdge() -> some View {
        if #available(iOS 26, *) {
            self.scrollEdgeEffectHidden(true, for: .top)
        } else {
            self
        }
    }

    /// Scrolls (and bounces) only when the content overflows.
    @ViewBuilder
    func parlaBounceOnOverflow() -> some View {
        if #available(iOS 16.4, *) {
            self.scrollBounceBehavior(.basedOnSize)
        } else {
            self
        }
    }
}
