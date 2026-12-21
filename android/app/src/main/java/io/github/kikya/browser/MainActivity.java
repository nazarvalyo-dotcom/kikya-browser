package io.github.kikya.browser;

import android.app.Activity;
import android.app.DownloadManager;
import android.content.Intent;
import android.graphics.Bitmap;
import android.net.Uri;
import android.os.Bundle;
import android.os.Environment;
import android.view.View;
import android.view.WindowInsets;
import android.webkit.CookieManager;
import android.webkit.JavascriptInterface;
import android.webkit.RenderProcessGoneDetail;
import android.webkit.URLUtil;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.FrameLayout;
import android.widget.Toast;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.HashMap;
import java.util.Map;

/** Thin shell: owns the WebViews and executes the commands of the Rust core. */
public class MainActivity extends Activity {
    static { System.loadLibrary("kikya_core"); }

    private static native String core(String dir, String event);

    private final Map<Long, WebView> tabs = new HashMap<>();
    private FrameLayout root;
    private FrameLayout content;
    private WebView chrome;
    private int chromeDp = 96;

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
        chrome.addJavascriptInterface(new Bridge("ui", 0), "ipc");
        chrome.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView v, WebResourceRequest r) {
                return true; // the browser UI never navigates
            }
        });
        root.addView(chrome, new FrameLayout.LayoutParams(-1, dp(chromeDp)));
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
        send(event("sys_back", 0));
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
        switch (c.getString("cmd")) {
            case "chrome_html":
                chrome.loadDataWithBaseURL("https://kikya.invalid/", c.getString("html"),
                        "text/html", "utf-8", null);
                break;
            case "chrome_js":
                chrome.evaluateJavascript(c.getString("js"), null);
                break;
            case "chrome": {
                chromeDp = c.getInt("height");
                boolean full = c.getBoolean("full");
                chrome.setLayoutParams(new FrameLayout.LayoutParams(-1, full ? -1 : dp(chromeDp)));
                FrameLayout.LayoutParams p = new FrameLayout.LayoutParams(-1, -1);
                p.topMargin = dp(chromeDp);
                content.setLayoutParams(p);
                break;
            }
            case "create":
                tabs.put(id, createTab(id));
                content.addView(tabs.get(id), new FrameLayout.LayoutParams(-1, -1));
                break;
            case "show":
                for (Map.Entry<Long, WebView> e : tabs.entrySet()) {
                    boolean active = e.getKey() == id;
                    e.getValue().setVisibility(active ? View.VISIBLE : View.GONE);
                    if (active) e.getValue().onResume();
                    else e.getValue().onPause();
                }
                break;
            case "destroy":
                if (tab != null) {
                    tabs.remove(id);
                    content.removeView(tab);
                    tab.destroy();
                }
                break;
            case "load":
                if (tab != null) tab.loadUrl(c.getString("url"));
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
            case "exit":
                moveTaskToBack(true);
                break;
            default:
                break;
        }
    }

    private WebView createTab(long id) {
        WebView w = new WebView(this);
        WebSettings s = w.getSettings();
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        s.setSafeBrowsingEnabled(true);
        s.setAllowFileAccess(false);
        s.setAllowContentAccess(false);
        s.setMixedContentMode(WebSettings.MIXED_CONTENT_NEVER_ALLOW);
        s.setBuiltInZoomControls(true);
        s.setDisplayZoomControls(false);
        s.setUseWideViewPort(true);
        s.setLoadWithOverviewMode(true);
        CookieManager.getInstance().setAcceptThirdPartyCookies(w, false);
        // Pages get the same bridge name; the core trusts almost nothing from it.
        w.addJavascriptInterface(new Bridge("page", id), "ipc");
        w.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView v, WebResourceRequest r) {
                if (!r.isForMainFrame()) return false;
                return send(event("should_load", id, "url", r.getUrl().toString()));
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
            public boolean onRenderProcessGone(WebView v, RenderProcessGoneDetail d) {
                tabs.remove(id);
                content.removeView(v);
                v.destroy();
                send(event("ui", 0, "body", "{\"type\":\"close_tab\",\"id\":" + id + "}"));
                return true;
            }
        });
        w.setWebChromeClient(new WebChromeClient() {
            @Override
            public void onReceivedTitle(WebView v, String title) {
                send(event("title", id, "title", title));
            }
        });
        w.setDownloadListener((url, agent, disposition, mime, length) -> {
            if (!URLUtil.isNetworkUrl(url)) return;
            String name = URLUtil.guessFileName(url, disposition, mime);
            DownloadManager.Request req = new DownloadManager.Request(Uri.parse(url))
                    .setMimeType(mime)
                    .addRequestHeader("User-Agent", agent)
                    .setNotificationVisibility(
                            DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED)
                    .setDestinationInExternalPublicDir(Environment.DIRECTORY_DOWNLOADS, name);
            String cookie = CookieManager.getInstance().getCookie(url);
            if (cookie != null) req.addRequestHeader("Cookie", cookie);
            getSystemService(DownloadManager.class).enqueue(req);
            Toast.makeText(this, name, Toast.LENGTH_SHORT).show();
        });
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
