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
        expandedCornerRadius * max(leftProgress, rightProgress)
    }

    private var overlayMainOffsetX: CGFloat {
        drawerWidth * leftProgress - drawerWidth * rightProgress
    }

    private var shadowOpacity: Double {
        0.2 * Double(max(leftProgress, rightProgress))
    }

    private var shadowX: CGFloat {
        leftProgress >= rightProgress ? -10 * leftProgress : 10 * rightProgress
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

    private var pinnedBody: some View {
        HStack(spacing: 0) {
            if leftPinned {
                leftPanel
                    .frame(width: drawerWidth)
            }
            mainSurface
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

                leftPanel
                    .frame(width: drawerWidth)
                    .frame(maxHeight: .infinity)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .allowsHitTesting(leftOpen || leftProgress > 0.05)
                    .zIndex(0)

                rightPanel
                    .frame(width: drawerWidth)
                    .frame(maxHeight: .infinity)
                    .frame(maxWidth: .infinity, alignment: .trailing)
                    .allowsHitTesting(rightOpen || rightProgress > 0.05)
                    .zIndex(0)

                mainSurface
                    .offset(x: overlayMainOffsetX)
                    .zIndex(1)
            }
            .simultaneousGesture(drawerGesture(totalWidth: geo.size.width))
        }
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

    private func drawerGesture(totalWidth: CGFloat) -> some Gesture {
        DragGesture(minimumDistance: 10, coordinateSpace: .local)
            .onChanged { value in
                guard abs(value.translation.width) > abs(value.translation.height) else { return }
                let x = value.startLocation.x

                if leftOpen {
                    leftDragOffset = max(-drawerWidth, min(0, value.translation.width))
                    return
                }
                if rightOpen {
                    rightDragOffset = max(0, min(drawerWidth, value.translation.width))
                    return
                }
                if x <= edgeActivationWidth {
                    leftDragOffset = min(drawerWidth, max(0, value.translation.width))
                } else if x >= totalWidth - edgeActivationWidth {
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
                    if leftOpen {
                        let closing = min(value.translation.width, projected)
                        leftOpen = closing > -drawerWidth * 0.35
                    } else if rightOpen {
                        let closing = max(value.translation.width, projected)
                        rightOpen = closing < drawerWidth * 0.35
                    } else if x <= edgeActivationWidth {
                        let opening = max(value.translation.width, projected)
                        leftOpen = opening >= drawerWidth * 0.35
                        if leftOpen { rightOpen = false }
                    } else if x >= totalWidth - edgeActivationWidth {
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
