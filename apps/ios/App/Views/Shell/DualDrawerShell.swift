import SwiftUI

/// Shared left/right drawer shell ported from dsh-ios `SessionListView` drawer math
/// (UI_DESIGN_SPEC §5.1). One container for both sides; right mirrors left.
struct DualDrawerShell<Left: View, Main: View, Right: View>: View {
    @Binding var leftOpen: Bool
    @Binding var rightOpen: Bool
    var leftPinned: Bool = false
    var rightPinned: Bool = false
    var drawerWidth: CGFloat = 320
    var edgeActivationWidth: CGFloat = 24

    @ViewBuilder var left: () -> Left
    @ViewBuilder var main: () -> Main
    @ViewBuilder var right: () -> Right

    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.verticalSizeClass) private var verticalSizeClass
    @State private var leftDragOffset: CGFloat = 0
    @State private var rightDragOffset: CGFloat = 0

    private var spring: Animation { .spring(response: 0.42, dampingFraction: 0.9) }

    private var expandedCornerRadius: CGFloat {
        horizontalSizeClass == .regular && verticalSizeClass == .regular ? 28 : 44
    }

    private var leftProgress: CGFloat {
        if leftPinned { return 1 }
        let resting: CGFloat = leftOpen ? 1 : 0
        return min(max(resting + leftDragOffset / drawerWidth, 0), 1)
    }

    private var rightProgress: CGFloat {
        if rightPinned { return 1 }
        let resting: CGFloat = rightOpen ? 1 : 0
        // rightDragOffset is negative while opening from the right edge
        return min(max(resting - rightDragOffset / drawerWidth, 0), 1)
    }

    private var mainCornerRadius: CGFloat {
        // Pinned left already uses a persistent column; only grow radius for overlay motion.
        let overlayProgress: CGFloat = {
            if leftPinned && rightPinned { return 0 }
            if leftPinned { return rightProgress }
            if rightPinned { return leftProgress }
            return max(leftProgress, rightProgress)
        }()
        return expandedCornerRadius * overlayProgress
    }

    private var overlayMainOffsetX: CGFloat {
        let leftContribution: CGFloat = leftPinned ? 0 : drawerWidth * leftProgress
        let rightContribution: CGFloat = rightPinned ? 0 : drawerWidth * rightProgress
        return leftContribution - rightContribution
    }

    private var shadowOpacity: Double {
        let progress: CGFloat = {
            if leftPinned { return rightProgress }
            if rightPinned { return leftProgress }
            return max(leftProgress, rightProgress)
        }()
        return 0.2 * Double(progress)
    }

    private var shadowX: CGFloat {
        if leftPinned {
            return 10 * rightProgress
        }
        if rightPinned {
            return -10 * leftProgress
        }
        return leftProgress >= rightProgress ? -10 * leftProgress : 10 * rightProgress
    }

    var body: some View {
        Group {
            if leftPinned || rightPinned {
                pinnedBody
            } else {
                overlayBody
            }
        }
    }

    /// Wide layout: pinned column(s) + overlay reveal for the unpinned side.
    private var pinnedBody: some View {
        HStack(spacing: 0) {
            if leftPinned {
                leftPanel
                    .frame(width: drawerWidth)
            }

            GeometryReader { geo in
                ZStack {
                    Color(uiColor: .systemBackground)

                    // Omit fully closed underlays so they aren't in the a11y tree
                    // (opacity:0 alone still failed XCTest contrast audit).
                    if !leftPinned, leftProgress > 0.01 {
                        underlayLeft
                    }
                    if !rightPinned, rightProgress > 0.01 {
                        underlayRight
                    }

                    mainSurface
                        .offset(x: overlayMainOffsetX)
                        .zIndex(1)
                }
                .simultaneousGesture(drawerGesture(totalWidth: geo.size.width, leftEdgeActive: !leftPinned))
            }
            .frame(maxWidth: .infinity)

            if rightPinned {
                rightPanel
                    .frame(width: drawerWidth)
            }
        }
        .background(Color(uiColor: .systemBackground).ignoresSafeArea())
    }

    private var overlayBody: some View {
        GeometryReader { geo in
            ZStack {
                Color(uiColor: .systemBackground)
                    .ignoresSafeArea()

                if leftProgress > 0.01 {
                    underlayLeft
                }
                if rightProgress > 0.01 {
                    underlayRight
                }

                mainSurface
                    .offset(x: overlayMainOffsetX)
                    .zIndex(1)
            }
            .simultaneousGesture(drawerGesture(totalWidth: geo.size.width, leftEdgeActive: true))
        }
    }

    /// Only show the left underlay while that side is revealing — otherwise the
    /// trailing right underlay would paint over it in the overlap band.
    private var underlayLeft: some View {
        leftPanel
            .frame(width: drawerWidth)
            .frame(maxHeight: .infinity)
            .frame(maxWidth: .infinity, alignment: .leading)
            .opacity(effectiveLeftUnderlayOpacity)
            .allowsHitTesting(leftOpen || leftProgress > 0.05)
            .accessibilityHidden(effectiveLeftUnderlayOpacity < 0.5)
            .zIndex(0)
    }

    private var underlayRight: some View {
        rightPanel
            .frame(width: drawerWidth)
            .frame(maxHeight: .infinity)
            .frame(maxWidth: .infinity, alignment: .trailing)
            .opacity(effectiveRightUnderlayOpacity)
            .allowsHitTesting(rightOpen || rightProgress > 0.05)
            .accessibilityHidden(effectiveRightUnderlayOpacity < 0.5)
            .zIndex(0)
    }

    private var effectiveLeftUnderlayOpacity: Double {
        // Hide completely when the opposite overlay owns the reveal so ZStack
        // overlap cannot flash the empty right/left panel through the gap.
        if rightProgress > 0.01 && leftProgress < 0.01 { return 0 }
        return leftProgress > 0.01 ? 1 : 0
    }

    private var effectiveRightUnderlayOpacity: Double {
        if leftProgress > 0.01 && rightProgress < 0.01 { return 0 }
        return rightProgress > 0.01 ? 1 : 0
    }

    private var leftPanel: some View {
        ZStack {
            UnevenRoundedRectangle(
                topLeadingRadius: 0,
                bottomLeadingRadius: 0,
                bottomTrailingRadius: expandedCornerRadius,
                topTrailingRadius: expandedCornerRadius,
                style: .continuous
            )
            .fill(Color(uiColor: .systemBackground))
            .ignoresSafeArea(.container, edges: .vertical)

            left()
        }
    }

    private var rightPanel: some View {
        ZStack {
            UnevenRoundedRectangle(
                topLeadingRadius: expandedCornerRadius,
                bottomLeadingRadius: expandedCornerRadius,
                bottomTrailingRadius: 0,
                topTrailingRadius: 0,
                style: .continuous
            )
            .fill(Color(uiColor: .systemBackground))
            .ignoresSafeArea(.container, edges: .vertical)

            right()
        }
    }

    private var mainSurface: some View {
        ZStack {
            RoundedRectangle(cornerRadius: mainCornerRadius, style: .continuous)
                .fill(Color(uiColor: .systemBackground))
                .compositingGroup()
                .shadow(color: .black.opacity(shadowOpacity), radius: 24, x: shadowX, y: 0)
                .ignoresSafeArea([.container, .keyboard], edges: .vertical)

            main()
                .compositingGroup()
                .clipShape(RoundedRectangle(cornerRadius: mainCornerRadius, style: .continuous))
        }
    }

    private func drawerGesture(totalWidth: CGFloat, leftEdgeActive: Bool) -> some Gesture {
        DragGesture(minimumDistance: 10, coordinateSpace: .local)
            .onChanged { value in
                guard abs(value.translation.width) > abs(value.translation.height) else { return }
                let x = value.startLocation.x

                if leftOpen && !leftPinned {
                    leftDragOffset = max(-drawerWidth, min(0, value.translation.width))
                    return
                }
                if rightOpen && !rightPinned {
                    rightDragOffset = max(0, min(drawerWidth, value.translation.width))
                    return
                }
                if leftEdgeActive && !leftPinned && x <= edgeActivationWidth {
                    leftDragOffset = min(drawerWidth, max(0, value.translation.width))
                } else if !rightPinned && x >= totalWidth - edgeActivationWidth {
                    rightDragOffset = max(-drawerWidth, min(0, value.translation.width))
                }
            }
            .onEnded { value in
                guard abs(value.translation.width) > abs(value.translation.height) else {
                    withAnimation(spring) {
                        leftDragOffset = 0
                        rightDragOffset = 0
                    }
                    return
                }

                let projected = value.predictedEndTranslation.width
                let x = value.startLocation.x

                withAnimation(spring) {
                    if leftOpen && !leftPinned {
                        let closing = min(value.translation.width, projected)
                        leftOpen = closing > -drawerWidth * 0.35
                    } else if rightOpen && !rightPinned {
                        let closing = max(value.translation.width, projected)
                        rightOpen = closing < drawerWidth * 0.35
                    } else if leftEdgeActive && !leftPinned && x <= edgeActivationWidth {
                        let opening = max(value.translation.width, projected)
                        leftOpen = opening >= drawerWidth * 0.35
                        if leftOpen { rightOpen = false }
                    } else if !rightPinned && x >= totalWidth - edgeActivationWidth {
                        let opening = min(value.translation.width, projected)
                        rightOpen = opening <= -drawerWidth * 0.35
                        if rightOpen { leftOpen = false }
                    }
                    leftDragOffset = 0
                    rightDragOffset = 0
                }
            }
    }
}
