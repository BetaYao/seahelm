import AppKit
import Sparkle

@MainActor
private final class UpdaterLifetime {
    static let shared = UpdaterLifetime()
    private var controller: SPUStandardUpdaterController?

    func start(enabled: Bool, intervalHours: Int) {
        guard controller == nil else { return }
        let controller = SPUStandardUpdaterController(
            startingUpdater: false,
            updaterDelegate: nil,
            userDriverDelegate: nil
        )
        controller.updater.updateCheckInterval = TimeInterval(max(1, intervalHours) * 3600)
        controller.updater.automaticallyChecksForUpdates = enabled
        controller.startUpdater()
        self.controller = controller
    }

    /// Seahelm ▸ Check for Updates: Sparkle's own window, which says "up to
    /// date" too, unlike the scheduled check.
    func checkForUpdates() {
        NSApp.activate(ignoringOtherApps: true)
        controller?.checkForUpdates(nil)
    }
}

@_cdecl("seahelm_gpui_start_updater")
public func seahelmGPUIStartUpdater(_ enabled: Int32, _ intervalHours: Int32) {
    Task { @MainActor in
        UpdaterLifetime.shared.start(enabled: enabled != 0, intervalHours: Int(intervalHours))
    }
}

@_cdecl("seahelm_gpui_check_for_updates")
public func seahelmGPUICheckForUpdates() {
    Task { @MainActor in UpdaterLifetime.shared.checkForUpdates() }
}

/// Seahelm ▸ About: AppKit's standard panel (name, version, icon from the
/// bundle), which GPUI has no counterpart for.
@_cdecl("seahelm_gpui_show_about")
public func seahelmGPUIShowAbout() {
    Task { @MainActor in
        NSApp.activate(ignoringOtherApps: true)
        NSApp.orderFrontStandardAboutPanel(nil)
    }
}
