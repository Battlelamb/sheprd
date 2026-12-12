import SwiftUI

extension EnvironmentValues {
    /// Whether a tab's own bar offers New Workspace; a phone's tabs put it
    /// in the bar above them instead (`AskAccessory`).
    @Entry var newWorkspaceInBar = true
    /// A phone's tabs end their bar with the avatar (`AccountToolbarItem`).
    @Entry var accountInBar = false
    /// Whether a tab has its own search field; a phone searches in its
    /// Search tab (`SearchTab`).
    @Entry var searchInTab = true
}
