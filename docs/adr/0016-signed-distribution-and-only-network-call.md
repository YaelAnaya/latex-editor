# Signed distribution; the updater is the only network connection

v1.0 for macOS is distributed signed and notarized (with the owner's Apple Developer account) and includes Tauri's signed updater. Updates are checked on user request ("Check for updates"); the automatic check at startup exists but ships disabled. It is the app's only network connection: no telemetry, crash reports, or other calls. It qualifies the README rule that there is no network and the TRD §9 rule that deferred updates until after the MVP.
