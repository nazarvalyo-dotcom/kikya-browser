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

## Chrome Web Store on WebView2 (implemented, Windows)

`src/store.rs`: an "Install in Kikya" button on store pages, CRX3 signature
check against the extension id, consent with the requested permissions, update
check at startup (applied on the next start; new permissions are never accepted
silently). Restart needed after installing.

Tested with real packages on 2026-12-22: Dark Reader 4.9.135 runs; uBlock
Origin Lite 2026.1218.1630 installs but did not block an ad script request.
Removal takes effect after restart.

Google does not support this for other browsers, and its store terms have not
been reviewed. Before any engine change, prototype CEF (Chrome style).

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
