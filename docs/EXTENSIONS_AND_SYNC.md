# Extensions and sync in 1.1.0

## Engine compatibility

| | WebView2 (current, Windows) | CEF, Chrome style | Own Chromium fork | Android System WebView | GeckoView (Android) |
|---|---|---|---|---|---|
| Unpacked extensions | yes | yes | yes | no | Firefox add-ons only |
| Install from Chrome Web Store | not built in | not verified | needs own integration | no | no |
| Toolbar buttons, popups | host must build them | Chrome UI | yes | no | host must build them |
| Full `chrome.*` APIs | no official list | broader, not verified | yes | no | no |
| Cost here | none | new engine layer, ~100+ MB runtime, own security updates | very large | none | second Android engine |

Sources: [AddBrowserExtensionAsync](https://learn.microsoft.com/en-us/dotnet/api/microsoft.web.webview2.core.corewebview2profile.addbrowserextensionasync?view=webview2-dotnet-1.0.2903.40),
[WebView2 does not use store installs](https://github.com/microsoft/MicrosoftEdge-Extensions/issues/647),
[CEF removed Alloy extensions](https://github.com/chromiumembedded/cef/issues/3685).

Conclusion: Chrome-level extension support is not reachable on WebView2, and
not at all on Android System WebView.

## Possible path

1. Stay on WebView2 and add CRX installation: download, verify the CRX3
   signature against the extension id, unpack, load through
   `ICoreWebView2Profile7`, check for updates. Extensions that rely on browser
   UI or missing APIs will still not work. Google's terms for downloading from
   the store outside Chrome need to be checked first.
2. Before any engine change, prototype CEF (Chrome style) and check: the custom
   toolbar, tab tear-off, downloads, permissions, SmartScreen replacement,
   profile migration, installer size, and which extensions actually run.

## Sync

`server/` + `cloud/` + `src/account.rs`. Windows/Linux/macOS client only.

Synced: bookmarks, history (500), language, theme, per-site zoom, open tabs per
device. Not synced: extensions and their settings, `config.txt`, cookies,
passwords, downloads, Android.

Rules: the later write wins, by the time the change was *synced* (an edit made
offline counts from when it reaches the server). Deletions are stored as
tombstones. Restoring history does not keep its original order.

Tokens: DPAPI-encrypted on Windows, a 0600 file elsewhere. No end-to-end
encryption.
