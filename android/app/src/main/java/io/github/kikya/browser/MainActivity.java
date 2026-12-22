package io.github.kikya.browser;

import android.Manifest;
import android.app.Activity;
import android.app.AlertDialog;
import android.app.DownloadManager;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.ContentValues;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Bitmap;
import android.graphics.Color;
import android.net.Uri;
import android.os.Bundle;
import android.os.Environment;
import android.os.Message;
import android.provider.MediaStore;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.inputmethod.InputMethodManager;
import android.webkit.CookieManager;
import android.webkit.GeolocationPermissions;
import android.webkit.JavascriptInterface;
import android.webkit.MimeTypeMap;
import android.webkit.RenderProcessGoneDetail;
import android.webkit.URLUtil;
import android.webkit.ValueCallback;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebStorage;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.FrameLayout;
import android.widget.Toast;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

/**
 * The part Android only allows in Java: it owns the WebViews and system dialogs
 * and executes the commands of the Rust core, which decides everything.
 */
public class MainActivity extends Activity {
    static { System.loadLibrary("kikya_core"); }

    private static final int PICK_FILES = 1;
    private static final int LOCATION = 2;

    private static native String core(String dir, String event);

    private final Map<Long, WebView> tabs = new HashMap<>();
    private FrameLayout root;
    private FrameLayout content;
    private WebView chrome;
    private long createdTab;
    private int barHeight;
    /** Shrinks the UI back to the bars once the sheet has slid away. */
    private final Runnable shrinkChrome = () -> chrome.setLayoutParams(
            new FrameLayout.LayoutParams(-1, barHeight, android.view.Gravity.BOTTOM));

    private ValueCallback<Uri[]> pendingFiles;
    private Uri cameraPhoto;
    private String geoOrigin;
    private GeolocationPermissions.Callback geoCallback;
    private View fullscreen;
    private WebChromeClient.CustomViewCallback fullscreenDone;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        root = new FrameLayout(this);
        root.setBackgroundColor(0xFF131219);
        root.setOnApplyWindowInsetsListener((v, insets) -> {
            android.graphics.Insets i = insets.getInsets(
                    WindowInsets.Type.systemBars() | WindowInsets.Type.ime());
            v.setPadding(i.left, i.top, i.right, i.bottom);
            return WindowInsets.CONSUMED;
        });
        content = new FrameLayout(this);
        root.addView(content, new FrameLayout.LayoutParams(-1, -1));

