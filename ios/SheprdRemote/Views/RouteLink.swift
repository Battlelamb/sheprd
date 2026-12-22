import SwiftUI

/// Where a list's chats, terminals, and changes open when they do not push
/// onto its own stack: in the iPad's sidebar, the detail column beside it.
struct RouteOpener: Sendable {
    /// What the detail column shows, so its row reads as selected.
    let current: Route?
    let open: @MainActor @Sendable (Route) -> Void
}

extension EnvironmentValues {
    /// Set by the iPad's sidebar; `nil` pushes as on a phone.
    @Entry var routeOpener: RouteOpener?
}

/// A row that opens a route: pushed onto the stack, or, in the iPad's
/// sidebar, beside it, highlighted while it is the one shown.
struct RouteLink<Label: View>: View {
    @Environment(\.routeOpener) private var opener
    @Environment(\.openWindow) private var openWindow
    @Environment(\.supportsMultipleWindows) private var multipleWindows
    let route: Route
    let label: Label
    let manageLabels: (@MainActor @Sendable () -> Void)?

    init(_ route: Route, manageLabels: (@MainActor @Sendable () -> Void)? = nil, @ViewBuilder label: () -> Label) {
        self.manageLabels = manageLabels
        self.route = route
        self.label = label()
    }

    var body: some View {
        link.contextMenu {
            if let manageLabels {
                Button("Manage labels", systemImage: "tag", action: manageLabels)
            }
            // As the sidebar's own rows offer, for a tab found by search.
            if multipleWindows, opener != nil {
                Button("Open in New Window", systemImage: "macwindow.badge.plus") { openWindow(value: route) }
            }
        }
    }

    @ViewBuilder
    private var link: some View {
        if let opener {
            Button { opener.open(route) } label: {
                HStack(spacing: 0) {
                    label
                    Spacer(minLength: 0)
                }
                .contentShape(.rect)
            }
            .tint(.primary)
            .listRowBackground(opener.current.map(route.opensSameTab) == true ? Color.accentColor.opacity(0.25) : nil)
        } else {
            NavigationLink(value: route) { label }
        }
    }
}

/// A row that pushes a screen onto the stack it is in, wherever that is.
/// On a phone or in a window of its own, the screen goes on the stack's
/// path as a route, so the chats and terminals it opens in turn, which push
/// routes too, stack above it: a screen pushed off the path would be
/// dropped by the next route pushed. In the iPad's sidebar, whose stack
/// holds workspaces alone and whose tabs open beside it, it is pushed as a
/// view.
struct StackLink<Label: View>: View {
    @Environment(\.routeOpener) private var opener
    let route: Route
    let label: Label

    init(_ route: Route, @ViewBuilder label: () -> Label) {
        self.route = route
        self.label = label()
    }

    var body: some View {
        if opener == nil {
            NavigationLink(value: route) { label }
        } else {
            NavigationLink { route.screen.makesRoomForConnectionToast() } label: { label }
        }
    }
}

/// Pushes a route onto the path of the stack a view is in, for what a UIKit
/// table or a button opens rather than a `NavigationLink`. A screen shown
/// with `navigationDestination(item:)` sits off the path, so the next route
/// pushed by value, a `RouteLink` on that very screen, would go on the path
/// beneath it and never show.
struct StackPush: Sendable {
    let push: @MainActor @Sendable (Route) -> Void
}

/// Puts a value a list declares a `navigationDestination(for:)` for, such as
/// a pull request, on the path of the stack the list is in. A screen on the
/// path hides what a tab shows only on its first screen, the Ask bar.
struct ValuePush: Sendable {
    let push: @MainActor @Sendable (any Hashable) -> Void
}

extension EnvironmentValues {
    /// Set by a stack whose `NavigationPath` holds values other than routes.
    @Entry var valuePush: ValuePush?
    /// Set by a tab's stack that keeps its path; `nil` where a screen
    /// still opens its own destination, as in the iPad's sidebar, whose
    /// tabs open beside it.
    @Entry var stackPush: StackPush?
}

extension View {
    /// Sets `stackPush` for the `NavigationStack` this is called on, onto
    /// its `path`: a route already on it is gone back to rather than
    /// pushed again, as `Route.navigate` does.
    func pushesRoutes(onto path: Binding<[Route]>) -> some View {
        environment(\.stackPush, StackPush { Route.navigate($0, in: &path.wrappedValue) })
    }

    /// Sets `stackPush` onto a `NavigationPath` that also holds other
    /// values, such as the GitHub tab's pull requests and issues: a route
    /// it put there is gone back to rather than pushed again.
    func pushesRoutes(onto path: Binding<NavigationPath>) -> some View {
        modifier(PushesRoutesOntoOwnPath(path: path))
    }

    /// As `pushesRoutes(onto:)`, keeping what it put on the path in
    /// `routes`, for a stack whose owner reads its top route back.
    func pushesRoutes(onto path: Binding<NavigationPath>, tracking routes: Binding<PathRoutes>) -> some View {
        modifier(PushesRoutesOntoMixedPath(path: path, routes: routes))
    }

    /// For a screen shown off its stack's path, with
    /// `navigationDestination(item:)`: what it opens stays off the path
    /// too, in its own destinations, rather than going on the path beneath
    /// it, where it would never show.
    func offStackPath() -> some View {
        environment(\.stackPush, nil).environment(\.valuePush, nil)
    }
}

private struct PushesRoutesOntoOwnPath: ViewModifier {
    @Binding var path: NavigationPath
    @State private var routes = PathRoutes()

    func body(content: Content) -> some View {
        content.pushesRoutes(onto: $path, tracking: $routes)
    }
}

private struct PushesRoutesOntoMixedPath: ViewModifier {
    @Binding var path: NavigationPath
    @Binding var routes: PathRoutes

    func body(content: Content) -> some View {
        content
            .environment(\.stackPush, StackPush { [$path, $routes] route in
                $routes.wrappedValue.push(route, onto: &$path.wrappedValue)
            })
            .environment(\.valuePush, ValuePush { [$path] value in $path.wrappedValue.append(value) })
            // Back, or a tab's root, pops what was pushed.
            .onChange(of: path.count) { _, count in routes.trim(to: count) }
    }
}

/// The routes `stackPush` put on a `NavigationPath`, which cannot be read
/// back, by where on it each sits.
struct PathRoutes {
    private var placed: [(index: Int, route: Route)] = []

    /// Forgets the routes popped off a path now `count` long.
    mutating func trim(to count: Int) {
        placed.removeAll { $0.index >= count }
    }

    /// The route on top of a path `count` long, when `push` put it there.
    func top(of count: Int) -> Route? {
        guard let last = placed.last, last.index == count - 1 else { return nil }
        return last.route
    }

    /// Goes back to `route` if it is on the path, else pushes it.
    mutating func push(_ route: Route, onto path: inout NavigationPath) {
        trim(to: path.count)
        if let found = placed.last(where: { $0.route.opensSameTab(as: route) }) {
            path.removeLast(path.count - found.index - 1)
            trim(to: path.count)
            return
        }
        placed.append((path.count, route))
        path.append(route)
    }
}
