import Foundation

/// Product flags that are **off by default**.
///
/// A flag hides UI only: routes, stores and stored data stay intact, so turning
/// it back on restores the surface without a migration. The Swift shell and the
/// web UI both read the flag — the page learns it as `showsProjectsTab` in the
/// state it is handed, never from a second copy.
enum PharosFeatureFlags {
    /// Projects tab and its entry points (R4.1). Off by default; the project
    /// backend, `GET /projects`, the project store and existing projects are
    /// untouched and will be removed in a later change.
    static let projectsUI = false
}