        chrome = new WebView(this);
        chrome.setBackgroundColor(0);
        chrome.getSettings().setJavaScriptEnabled(true);
        chrome.getSettings().setTextZoom(100); // fixed bar height
        chrome.addJavascriptInterface(new Bridge("ui", 0), "ipc");
        chrome.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView v, WebResourceRequest r) {
                return true; // the browser UI never navigates
            }
        });
        root.addView(chrome, new FrameLayout.LayoutParams(-1, -1, android.view.Gravity.BOTTOM));
        setContentView(root);

        Uri data = getIntent().getData();
        send(event("start", 0, "url", data == null ? null : data.toString()));
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        if (intent.getData() != null) send(event("open", 0, "url", intent.getData().toString()));
    }

    @Override
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        if (fullscreen != null) leaveFullscreen();
        else send(event("sys_back", 0));
    }

    @Override
    protected void onStop() {
        super.onStop();
        // Sign-ins must survive the system killing the app in the background.
        CookieManager.getInstance().flush();
    }

    @Override
    protected void onDestroy() {
        for (WebView w : tabs.values()) w.destroy();
        tabs.clear();
        chrome.destroy();
        super.onDestroy();
    }

    private int dp(int v) {
        return Math.round(v * getResources().getDisplayMetrics().density);
    }

    private static JSONObject event(String name, long id, Object... pairs) {
        JSONObject o = new JSONObject();
        try {
            o.put("ev", name);
            o.put("id", id);
            for (int i = 0; i + 1 < pairs.length; i += 2) o.put((String) pairs[i], pairs[i + 1]);
        } catch (JSONException e) {
            throw new IllegalStateException(e);
        }
        return o;
    }

    /** Sends an event to the core; returns true if it asked to block a load. */
    private boolean send(JSONObject event) {
        boolean blocked = false;
        String reply = core(getFilesDir().getAbsolutePath(), event.toString());
        if (reply == null) return false;
        try {
            JSONArray cmds = new JSONArray(reply);
            for (int i = 0; i < cmds.length(); i++) {
                JSONObject c = cmds.getJSONObject(i);
                if ("block".equals(c.getString("cmd"))) blocked = true;
                else run(c);
            }
        } catch (JSONException e) {
            throw new IllegalStateException(e);
        }
        return blocked;
    }

    private void run(JSONObject c) throws JSONException {
        long id = c.optLong("id");
        WebView tab = tabs.get(id);
        String url = c.optString("url");
        switch (c.getString("cmd")) {
            case "chrome_html":
                chrome.loadDataWithBaseURL("https://kikya.invalid/", c.getString("html"),
                        "text/html", "utf-8", null);
                break;
            case "chrome_js":
                chrome.evaluateJavascript(c.getString("js"), null);
                break;
            case "chrome": {
                barHeight = dp(c.getInt("height"));
                chrome.removeCallbacks(shrinkChrome);
                if (c.getBoolean("full")) {
                    chrome.setLayoutParams(new FrameLayout.LayoutParams(-1, -1));
                } else if (chrome.getHeight() > barHeight) {
                    chrome.postDelayed(shrinkChrome, 240);
                } else {
                    shrinkChrome.run();
                }
                FrameLayout.LayoutParams p = new FrameLayout.LayoutParams(-1, -1);
                p.bottomMargin = barHeight;
                content.setLayoutParams(p);
                break;
            }
            case "colors": {
                int surface = Color.parseColor(c.getString("surface"));
                root.setBackgroundColor(surface);
                // Ignored from Android 15 on, where the root shows through.
                getWindow().setStatusBarColor(surface);
                getWindow().setNavigationBarColor(surface);
                int icons = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS
                        | WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
                WindowInsetsController bars = getWindow().getInsetsController();
                if (bars != null) {
                    bars.setSystemBarsAppearance(c.getBoolean("light") ? icons : 0, icons);
                }
                break;
            }
            case "create":
                createdTab = id;
                tabs.put(id, createTab(id));
                content.addView(tabs.get(id), new FrameLayout.LayoutParams(-1, -1));
                break;
            case "show":
                for (Map.Entry<Long, WebView> e : tabs.entrySet()) {
                    boolean active = e.getKey() == id;
                    if (active && e.getValue().getVisibility() != View.VISIBLE) {
                        e.getValue().setAlpha(0f);
                        e.getValue().animate().alpha(1f).setDuration(180);
                    }
                    e.getValue().setVisibility(active ? View.VISIBLE : View.GONE);
                    if (active) e.getValue().onResume();
                    else e.getValue().onPause();
                }
                break;
            case "destroy":
                if (tab != null) {
                    tabs.remove(id);
                    content.removeView(tab);
                    // The tab may be closing itself from one of its callbacks.
                    root.post(tab::destroy);
                }
                break;
            case "load":
                if (tab != null) tab.loadUrl(url);
                break;
            case "load_html":
                if (tab != null) {
                    tab.loadDataWithBaseURL(null, c.getString("html"), "text/html", "utf-8", null);
                }
                break;
            case "back":
                if (tab != null) tab.goBack();
                break;
            case "forward":
                if (tab != null) tab.goForward();
                break;
            case "reload":
                if (tab != null) tab.reload();
                break;
            case "stop":
                if (tab != null) tab.stopLoading();
                break;
            case "zoom":
                if (tab != null) tab.getSettings().setTextZoom(c.getInt("percent"));
                break;
            case "find":
                if (tab != null) tab.findAllAsync(c.getString("q"));
                break;
            case "find_next":
                if (tab != null) tab.findNext(c.getBoolean("forward"));
                break;
            case "find_clear":
                if (tab != null) tab.clearMatches();
                break;
            case "keyboard_hide":
                getSystemService(InputMethodManager.class)
                        .hideSoftInputFromWindow(root.getWindowToken(), 0);
                break;
            case "external":
                openExternal(url);
                break;
            case "share":
                startActivity(Intent.createChooser(new Intent(Intent.ACTION_SEND)
                        .setType("text/plain").putExtra(Intent.EXTRA_TEXT, url), null));
                break;
            case "copy":
                getSystemService(ClipboardManager.class)
                        .setPrimaryClip(ClipData.newPlainText("URL", url));
                toast("Copied");
                break;
            case "download":
                if (tab != null) {
                    download(id, url, tab.getSettings().getUserAgentString(), null, null);
                }
                break;
            case "open_download":
                openDownload(c.getLong("download"));
                break;
            case "show_downloads":
                startSafely(new Intent(DownloadManager.ACTION_VIEW_DOWNLOADS));
                break;
            case "clear_data":
                CookieManager.getInstance().removeAllCookies(null);
                WebStorage.getInstance().deleteAllData();
                for (WebView w : tabs.values()) w.clearCache(true);
                break;
            case "toast":
                toast(c.getString("text"));
                break;
            case "exit":
                moveTaskToBack(true);
                break;
            default:
                break;
        }
    }

    private void toast(String text) {
        Toast.makeText(this, text, Toast.LENGTH_SHORT).show();
    }

    private void startSafely(Intent intent) {
        try {
            startActivity(intent);
        } catch (ActivityNotFoundException | SecurityException e) {
            toast("No app can open this");
        }
    }

    private void openExternal(String url) {
        try {
            Intent i = url.startsWith("intent:")
                    ? Intent.parseUri(url, Intent.URI_INTENT_SCHEME)
                    : new Intent(Intent.ACTION_VIEW, Uri.parse(url));
            // A page may only reach activities that accept browser links.
            i.addCategory(Intent.CATEGORY_BROWSABLE);
            i.setComponent(null);
            i.setSelector(null);
            startSafely(i);
        } catch (java.net.URISyntaxException e) {
            toast("Broken link");
        }
    }

    private void download(long tab, String url, String agent, String disposition, String mime) {
        if (!URLUtil.isNetworkUrl(url)) {
            toast("This kind of download is not supported yet");
            return;
        }
        String name = URLUtil.guessFileName(url, disposition, mime);
        DownloadManager.Request req = new DownloadManager.Request(Uri.parse(url))
                .setMimeType(mime)
                .addRequestHeader("User-Agent", agent)
                .setNotificationVisibility(
                        DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED)
                .setDestinationInExternalPublicDir(Environment.DIRECTORY_DOWNLOADS, name);
        String cookie = CookieManager.getInstance().getCookie(url);
        if (cookie != null) req.addRequestHeader("Cookie", cookie);
        long download = getSystemService(DownloadManager.class).enqueue(req);
        send(event("download", tab, "download", download, "name", name, "url", url));
    }

    private void openDownload(long download) {
        DownloadManager dm = getSystemService(DownloadManager.class);
        Uri uri = dm.getUriForDownloadedFile(download);
        if (uri == null) {
            toast("The file is not ready or was deleted");
            return;
        }
        startSafely(new Intent(Intent.ACTION_VIEW)
                .setDataAndType(uri, dm.getMimeTypeForDownloadedFile(download))
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION));
    }

    /** {@code <input type=file>}: files, photos from the gallery, or the camera. */
    private boolean chooseFiles(ValueCallback<Uri[]> done,
            WebChromeClient.FileChooserParams params) {
        finishFiles(null);
        pendingFiles = done;

        List<String> types = new ArrayList<>();
        for (String accept : params.getAcceptTypes()) {
            for (String t : accept.split(",")) {
                t = t.trim().toLowerCase();
                if (t.startsWith(".")) {
                    t = MimeTypeMap.getSingleton().getMimeTypeFromExtension(t.substring(1));
                }
                if (t != null && t.contains("/")) types.add(t);
            }
        }
        boolean images = types.isEmpty();
        for (String t : types) images |= t.startsWith("image/");

        Intent pick = new Intent(Intent.ACTION_GET_CONTENT)
                .addCategory(Intent.CATEGORY_OPENABLE)
                .setType(types.size() == 1 ? types.get(0) : "*/*")
                .putExtra(Intent.EXTRA_ALLOW_MULTIPLE,
                        params.getMode() == WebChromeClient.FileChooserParams.MODE_OPEN_MULTIPLE);
        if (types.size() > 1) pick.putExtra(Intent.EXTRA_MIME_TYPES, types.toArray(new String[0]));

        Intent camera = images ? cameraIntent() : null;
        Intent chooser = Intent.createChooser(pick, null);
        if (camera != null) {
            chooser.putExtra(Intent.EXTRA_INITIAL_INTENTS, new Intent[] {camera});
        }
        try {
            startActivityForResult(
                    camera != null && params.isCaptureEnabled() ? camera : chooser, PICK_FILES);
        } catch (ActivityNotFoundException | SecurityException e) {
            finishFiles(null);
            toast("No app can choose a file");
        }
        return true;
    }

    private Intent cameraIntent() {
        ContentValues values = new ContentValues();
        values.put(MediaStore.Images.Media.DISPLAY_NAME,
                "kikya-" + System.currentTimeMillis() + ".jpg");
        values.put(MediaStore.Images.Media.MIME_TYPE, "image/jpeg");
        cameraPhoto = getContentResolver()
                .insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, values);
        if (cameraPhoto == null) return null;
        return new Intent(MediaStore.ACTION_IMAGE_CAPTURE)
                .putExtra(MediaStore.EXTRA_OUTPUT, cameraPhoto)
                .addFlags(Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
    }

    /** Answers the page and removes the camera placeholder if it stayed unused. */
    private void finishFiles(Uri[] picked) {
        if (cameraPhoto != null && (picked == null || !cameraPhoto.equals(picked[0]))) {
            getContentResolver().delete(cameraPhoto, null, null);
        }
        cameraPhoto = null;
        if (pendingFiles != null) pendingFiles.onReceiveValue(picked);
        pendingFiles = null;
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request != PICK_FILES) return;
        Uri[] picked = null;
        if (result == RESULT_OK) {
            ClipData clip = data == null ? null : data.getClipData();
            if (clip != null) {
                picked = new Uri[clip.getItemCount()];
                for (int i = 0; i < picked.length; i++) picked[i] = clip.getItemAt(i).getUri();
            } else if (data != null && data.getData() != null) {
                picked = new Uri[] {data.getData()};
            } else if (cameraPhoto != null) {
                picked = new Uri[] {cameraPhoto};
            }
        }
        finishFiles(picked);
    }

    @Override
    public void onRequestPermissionsResult(int request, String[] permissions, int[] results) {
        if (request != LOCATION || geoCallback == null) return;
        boolean granted = false;
        for (int r : results) granted |= r == PackageManager.PERMISSION_GRANTED;
        geoCallback.invoke(geoOrigin, granted, false);
        geoCallback = null;
    }

    private void leaveFullscreen() {
        if (fullscreen == null) return;
        ((ViewGroup) getWindow().getDecorView()).removeView(fullscreen);
        fullscreen = null;
        WindowInsetsController bars = getWindow().getInsetsController();
        if (bars != null) bars.show(WindowInsets.Type.systemBars());
        fullscreenDone.onCustomViewHidden();
    }

    private WebView createTab(long id) {
        WebView w = new WebView(this);
        WebSettings s = w.getSettings();
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        s.setSafeBrowsingEnabled(true);
        s.setAllowFileAccess(false);
        s.setMixedContentMode(WebSettings.MIXED_CONTENT_NEVER_ALLOW);
        s.setBuiltInZoomControls(true);
        s.setDisplayZoomControls(false);
        s.setUseWideViewPort(true);
        s.setLoadWithOverviewMode(true);
        s.setSupportMultipleWindows(true);
        CookieManager.getInstance().setAcceptThirdPartyCookies(w, false);
        // Pages get the same bridge name; the core trusts almost nothing from it.
        w.addJavascriptInterface(new Bridge("page", id), "ipc");
        w.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView v, WebResourceRequest r) {
                if (!r.isForMainFrame()) return false;
                return send(event("should_load", id, "url", r.getUrl().toString(),
                        "gesture", r.hasGesture()));
            }

            @Override
            public void onPageStarted(WebView v, String url, Bitmap icon) {
                send(event("page_started", id, "url", url));
            }

            @Override
            public void onPageFinished(WebView v, String url) {
                send(event("page_done", id, "url", url,
                        "back", v.canGoBack(), "forward", v.canGoForward()));
            }

            @Override
            public void doUpdateVisitedHistory(WebView v, String url, boolean reload) {
                send(event("history", id, "url", url,
                        "back", v.canGoBack(), "forward", v.canGoForward()));
            }

            @Override
            public boolean onRenderProcessGone(WebView v, RenderProcessGoneDetail d) {
                send(event("renderer_gone", id));
                return true;
            }
        });
        w.setWebChromeClient(new WebChromeClient() {
            private int sent;

            @Override
            public void onProgressChanged(WebView v, int progress) {
                if (progress < sent || progress - sent >= 15) {
                    sent = progress;
                    send(event("progress", id, "value", progress));
                }
            }

            @Override
            public void onReceivedTitle(WebView v, String title) {
                send(event("title", id, "title", title));
            }

            @Override
            public boolean onShowFileChooser(WebView v, ValueCallback<Uri[]> done,
                    FileChooserParams params) {
                return chooseFiles(done, params);
            }

            @Override
            public boolean onCreateWindow(WebView v, boolean dialog, boolean gesture, Message msg) {
                if (!gesture) return false;
                createdTab = 0;
                send(event("popup", id));
                WebView popup = tabs.get(createdTab);
                if (popup == null) return false;
                ((WebView.WebViewTransport) msg.obj).setWebView(popup);
                msg.sendToTarget();
                return true;
            }

            @Override
            public void onCloseWindow(WebView v) {
                send(event("close_window", id));
            }

            @Override
            public void onGeolocationPermissionsShowPrompt(String origin,
                    GeolocationPermissions.Callback callback) {
                new AlertDialog.Builder(MainActivity.this)
                        .setMessage(origin + " wants to use your location")
                        .setPositiveButton("Allow", (d, b) -> {
                            geoOrigin = origin;
                            geoCallback = callback;
                            requestPermissions(new String[] {
                                    Manifest.permission.ACCESS_FINE_LOCATION,
                                    Manifest.permission.ACCESS_COARSE_LOCATION}, LOCATION);
                        })
                        .setNegativeButton("Block", (d, b) -> callback.invoke(origin, false, false))
                        .setOnCancelListener(d -> callback.invoke(origin, false, false))
                        .show();
            }

            @Override
            public void onShowCustomView(View view, CustomViewCallback done) {
                leaveFullscreen();
                fullscreen = view;
                fullscreenDone = done;
                view.setBackgroundColor(Color.BLACK);
                ((ViewGroup) getWindow().getDecorView())
                        .addView(view, new FrameLayout.LayoutParams(-1, -1));
                WindowInsetsController bars = getWindow().getInsetsController();
                if (bars != null) {
                    bars.setSystemBarsBehavior(
                            WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
                    bars.hide(WindowInsets.Type.systemBars());
                }
            }

            @Override
            public void onHideCustomView() {
                leaveFullscreen();
            }
        });
        w.setFindListener((current, total, done) -> {
            if (done) send(event("find_result", id, "current", current, "total", total));
        });
        w.setOnLongClickListener(v -> {
            WebView.HitTestResult hit = w.getHitTestResult();
            int type = hit.getType();
            if (type != WebView.HitTestResult.SRC_ANCHOR_TYPE
                    && type != WebView.HitTestResult.IMAGE_TYPE
                    && type != WebView.HitTestResult.SRC_IMAGE_ANCHOR_TYPE) {
                return false; // keep text selection
            }
            send(event("longpress", id, "url", hit.getExtra()));
            return true;
        });
        w.setDownloadListener((url, agent, disposition, mime, length) ->
                download(id, url, agent, disposition, mime));
        return w;
    }

    private final class Bridge {
        private final String kind;
        private final long id;

        Bridge(String kind, long id) {
            this.kind = kind;
            this.id = id;
        }

        @JavascriptInterface
        public void postMessage(String body) {
            runOnUiThread(() -> send(event(kind, id, "body", body)));
        }
    }
}
