package com.pchub.kiosk;

import android.app.Activity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.res.Configuration;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.text.TextUtils;
import android.media.AudioManager;
import android.net.Uri;
import android.os.BatteryManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.provider.Settings;
import android.text.InputType;
import android.util.Base64;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.webkit.CookieManager;
import android.webkit.PermissionRequest;
import android.webkit.RenderProcessGoneDetail;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceError;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.Button;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;

import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.net.URL;
import java.net.URLDecoder;

public class MainActivity extends Activity {
    private static final String HUB_USB = "http://127.0.0.1:8765/?layout=pane";
    private static final String HUB_LAN = "http://192.168.0.102:8765/?layout=pane";
    private static final String KVM_HOST_USB = "127.0.0.1";
    private static final String KVM_HOST_LAN = "192.168.0.102";
    private static final int KVM_PORT = 8766;
    private static final String DEFAULT_ZONE3_URL = "https://www.google.com";

    private LinearLayout splitRoot;
    private WebView webHub;
    private WebView webApp;
    private FrameLayout zone3Container;
    private EditText urlBar;
    private CursorOverlayView cursorView;
    private FrameLayout standbyOverlay;
    private LinearLayout mediaDeckView;
    private Button mediaTabBtn;
    private TextView mediaStatusBadge;
    private TextView mediaAppBadge;
    private TextView mediaTitleView;
    private TextView mediaArtistView;
    private Button mediaPlayBtn;
    private boolean mediaDeckVisible = false;
    private boolean mediaIsPlaying = false;

    private View customVideoView;
    private WebChromeClient.CustomViewCallback customVideoCallback;

    private final Handler uiHandler = new Handler(Looper.getMainLooper());
    private String currentHubUrl = HUB_USB;
    private boolean triedHubLan = false;
    private volatile boolean kvmRunning = true;
    private Thread kvmThread;
    private Thread telemetryThread;
    private volatile int lastKnownBrightness = -1;
    private volatile String lastPcClip = "";
    private ClipboardManager clipMgr;
    private ClipboardManager.OnPrimaryClipChangedListener clipListener;

    // Virtual mouse touch tracking
    private boolean mouseDown = false;
    private long mouseDownTime = 0L;
    private boolean kvmOnPhone = false;

    private final Runnable hideImeRunnable = new Runnable() {
        @Override
        public void run() {
            hideSoftKeyboard();
        }
    };

    private void hideSoftKeyboard() {
        try {
            InputMethodManager imm = (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
            if (imm != null) {
                View focus = getCurrentFocus();
                if (focus != null && focus.getWindowToken() != null) {
                    imm.hideSoftInputFromWindow(focus.getWindowToken(), 0);
                } else if (splitRoot != null && splitRoot.getWindowToken() != null) {
                    imm.hideSoftInputFromWindow(splitRoot.getWindowToken(), 0);
                }
            }
        } catch (Exception ignored) {}
    }

    private void scheduleHideSoftKeyboard() {
        uiHandler.removeCallbacks(hideImeRunnable);
        hideSoftKeyboard();
        uiHandler.postDelayed(hideImeRunnable, 80);
        uiHandler.postDelayed(hideImeRunnable, 220);
    }

    private static String jsQuote(String s) {
        StringBuilder sb = new StringBuilder(s.length() + 4);
        sb.append('"');
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            switch (c) {
                case '\\': sb.append("\\\\"); break;
                case '"': sb.append("\\\""); break;
                case '\n': sb.append("\\n"); break;
                case '\r': sb.append("\\r"); break;
                case '\t': sb.append("\\t"); break;
                default: sb.append(c); break;
            }
        }
        sb.append('"');
        return sb.toString();
    }

    private final Runnable hubRetryRunnable = new Runnable() {
        @Override
        public void run() {
            if (webHub != null) {
                webHub.loadUrl(currentHubUrl);
            }
        }
    };

    private int dp(int v) {
        return Math.round(TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP, v, getResources().getDisplayMetrics()
        ));
    }

    private Button makeToolBtn(String label, int borderColor, int textColor, View.OnClickListener onClick) {
        Button b = new Button(this);
        b.setText(label);
        b.setAllCaps(false);
        b.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10.5f);
        b.setTextColor(textColor);
        b.setPadding(dp(6), 0, dp(6), 0);
        b.setMinWidth(0);
        b.setMinimumWidth(0);
        b.setMinHeight(0);
        b.setMinimumHeight(0);
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(Color.parseColor("#141B3A"));
        bg.setCornerRadius(dp(6));
        bg.setStroke(dp(1), borderColor);
        b.setBackground(bg);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.WRAP_CONTENT, dp(24)
        );
        lp.setMargins(0, 0, dp(4), 0);
        b.setLayoutParams(lp);
        b.setOnClickListener(onClick);
        return b;
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        getWindow().addFlags(
            WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON
            | WindowManager.LayoutParams.FLAG_FULLSCREEN
            | WindowManager.LayoutParams.FLAG_TURN_SCREEN_ON
            | WindowManager.LayoutParams.FLAG_SHOW_WHEN_LOCKED
        );

        FrameLayout root = new FrameLayout(this);
        root.setBackgroundColor(Color.parseColor("#040612"));

        splitRoot = new LinearLayout(this);
        splitRoot.setOrientation(LinearLayout.HORIZONTAL);
        splitRoot.setLayoutParams(new FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT
        ));

        // ===== LEFT PANE (56%): PC HUB (TELEMETRY + AUDIO + EVKEY TOPBAR) =====
        webHub = new WebView(this);
        webHub.setBackgroundColor(Color.parseColor("#040612"));
        webHub.setOverScrollMode(View.OVER_SCROLL_NEVER);
        LinearLayout.LayoutParams hubLp = new LinearLayout.LayoutParams(
            0, ViewGroup.LayoutParams.MATCH_PARENT, 56f
        );
        webHub.setLayoutParams(hubLp);
        configureHubWebView(webHub);
        splitRoot.addView(webHub);

        // Cosmic vertical divider
        View divider = new View(this);
        divider.setBackgroundColor(Color.parseColor("#4C1D95"));
        divider.setLayoutParams(new LinearLayout.LayoutParams(dp(1), ViewGroup.LayoutParams.MATCH_PARENT));
        splitRoot.addView(divider);

        // ===== RIGHT PANE (44%): LOCKED-IN ZONE 3 (YOUTUBE / WEB / MESSENGER) =====
        LinearLayout zone3 = new LinearLayout(this);
        zone3.setOrientation(LinearLayout.VERTICAL);
        zone3.setBackgroundColor(Color.parseColor("#06091A"));
        zone3.setLayoutParams(new LinearLayout.LayoutParams(
            0, ViewGroup.LayoutParams.MATCH_PARENT, 44f
        ));

        // Zone 3 Compact Cosmic Toolbar
        LinearLayout bar = new LinearLayout(this);
        bar.setOrientation(LinearLayout.HORIZONTAL);
        bar.setGravity(Gravity.CENTER_VERTICAL);
        bar.setBackgroundColor(Color.parseColor("#0B1028"));
        bar.setPadding(dp(4), dp(3), dp(4), dp(3));
        bar.setLayoutParams(new LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, dp(32)
        ));

        bar.addView(makeToolBtn("YT", Color.parseColor("#F87171"), Color.parseColor("#FCA5A5"), new View.OnClickListener() {
            @Override public void onClick(View v) { showMediaDeck(false); loadZone3("https://m.youtube.com"); }
        }));
        bar.addView(makeToolBtn("Web", Color.parseColor("#38BDF8"), Color.parseColor("#7DD3FC"), new View.OnClickListener() {
            @Override public void onClick(View v) { showMediaDeck(false); loadZone3("https://www.google.com"); }
        }));
        bar.addView(makeToolBtn("Mess", Color.parseColor("#60A5FA"), Color.parseColor("#93C5FD"), new View.OnClickListener() {
            @Override public void onClick(View v) { showMediaDeck(false); loadZone3("https://www.messenger.com"); }
        }));
        bar.addView(makeToolBtn("◁", Color.parseColor("#475569"), Color.parseColor("#E2E8F0"), new View.OnClickListener() {
            @Override public void onClick(View v) {
                if (mediaDeckVisible) {
                    showMediaDeck(false);
                } else if (customVideoView != null && customVideoCallback != null) {
                    customVideoCallback.onCustomViewHidden();
                } else if (webApp.canGoBack()) {
                    webApp.goBack();
                }
            }
        }));
        bar.addView(makeToolBtn("↻", Color.parseColor("#475569"), Color.parseColor("#E2E8F0"), new View.OnClickListener() {
            @Override public void onClick(View v) { webApp.reload(); }
        }));

        urlBar = new EditText(this);
        urlBar.setSingleLine(true);
        urlBar.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10.5f);
        urlBar.setTextColor(Color.parseColor("#F1F5FF"));
        urlBar.setHint("Tìm YT / URL...");
        urlBar.setHintTextColor(Color.parseColor("#64748B"));
        urlBar.setPadding(dp(6), dp(2), dp(6), dp(2));
        urlBar.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        urlBar.setImeOptions(EditorInfo.IME_ACTION_GO);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
            urlBar.setShowSoftInputOnFocus(false);
        }
        GradientDrawable inputBg = new GradientDrawable();
        inputBg.setColor(Color.parseColor("#040612"));
        inputBg.setCornerRadius(dp(6));
        inputBg.setStroke(dp(1), Color.parseColor("#334155"));
        urlBar.setBackground(inputBg);
        LinearLayout.LayoutParams urlLp = new LinearLayout.LayoutParams(0, dp(24), 1f);
        urlLp.setMargins(0, 0, dp(4), 0);
        urlBar.setLayoutParams(urlLp);
        urlBar.setOnEditorActionListener(new EditText.OnEditorActionListener() {
            @Override
            public boolean onEditorAction(android.widget.TextView v, int actionId, KeyEvent event) {
                if (actionId == EditorInfo.IME_ACTION_GO || actionId == EditorInfo.IME_ACTION_DONE
                    || (event != null && event.getKeyCode() == KeyEvent.KEYCODE_ENTER && event.getAction() == KeyEvent.ACTION_DOWN)) {
                    showMediaDeck(false);
                    navigateFromInput(urlBar.getText().toString());
                    webApp.requestFocus();
                    return true;
                }
                return false;
            }
        });
        bar.addView(urlBar);

        // Quick 1-tap toggle button for swipeable Right Page (PC Media + Camera + Lock)
        mediaTabBtn = makeToolBtn("♪", Color.parseColor("#C084FC"), Color.parseColor("#E9D5FF"), new View.OnClickListener() {
            @Override public void onClick(View v) { showMediaDeck(!mediaDeckVisible); }
        });
        ((LinearLayout.LayoutParams) mediaTabBtn.getLayoutParams()).setMargins(0, 0, 0, 0);
        bar.addView(mediaTabBtn);

        zone3.addView(bar);

        // Zone 3 Swipeable Container: Page 0 = Locked WebView, Swipe Right -> Page 1 = Media & Camera Panel!
        zone3Container = new SwipeableZone3Layout(this);
        zone3Container.setBackgroundColor(Color.parseColor("#040612"));
        zone3Container.setLayoutParams(new LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f
        ));

        webApp = new WebView(this);
        webApp.setBackgroundColor(Color.parseColor("#040612"));
        webApp.setLayoutParams(new FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT
        ));
        configureZone3WebView(webApp);
        zone3Container.addView(webApp);

        // Page 1: Spacious Cosmic Media & Camera Panel (swiped right from Zone 3!)
        mediaDeckView = buildMediaDeckPanel();
        mediaDeckView.setVisibility(View.GONE);
        zone3Container.addView(mediaDeckView, new FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT
        ));

        zone3.addView(zone3Container);
        splitRoot.addView(zone3);

        root.addView(splitRoot);

        // ===== TOPMOST 60FPS VIRTUAL PC MOUSE CURSOR OVERLAY =====
        cursorView = new CursorOverlayView(this);
        cursorView.setLayoutParams(new FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT
        ));
        root.addView(cursorView);

        // ===== STANDBY BLACK DIM OVERLAY (SYNCED WITH WINDOWS LOCK / MONITOR OFF) =====
        standbyOverlay = new FrameLayout(this);
        standbyOverlay.setBackgroundColor(Color.BLACK);
        standbyOverlay.setVisibility(View.GONE);
        standbyOverlay.setClickable(true);
        TextView standbyHint = new TextView(this);
        standbyHint.setText("PC đang nghỉ • Chạm để bật màn hình");
        standbyHint.setTextColor(Color.parseColor("#334155"));
        standbyHint.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f);
        standbyHint.setGravity(Gravity.CENTER);
        standbyOverlay.addView(standbyHint, new FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT
        ));
        standbyOverlay.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { setStandbyMode(false); }
        });
        root.addView(standbyOverlay, new FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT
        ));

        setContentView(root);
        applyImmersiveMode();

        loadHubFromIntent(getIntent());
        webApp.loadUrl(DEFAULT_ZONE3_URL);
        startKvmClient();
        startTelemetryReporter();
        setupClipboardSync();
    }

    private void configureHubWebView(WebView wv) {
        WebSettings s = wv.getSettings();
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        s.setDatabaseEnabled(true);
        s.setCacheMode(WebSettings.LOAD_NO_CACHE);
        s.setUseWideViewPort(true);
        s.setLoadWithOverviewMode(true);
        s.setSupportZoom(false);
        s.setBuiltInZoomControls(false);

        wv.setWebViewClient(new WebViewClient() {
            @Override
            public void onPageFinished(WebView view, String url) {
                if (url != null && (url.startsWith("http://127.0.0.1") || url.startsWith("http://192.168."))) {
                    uiHandler.removeCallbacks(hubRetryRunnable);
                }
                applyImmersiveMode();
            }

            @Override
            public void onReceivedError(WebView view, WebResourceRequest request, WebResourceError error) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP && !request.isForMainFrame()) return;
                handleHubLoadFailure();
            }

            @SuppressWarnings("deprecation")
            @Override
            public void onReceivedError(WebView view, int errorCode, String description, String failingUrl) {
                handleHubLoadFailure();
            }

            @Override
            public boolean onRenderProcessGone(WebView view, RenderProcessGoneDetail detail) {
                uiHandler.postDelayed(hubRetryRunnable, 1200);
                return true;
            }
        });
    }

    private void configureZone3WebView(WebView wv) {
        WebSettings s = wv.getSettings();
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        s.setDatabaseEnabled(true);
        s.setUseWideViewPort(true);
        s.setLoadWithOverviewMode(true);
        s.setMediaPlaybackRequiresUserGesture(false);
        s.setSupportMultipleWindows(false);
        s.setJavaScriptCanOpenWindowsAutomatically(false);
        // Keep genuine Android System WebView UA so sites serve JS compatible with Chromium 70!
        s.setSupportZoom(true);
        s.setBuiltInZoomControls(true);
        s.setDisplayZoomControls(false);

        CookieManager cm = CookieManager.getInstance();
        cm.setAcceptCookie(true);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
            cm.setAcceptThirdPartyCookies(wv, true);
        }

        // LOCKED-IN NAVIGATION: NEVER launch external apps! Keep every http/https strictly in Zone 3!
        wv.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP && request.getUrl() != null) {
                    return interceptZone3Url(view, request.getUrl().toString());
                }
                return false;
            }

            @SuppressWarnings("deprecation")
            @Override
            public boolean shouldOverrideUrlLoading(WebView view, String url) {
                return interceptZone3Url(view, url);
            }

            @Override
            public void onPageFinished(WebView view, String url) {
                if (url != null && url.startsWith("http") && !urlBar.hasFocus()) {
                    urlBar.setText(url.replace("https://", "").replace("http://", ""));
                }
                applyImmersiveMode();
            }
        });

        // LOCKED-IN VIDEO FULLSCREEN: Keep YouTube fullscreen video trapped INSIDE Zone 3 only!
        wv.setWebChromeClient(new WebChromeClient() {
            @Override
            public void onPermissionRequest(final PermissionRequest request) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
                    request.grant(request.getResources());
                }
            }

            @Override
            public void onShowCustomView(View view, CustomViewCallback callback) {
                if (customVideoView != null) {
                    callback.onCustomViewHidden();
                    return;
                }
                customVideoView = view;
                customVideoCallback = callback;
                webApp.setVisibility(View.GONE);
                zone3Container.addView(view, new FrameLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT
                ));
                applyImmersiveMode();
            }

            @Override
            public void onHideCustomView() {
                if (customVideoView != null) {
                    zone3Container.removeView(customVideoView);
                    customVideoView = null;
                }
                webApp.setVisibility(View.VISIBLE);
                if (customVideoCallback != null) {
                    customVideoCallback.onCustomViewHidden();
                    customVideoCallback = null;
                }
                applyImmersiveMode();
            }
        });
    }

    private boolean interceptZone3Url(WebView view, String url) {
        if (url == null) return true;
        String low = url.toLowerCase();
        if (low.startsWith("http://") || low.startsWith("https://")) {
            return false; // Stay inside Zone 3 WebView!
        }
        // If site tries to escape via intent://, extract browser_fallback_url and stay inside Zone 3!
        if (low.startsWith("intent://")) {
            int idx = url.indexOf("browser_fallback_url=");
            if (idx >= 0) {
                String rest = url.substring(idx + "browser_fallback_url=".length());
                int end = rest.indexOf(';');
                if (end >= 0) rest = rest.substring(0, end);
                try {
                    String decoded = URLDecoder.decode(rest, "UTF-8");
                    if (decoded.startsWith("http://") || decoded.startsWith("https://")) {
                        view.loadUrl(decoded);
                    }
                } catch (Exception ignored) {}
            }
            return true; // Block external app launch!
        }
        // Block ALL external schemes (vnd.youtube://, market://, fb://, tel:, etc.)
        return true;
    }

    private void navigateFromInput(String raw) {
        String s = raw == null ? "" : raw.trim();
        if (s.isEmpty()) return;
        String url;
        if (s.startsWith("http://") || s.startsWith("https://")) {
            url = s;
        } else if (s.contains(".") && !s.contains(" ")) {
            url = "https://" + s;
        } else {
            url = "https://m.youtube.com/results?search_query=" + Uri.encode(s);
        }
        loadZone3(url);
    }

    private void loadZone3(final String url) {
        uiHandler.post(new Runnable() {
            @Override
            public void run() {
                if (customVideoView != null && customVideoCallback != null) {
                    customVideoCallback.onCustomViewHidden();
                }
                webApp.loadUrl(url);
            }
        });
    }

    private void loadHubFromIntent(Intent intent) {
        String target = HUB_USB;
        if (intent != null && intent.hasExtra("url")) {
            String extra = intent.getStringExtra("url");
            if (extra != null && extra.startsWith("http")) {
                target = extra.contains("layout=pane") ? extra : (extra + (extra.contains("?") ? "&" : "?") + "layout=pane");
            }
        }
        if (intent != null && intent.hasExtra("zone3_url")) {
            String z3 = intent.getStringExtra("zone3_url");
            if (z3 != null && z3.startsWith("http")) {
                loadZone3(z3);
            }
        }
        triedHubLan = false;
        currentHubUrl = target;
        uiHandler.removeCallbacks(hubRetryRunnable);
        webHub.loadUrl(currentHubUrl);
    }

    private void handleHubLoadFailure() {
        uiHandler.removeCallbacks(hubRetryRunnable);
        if (!triedHubLan && currentHubUrl.startsWith("http://127.0.0.1")) {
            triedHubLan = true;
            currentHubUrl = HUB_LAN;
            webHub.loadUrl(HUB_LAN);
            return;
        }
        triedHubLan = false;
        currentHubUrl = HUB_USB;
        String waitHtml =
            "<html><body style='margin:0;height:100vh;display:flex;flex-direction:column;align-items:center;"
            + "justify-content:center;background:#040612;color:#E2E8F0;font-family:sans-serif;text-align:center;'>"
            + "<div style='font-size:15px;font-weight:700;color:#38BDF8;margin-bottom:6px;'>PC HUB — Đang chờ PC...</div>"
            + "<div style='font-size:11px;color:#94A3B8;'>USB 127.0.0.1 / LAN 192.168.0.102</div></body></html>";
        webHub.loadDataWithBaseURL(null, waitHtml, "text/html", "utf-8", null);
        uiHandler.postDelayed(hubRetryRunnable, 3500);
    }

    // ===== ULTRA-LOW-LATENCY TCP KVM RECEIVER (PORT 8766) =====
    private void startKvmClient() {
        kvmRunning = true;
        kvmThread = new Thread(new Runnable() {
            @Override
            public void run() {
                boolean useLan = false;
                while (kvmRunning) {
                    String host = useLan ? KVM_HOST_LAN : KVM_HOST_USB;
                    Socket sock = null;
                    try {
                        sock = new Socket();
                        sock.connect(new InetSocketAddress(host, KVM_PORT), 2000);
                        sock.setTcpNoDelay(true);
                        BufferedReader br = new BufferedReader(new InputStreamReader(sock.getInputStream(), "UTF-8"));
                        String line;
                        while (kvmRunning && (line = br.readLine()) != null) {
                            handleKvmCommand(line);
                        }
                    } catch (Exception ignored) {
                        useLan = !useLan;
                    } finally {
                        uiHandler.post(new Runnable() {
                            @Override public void run() { cursorView.hideCursor(); }
                        });
                        if (sock != null) {
                            try { sock.close(); } catch (Exception ignored) {}
                        }
                    }
                    try { Thread.sleep(1500); } catch (InterruptedException ignored) {}
                }
            }
        }, "PcHubKvmClient");
        kvmThread.setDaemon(true);
        kvmThread.start();
    }

    private void handleKvmCommand(final String line) {
        if (line == null || line.isEmpty()) return;
        uiHandler.post(new Runnable() {
            @Override
            public void run() {
                char op = line.charAt(0);
                String rest = line.length() > 2 ? line.substring(2) : "";
                switch (op) {
                    case 'E': { // Enter screen: E x y
                        kvmOnPhone = true;
                        float[] xy = parseXY(rest);
                        if (xy != null) cursorView.setCursor(xy[0], xy[1], true);
                        scheduleHideSoftKeyboard();
                        break;
                    }
                    case 'X': { // Exit screen
                        kvmOnPhone = false;
                        if (mouseDown) {
                            dispatchVirtualTouch(MotionEvent.ACTION_UP, cursorView.cx, cursorView.cy);
                            mouseDown = false;
                        }
                        cursorView.hideCursor();
                        break;
                    }
                    case 'M': { // Move: M x y
                        float[] xy = parseXY(rest);
                        if (xy != null) {
                            cursorView.setCursor(xy[0], xy[1], true);
                            if (mouseDown) {
                                dispatchVirtualTouch(MotionEvent.ACTION_MOVE, xy[0], xy[1]);
                            }
                        }
                        break;
                    }
                    case 'D': { // Mouse Down: D x y
                        float[] xy = parseXY(rest);
                        if (xy != null) {
                            cursorView.setCursor(xy[0], xy[1], true);
                            mouseDownTime = SystemClock.uptimeMillis();
                            mouseDown = true;
                            dispatchVirtualTouch(MotionEvent.ACTION_DOWN, xy[0], xy[1]);
                        }
                        break;
                    }
                    case 'U': { // Mouse Up: U x y
                        float[] xy = parseXY(rest);
                        if (xy != null) {
                            cursorView.setCursor(xy[0], xy[1], true);
                            if (mouseDown) {
                                dispatchVirtualTouch(MotionEvent.ACTION_UP, xy[0], xy[1]);
                                mouseDown = false;
                            }
                            if (kvmOnPhone) {
                                scheduleHideSoftKeyboard();
                            }
                        }
                        break;
                    }
                    case 'W': { // Wheel: W x y raw_delta (+120 up, -120 down)
                        String[] p = rest.split(" ");
                        if (p.length >= 3) {
                            try {
                                float x = Float.parseFloat(p[0]);
                                float y = Float.parseFloat(p[1]);
                                int rawDelta = Integer.parseInt(p[2]);
                                cursorView.setCursor(x, y, true);
                                float vscroll = (rawDelta / 120.0f) * 3.0f;
                                boolean handled = dispatchVirtualScroll(x, y, vscroll);
                                if (!handled) {
                                    // Smart fallback: scroll deepest scrollable container at (x, y) or window
                                    WebView target = (x >= webHub.getWidth()) ? webApp : webHub;
                                    int scrollPx = -(rawDelta * 2);
                                    int[] loc = new int[2];
                                    target.getLocationOnScreen(loc);
                                    float lx = Math.max(0f, x - loc[0]);
                                    float ly = Math.max(0f, y - loc[1]);
                                    float dpr = getResources().getDisplayMetrics().density;
                                    int cssX = Math.round(lx / Math.max(1f, dpr));
                                    int cssY = Math.round(ly / Math.max(1f, dpr));
                                    String js =
                                        "(function(){var d=" + scrollPx + ";var el=document.elementFromPoint(" + cssX + "," + cssY + ");"
                                        + "while(el&&el!==document.body&&el!==document.documentElement){"
                                        + "var st=getComputedStyle(el);"
                                        + "if((st.overflowY==='auto'||st.overflowY==='scroll')&&el.scrollHeight>el.clientHeight+4){el.scrollTop+=d;return;}"
                                        + "el=el.parentElement;}window.scrollBy(0,d);})();";
                                    target.evaluateJavascript(js, null);
                                }
                            } catch (Exception ignored) {}
                        }
                        break;
                    }
                    case 'R': { // Right click -> Back inside Zone 3
                        if (customVideoView != null && customVideoCallback != null) {
                            customVideoCallback.onCustomViewHidden();
                        } else if (webApp.canGoBack()) {
                            webApp.goBack();
                        }
                        break;
                    }
                    case 'K': { // Special keycode (Enter=66, Backspace=67, Del=112, Arrows)
                        try {
                            int kc = Integer.parseInt(rest.trim());
                            hideSoftKeyboard();
                            if (urlBar.hasFocus()) {
                                if (kc == KeyEvent.KEYCODE_ENTER) {
                                    navigateFromInput(urlBar.getText().toString());
                                    webApp.requestFocus();
                                } else if (kc == KeyEvent.KEYCODE_DEL) {
                                    int s = urlBar.getSelectionStart();
                                    int e = urlBar.getSelectionEnd();
                                    if (s > 0 && s == e) {
                                        urlBar.getEditableText().delete(s - 1, s);
                                    } else if (s >= 0 && e > s) {
                                        urlBar.getEditableText().delete(s, e);
                                    }
                                } else {
                                    long now = SystemClock.uptimeMillis();
                                    urlBar.dispatchKeyEvent(new KeyEvent(now, now, KeyEvent.ACTION_DOWN, kc, 0));
                                    urlBar.dispatchKeyEvent(new KeyEvent(now, now, KeyEvent.ACTION_UP, kc, 0));
                                }
                            } else {
                                WebView target = (cursorView.cx < webHub.getWidth()) ? webHub : webApp;
                                if (kc == KeyEvent.KEYCODE_DEL) {
                                    String jsDel =
                                        "(function(){var el=document.activeElement;"
                                        + "if(!el)return;"
                                        + "if(document.execCommand&&document.execCommand('delete',false,null))return;"
                                        + "if('value' in el){var s=el.selectionStart!=null?el.selectionStart:el.value.length;"
                                        + "var e=el.selectionEnd!=null?el.selectionEnd:el.value.length;"
                                        + "if(s===e&&s>0)s--;el.value=el.value.slice(0,s)+el.value.slice(e);"
                                        + "try{el.setSelectionRange(s,s);}catch(_){}"
                                        + "el.dispatchEvent(new Event('input',{bubbles:true}));}})();";
                                    target.evaluateJavascript(jsDel, null);
                                } else if (kc == KeyEvent.KEYCODE_ENTER) {
                                    String jsEnter =
                                        "(function(){var el=document.activeElement;"
                                        + "if(!el)return;"
                                        + "var evInit={key:'Enter',code:'Enter',keyCode:13,which:13,bubbles:true,cancelable:true};"
                                        + "el.dispatchEvent(new KeyboardEvent('keydown',evInit));"
                                        + "el.dispatchEvent(new KeyboardEvent('keypress',evInit));"
                                        + "el.dispatchEvent(new KeyboardEvent('keyup',evInit));"
                                        + "if(el.form){var btn=el.form.querySelector('button[type=\"submit\"],input[type=\"submit\"]');"
                                        + "if(btn){btn.click();}else{try{el.form.submit();}catch(_){}}}})();";
                                    target.evaluateJavascript(jsEnter, null);
                                    long now = SystemClock.uptimeMillis();
                                    target.dispatchKeyEvent(new KeyEvent(now, now, KeyEvent.ACTION_DOWN, kc, 0));
                                    target.dispatchKeyEvent(new KeyEvent(now, now, KeyEvent.ACTION_UP, kc, 0));
                                } else {
                                    long now = SystemClock.uptimeMillis();
                                    target.dispatchKeyEvent(new KeyEvent(now, now, KeyEvent.ACTION_DOWN, kc, 0));
                                    target.dispatchKeyEvent(new KeyEvent(now, now, KeyEvent.ACTION_UP, kc, 0));
                                }
                            }
                        } catch (Exception ignored) {}
                        break;
                    }
                    case 'C': { // Typed UTF-8 character/string from PC keyboard
                        if (!rest.isEmpty()) {
                            hideSoftKeyboard();
                            if (urlBar.hasFocus()) {
                                int s = Math.max(0, urlBar.getSelectionStart());
                                int e = Math.max(0, urlBar.getSelectionEnd());
                                int start = Math.min(s, e);
                                int end = Math.max(s, e);
                                urlBar.getEditableText().replace(start, end, rest);
                            } else {
                                WebView target = (cursorView.cx < webHub.getWidth()) ? webHub : webApp;
                                String jsIns =
                                    "(function(t){var el=document.activeElement;"
                                    + "if(!el||el===document.body||el===document.documentElement){"
                                    + "el=document.querySelector('input[type=\"search\"],input[name=\"search_query\"],input[type=\"text\"],input:not([type]),textarea,[contenteditable=\"true\"]');"
                                    + "if(el)el.focus();}"
                                    + "if(!el)return;"
                                    + "if(document.execCommand&&document.execCommand('insertText',false,t))return;"
                                    + "if('value' in el){var s=el.selectionStart!=null?el.selectionStart:el.value.length;"
                                    + "var e=el.selectionEnd!=null?el.selectionEnd:el.value.length;"
                                    + "el.value=el.value.slice(0,s)+t+el.value.slice(e);"
                                    + "try{el.setSelectionRange(s+t.length,s+t.length);}catch(_){}"
                                    + "el.dispatchEvent(new Event('input',{bubbles:true}));}})(" + jsQuote(rest) + ");";
                                target.evaluateJavascript(jsIns, null);
                            }
                        }
                        break;
                    }
                    case 'L': { // Load URL directly in Zone 3
                        if (!rest.isEmpty()) {
                            navigateFromInput(rest);
                        }
                        break;
                    }
                    case 'V': { // Instant Phone Media Volume (0..100%)
                        try {
                            int pct = Math.max(0, Math.min(100, Integer.parseInt(rest.trim())));
                            AudioManager am = (AudioManager) getSystemService(Context.AUDIO_SERVICE);
                            if (am != null) {
                                int maxV = am.getStreamMaxVolume(AudioManager.STREAM_MUSIC);
                                int targetV = Math.round((pct / 100.0f) * maxV);
                                am.setStreamVolume(AudioManager.STREAM_MUSIC, targetV, 0);
                            }
                        } catch (Exception ignored) {}
                        break;
                    }
                    case 'B': { // Instant Phone Screen Brightness (2..255)
                        try {
                            int level = Math.max(2, Math.min(255, Integer.parseInt(rest.trim())));
                            lastKnownBrightness = level;
                            WindowManager.LayoutParams lp = getWindow().getAttributes();
                            lp.screenBrightness = Math.max(0.01f, level / 255.0f);
                            getWindow().setAttributes(lp);
                        } catch (Exception ignored) {}
                        break;
                    }
                    case 'P': { // Paste UTF-8 text from PC Clipboard (Base64 encoded)
                        try {
                            byte[] raw = Base64.decode(rest.trim(), Base64.DEFAULT);
                            String text = new String(raw, "UTF-8");
                            if (!text.isEmpty()) {
                                lastPcClip = text;
                                if (clipMgr != null) {
                                    clipMgr.setPrimaryClip(ClipData.newPlainText("PC", text));
                                }
                                hideSoftKeyboard();
                                if (urlBar.hasFocus()) {
                                    int s = Math.max(0, urlBar.getSelectionStart());
                                    int e = Math.max(0, urlBar.getSelectionEnd());
                                    urlBar.getEditableText().replace(Math.min(s, e), Math.max(s, e), text);
                                } else {
                                    WebView target = (cursorView.cx < webHub.getWidth()) ? webHub : webApp;
                                    String jsPaste =
                                        "(function(t){var el=document.activeElement;"
                                        + "if(!el||el===document.body||el===document.documentElement){"
                                        + "el=document.querySelector('input[type=\"search\"],input[name=\"search_query\"],input[type=\"text\"],input:not([type]),textarea,[contenteditable=\"true\"]');"
                                        + "if(el)el.focus();}"
                                        + "if(!el)return;"
                                        + "if(document.execCommand&&document.execCommand('insertText',false,t))return;"
                                        + "if('value' in el){var s=el.selectionStart!=null?el.selectionStart:el.value.length;"
                                        + "var e=el.selectionEnd!=null?el.selectionEnd:el.value.length;"
                                        + "el.value=el.value.slice(0,s)+t+el.value.slice(e);"
                                        + "try{el.setSelectionRange(s+t.length,s+t.length);}catch(_){}"
                                        + "el.dispatchEvent(new Event('input',{bubbles:true}));}})(" + jsQuote(text) + ");";
                                    target.evaluateJavascript(jsPaste, null);
                                }
                            }
                        } catch (Exception ignored) {}
                        break;
                    }
                    case 'S': { // Standby Black Dim mode synced with Windows Lock / Monitor Off
                        boolean on = rest.trim().equals("1");
                        setStandbyMode(on);
                        break;
                    }
                    case 'N': { // Live PC Now Playing push: active|playing|app|title|artist
                        String[] parts = rest.split("\\|", -1);
                        if (parts.length >= 5) {
                            boolean active = "1".equals(parts[0]);
                            boolean playing = "1".equals(parts[1]);
                            updateMediaDeckUi(active, playing, parts[2], parts[3], parts[4]);
                        }
                        break;
                    }
                    case 'A': { // Open native Android app (e.g. stock Camera)
                        if ("camera".equalsIgnoreCase(rest.trim())) {
                            openStockCamera();
                        }
                        break;
                    }
                }
            }
        });
    }

    private LinearLayout buildMediaDeckPanel() {
        LinearLayout panel = new LinearLayout(this);
        panel.setOrientation(LinearLayout.VERTICAL);
        panel.setBackgroundColor(Color.parseColor("#06091A"));
        panel.setPadding(dp(10), dp(10), dp(10), dp(8));
        panel.setClickable(true);

        // Header Row: Title + App Pill
        LinearLayout head = new LinearLayout(this);
        head.setOrientation(LinearLayout.HORIZONTAL);
        head.setGravity(Gravity.CENTER_VERTICAL);
        head.setLayoutParams(new LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT
        ));

        TextView headLbl = new TextView(this);
        headLbl.setText("✦ VIDEO / NHẠC ĐANG PHÁT");
        headLbl.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10.5f);
        headLbl.setTypeface(null, Typeface.BOLD);
        headLbl.setTextColor(Color.parseColor("#CBD5F5"));
        headLbl.setLayoutParams(new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        head.addView(headLbl);

        mediaAppBadge = new TextView(this);
        mediaAppBadge.setText("PC");
        mediaAppBadge.setTextSize(TypedValue.COMPLEX_UNIT_SP, 9.5f);
        mediaAppBadge.setTypeface(null, Typeface.BOLD);
        mediaAppBadge.setTextColor(Color.parseColor("#BAE6FD"));
        mediaAppBadge.setPadding(dp(7), dp(2), dp(7), dp(2));
        GradientDrawable appBg = new GradientDrawable();
        appBg.setColor(Color.parseColor("#141B3A"));
        appBg.setCornerRadius(dp(99));
        appBg.setStroke(dp(1), Color.parseColor("#38BDF8"));
        mediaAppBadge.setBackground(appBg);
        head.addView(mediaAppBadge);
        panel.addView(head);

        // Now Playing Glass Card
        LinearLayout card = new LinearLayout(this);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setPadding(dp(10), dp(9), dp(10), dp(9));
        GradientDrawable cardBg = new GradientDrawable();
        cardBg.setColor(Color.parseColor("#101633"));
        cardBg.setCornerRadius(dp(10));
        cardBg.setStroke(dp(1), Color.parseColor("#5B21B6"));
        card.setBackground(cardBg);
        LinearLayout.LayoutParams cardLp = new LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f
        );
        cardLp.setMargins(0, dp(7), 0, dp(8));
        card.setLayoutParams(cardLp);

        mediaStatusBadge = new TextView(this);
        mediaStatusBadge.setText("● CHƯA PHÁT");
        mediaStatusBadge.setTextSize(TypedValue.COMPLEX_UNIT_SP, 9.5f);
        mediaStatusBadge.setTypeface(null, Typeface.BOLD);
        mediaStatusBadge.setTextColor(Color.parseColor("#94A3B8"));
        card.addView(mediaStatusBadge);

        mediaTitleView = new TextView(this);
        mediaTitleView.setText("Chưa có video hoặc nhạc đang mở trên PC");
        mediaTitleView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
        mediaTitleView.setTypeface(null, Typeface.BOLD);
        mediaTitleView.setTextColor(Color.parseColor("#F8FAFC"));
        mediaTitleView.setMaxLines(3);
        mediaTitleView.setEllipsize(TextUtils.TruncateAt.END);
        LinearLayout.LayoutParams titleLp = new LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT
        );
        titleLp.setMargins(0, dp(5), 0, dp(4));
        mediaTitleView.setLayoutParams(titleLp);
        card.addView(mediaTitleView);

        mediaArtistView = new TextView(this);
        mediaArtistView.setText("Mở YouTube / Spotify trên PC để điều khiển trực tiếp");
        mediaArtistView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f);
        mediaArtistView.setTextColor(Color.parseColor("#7DD3FC"));
        mediaArtistView.setSingleLine(true);
        mediaArtistView.setEllipsize(TextUtils.TruncateAt.END);
        card.addView(mediaArtistView);
        panel.addView(card);

        // Large 3-Button Video / Media Transport Controls
        LinearLayout ctrlRow = new LinearLayout(this);
        ctrlRow.setOrientation(LinearLayout.HORIZONTAL);
        ctrlRow.setGravity(Gravity.CENTER_VERTICAL);
        LinearLayout.LayoutParams ctrlLp = new LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, dp(46)
        );
        ctrlLp.setMargins(0, 0, 0, dp(8));
        ctrlRow.setLayoutParams(ctrlLp);

        Button prevBtn = makeDeckActionBtn("⏮", Color.parseColor("#141B3A"), Color.parseColor("#38BDF8"), Color.parseColor("#E2E8F0"), 17f);
        prevBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { sendPcActionAsync("media_prev"); }
        });
        LinearLayout.LayoutParams prevLp = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1f);
        prevLp.setMargins(0, 0, dp(6), 0);
        prevBtn.setLayoutParams(prevLp);
        ctrlRow.addView(prevBtn);

        mediaPlayBtn = makeDeckActionBtn("▶", Color.parseColor("#1E1B4B"), Color.parseColor("#C084FC"), Color.WHITE, 19f);
        mediaPlayBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) {
                mediaIsPlaying = !mediaIsPlaying;
                mediaPlayBtn.setText(mediaIsPlaying ? "❚❚" : "▶");
                sendPcActionAsync("media_play_pause");
            }
        });
        LinearLayout.LayoutParams playLp = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1.35f);
        playLp.setMargins(0, 0, dp(6), 0);
        mediaPlayBtn.setLayoutParams(playLp);
        ctrlRow.addView(mediaPlayBtn);

        Button nextBtn = makeDeckActionBtn("⏭", Color.parseColor("#141B3A"), Color.parseColor("#38BDF8"), Color.parseColor("#E2E8F0"), 17f);
        nextBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { sendPcActionAsync("media_next"); }
        });
        nextBtn.setLayoutParams(new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1f));
        ctrlRow.addView(nextBtn);
        panel.addView(ctrlRow);

        // Quick Actions Row: Mở Camera + Khóa PC
        LinearLayout actRow = new LinearLayout(this);
        actRow.setOrientation(LinearLayout.HORIZONTAL);
        LinearLayout.LayoutParams actLp = new LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, dp(40)
        );
        actLp.setMargins(0, 0, 0, dp(6));
        actRow.setLayoutParams(actLp);

        Button camBtn = makeDeckActionBtn("📷 Mở Camera", Color.parseColor("#0D2B26"), Color.parseColor("#34D399"), Color.parseColor("#A7F3D0"), 12f);
        camBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { openStockCamera(); }
        });
        LinearLayout.LayoutParams camLp = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1.25f);
        camLp.setMargins(0, 0, dp(6), 0);
        camBtn.setLayoutParams(camLp);
        actRow.addView(camBtn);

        Button lockBtn = makeDeckActionBtn("🔒 Khóa PC", Color.parseColor("#2B111C"), Color.parseColor("#FB7185"), Color.parseColor("#FECDD3"), 12f);
        lockBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { sendPcActionAsync("lock_pc"); }
        });
        lockBtn.setLayoutParams(new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1f));
        actRow.addView(lockBtn);
        panel.addView(actRow);

        // Subtle Swipe Hint
        TextView hint = new TextView(this);
        hint.setText("◂ Lướt sang trái hoặc bấm Web để quay lại YouTube");
        hint.setTextSize(TypedValue.COMPLEX_UNIT_SP, 9.5f);
        hint.setTextColor(Color.parseColor("#64748B"));
        hint.setGravity(Gravity.CENTER);
        panel.addView(hint);

        return panel;
    }

    private Button makeDeckActionBtn(String text, int fillColor, int borderColor, int textColor, float sp) {
        Button b = new Button(this);
        b.setText(text);
        b.setAllCaps(false);
        b.setTextSize(TypedValue.COMPLEX_UNIT_SP, sp);
        b.setTypeface(null, Typeface.BOLD);
        b.setTextColor(textColor);
        b.setPadding(dp(4), 0, dp(4), 0);
        b.setMinWidth(0);
        b.setMinimumWidth(0);
        b.setMinHeight(0);
        b.setMinimumHeight(0);
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(fillColor);
        bg.setCornerRadius(dp(9));
        bg.setStroke(dp(1), borderColor);
        b.setBackground(bg);
        return b;
    }

    private void showMediaDeck(boolean show) {
        if (mediaDeckView == null || mediaDeckVisible == show) return;
        mediaDeckVisible = show;
        int w = zone3Container.getWidth();
        if (w <= 0) w = dp(280);
        if (show) {
            mediaDeckView.setVisibility(View.VISIBLE);
            mediaDeckView.setTranslationX(-w * 0.35f);
            mediaDeckView.setAlpha(0f);
            mediaDeckView.animate().translationX(0f).alpha(1f).setDuration(190).start();
            if (mediaTabBtn != null) mediaTabBtn.setText("Web");
        } else {
            mediaDeckView.animate().translationX(-w * 0.35f).alpha(0f).setDuration(170).withEndAction(new Runnable() {
                @Override public void run() {
                    if (!mediaDeckVisible) {
                        mediaDeckView.setVisibility(View.GONE);
                        mediaDeckView.setTranslationX(0f);
                        mediaDeckView.setAlpha(1f);
                    }
                }
            }).start();
            if (mediaTabBtn != null) mediaTabBtn.setText("♪");
        }
    }

    private void updateMediaDeckUi(boolean active, boolean playing, String app, String title, String artist) {
        mediaIsPlaying = playing;
        if (mediaPlayBtn != null) {
            mediaPlayBtn.setText(playing ? "❚❚" : "▶");
        }
        if (mediaAppBadge != null) {
            mediaAppBadge.setText((app != null && !app.isEmpty()) ? app : "PC");
        }
        if (mediaStatusBadge != null) {
            if (!active) {
                mediaStatusBadge.setText("● CHƯA PHÁT");
                mediaStatusBadge.setTextColor(Color.parseColor("#94A3B8"));
            } else if (playing) {
                mediaStatusBadge.setText("▶ ĐANG PHÁT");
                mediaStatusBadge.setTextColor(Color.parseColor("#34D399"));
            } else {
                mediaStatusBadge.setText("❚❚ TẠM DỪNG");
                mediaStatusBadge.setTextColor(Color.parseColor("#FDE047"));
            }
        }
        if (mediaTitleView != null) {
            mediaTitleView.setText((active && title != null && !title.isEmpty())
                ? title : "Chưa có video hoặc nhạc đang mở trên PC");
        }
        if (mediaArtistView != null) {
            mediaArtistView.setText((active && artist != null && !artist.isEmpty())
                ? artist : "Mở YouTube / Spotify trên PC để điều khiển trực tiếp");
        }
        if (mediaTabBtn != null && !mediaDeckVisible) {
            mediaTabBtn.setText(playing ? "▶" : "♪");
        }
    }

    private void sendPcActionAsync(final String action) {
        new Thread(new Runnable() {
            @Override public void run() {
                String body = "{\"action\":" + jsQuote(action) + "}";
                if (!postJson("http://127.0.0.1:8765/api/pc/action", body)) {
                    postJson("http://192.168.0.102:8765/api/pc/action", body);
                }
            }
        }).start();
    }

    private void openStockCamera() {
        try {
            Intent intent = new Intent(Intent.ACTION_MAIN);
            intent.setComponent(new ComponentName("com.sec.android.app.camera", "com.sec.android.app.camera.Camera"));
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            startActivity(intent);
        } catch (Exception e) {
            try {
                Intent fallback = new Intent("android.media.action.STILL_IMAGE_CAMERA");
                fallback.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
                startActivity(fallback);
            } catch (Exception ignored) {}
        }
    }

    // Horizontal swipe detector for Zone 3: Swipe right -> Media & Camera Deck, Swipe left -> WebView!
    private class SwipeableZone3Layout extends FrameLayout {
        private float downX = 0f;
        private float downY = 0f;
        private boolean handledSwipe = false;

        SwipeableZone3Layout(Context ctx) {
            super(ctx);
        }

        @Override
        public boolean onInterceptTouchEvent(MotionEvent ev) {
            switch (ev.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                    downX = ev.getX();
                    downY = ev.getY();
                    handledSwipe = false;
                    break;
                case MotionEvent.ACTION_MOVE:
                    if (!handledSwipe) {
                        float dx = ev.getX() - downX;
                        float dy = ev.getY() - downY;
                        if (Math.abs(dx) > Math.abs(dy) * 1.75f) {
                            if (!mediaDeckVisible && dx > dp(65) && (webApp == null || webApp.getScrollX() == 0)) {
                                handledSwipe = true;
                                showMediaDeck(true);
                                return true;
                            } else if (mediaDeckVisible && dx < -dp(55)) {
                                handledSwipe = true;
                                showMediaDeck(false);
                                return true;
                            }
                        }
                    }
                    break;
            }
            return super.onInterceptTouchEvent(ev);
        }
    }

    private void setStandbyMode(boolean dim) {
        if (standbyOverlay == null) return;
        WindowManager.LayoutParams lp = getWindow().getAttributes();
        if (dim) {
            standbyOverlay.setVisibility(View.VISIBLE);
            lp.screenBrightness = 0.01f;
        } else {
            standbyOverlay.setVisibility(View.GONE);
            lp.screenBrightness = lastKnownBrightness >= 2
                ? Math.max(0.01f, lastKnownBrightness / 255.0f)
                : WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE;
        }
        getWindow().setAttributes(lp);
        applyImmersiveMode();
    }

    // ===== ZERO-ADB-POLLING TELEMETRY PUSH (EVERY 6s TO PC HUB) =====
    private void startTelemetryReporter() {
        telemetryThread = new Thread(new Runnable() {
            @Override
            public void run() {
                while (kvmRunning) {
                    try {
                        pushPhoneReportOnce();
                    } catch (Exception ignored) {}
                    try { Thread.sleep(6000); } catch (InterruptedException ignored) {}
                }
            }
        }, "PcHubTelemetryPush");
        telemetryThread.setDaemon(true);
        telemetryThread.start();
    }

    private void pushPhoneReportOnce() {
        Intent bat = registerReceiver(null, new IntentFilter(Intent.ACTION_BATTERY_CHANGED));
        int cap = 0;
        int voltMv = 0;
        float tempC = 0f;
        if (bat != null) {
            int lv = bat.getIntExtra(BatteryManager.EXTRA_LEVEL, -1);
            int sc = bat.getIntExtra(BatteryManager.EXTRA_SCALE, 100);
            if (lv >= 0 && sc > 0) cap = Math.round((lv * 100.0f) / sc);
            voltMv = bat.getIntExtra(BatteryManager.EXTRA_VOLTAGE, 0);
            int t = bat.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, 0);
            tempC = t / 10.0f;
        }
        int curMa = 0;
        try {
            BatteryManager bm = (BatteryManager) getSystemService(Context.BATTERY_SERVICE);
            if (bm != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
                int raw = bm.getIntProperty(BatteryManager.BATTERY_PROPERTY_CURRENT_NOW);
                if (raw != Integer.MIN_VALUE) {
                    curMa = Math.abs(raw) > 10000 ? Math.round(raw / 1000.0f) : raw;
                }
            }
        } catch (Exception ignored) {}

        int volPct = 50;
        boolean muted = false;
        try {
            AudioManager am = (AudioManager) getSystemService(Context.AUDIO_SERVICE);
            if (am != null) {
                int maxV = Math.max(1, am.getStreamMaxVolume(AudioManager.STREAM_MUSIC));
                int curV = am.getStreamVolume(AudioManager.STREAM_MUSIC);
                volPct = Math.round((curV * 100.0f) / maxV);
                muted = curV == 0;
            }
        } catch (Exception ignored) {}

        int bright = lastKnownBrightness;
        if (bright < 2) {
            try {
                bright = Settings.System.getInt(getContentResolver(), Settings.System.SCREEN_BRIGHTNESS, 110);
            } catch (Exception ignored) {
                bright = 110;
            }
        }
        boolean land = getResources().getConfiguration().orientation == Configuration.ORIENTATION_LANDSCAPE;

        String json = "{"
            + "\"capacity\":" + cap + ","
            + "\"voltage_mv\":" + voltMv + ","
            + "\"current_ma\":" + curMa + ","
            + "\"temp_c\":" + tempC + ","
            + "\"brightness\":" + Math.max(2, Math.min(255, bright)) + ","
            + "\"volume\":" + volPct + ","
            + "\"muted\":" + muted + ","
            + "\"landscape\":" + land
            + "}";

        if (!postJson("http://127.0.0.1:8765/api/phone/report", json)) {
            postJson("http://192.168.0.102:8765/api/phone/report", json);
        }
    }

    // ===== 2-WAY PHONE -> PC CLIPBOARD BRIDGE (IN-MEMORY ONLY) =====
    private void setupClipboardSync() {
        try {
            clipMgr = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
            if (clipMgr == null) return;
            clipListener = new ClipboardManager.OnPrimaryClipChangedListener() {
                @Override
                public void onPrimaryClipChanged() {
                    try {
                        ClipData cd = clipMgr.getPrimaryClip();
                        if (cd == null || cd.getItemCount() == 0) return;
                        CharSequence cs = cd.getItemAt(0).coerceToText(MainActivity.this);
                        if (cs == null) return;
                        final String text = cs.toString();
                        if (text.isEmpty() || text.length() > 32768 || text.equals(lastPcClip)) return;
                        lastPcClip = text;
                        new Thread(new Runnable() {
                            @Override public void run() {
                                String body = "{\"text\":" + jsQuote(text) + "}";
                                if (!postJson("http://127.0.0.1:8765/api/clipboard", body)) {
                                    postJson("http://192.168.0.102:8765/api/clipboard", body);
                                }
                            }
                        }).start();
                    } catch (Exception ignored) {}
                }
            };
            clipMgr.addPrimaryClipChangedListener(clipListener);
        } catch (Exception ignored) {}
    }

    private boolean postJson(String urlStr, String json) {
        HttpURLConnection conn = null;
        try {
            conn = (HttpURLConnection) new URL(urlStr).openConnection();
            conn.setRequestMethod("POST");
            conn.setConnectTimeout(1800);
            conn.setReadTimeout(1800);
            conn.setDoOutput(true);
            conn.setRequestProperty("Content-Type", "application/json; charset=utf-8");
            byte[] bytes = json.getBytes("UTF-8");
            OutputStream os = conn.getOutputStream();
            os.write(bytes);
            os.flush();
            os.close();
            int code = conn.getResponseCode();
            return code >= 200 && code < 300;
        } catch (Exception e) {
            return false;
        } finally {
            if (conn != null) conn.disconnect();
        }
    }

    private float[] parseXY(String s) {
        String[] p = s.split(" ");
        if (p.length < 2) return null;
        try {
            return new float[] { Float.parseFloat(p[0]), Float.parseFloat(p[1]) };
        } catch (Exception e) {
            return null;
        }
    }

    private void dispatchVirtualTouch(int action, float x, float y) {
        long now = SystemClock.uptimeMillis();
        MotionEvent ev = MotionEvent.obtain(mouseDownTime, now, action, x, y, 0);
        ev.setSource(InputDevice.SOURCE_TOUCHSCREEN);
        splitRoot.dispatchTouchEvent(ev);
        ev.recycle();
    }

    private boolean dispatchVirtualScroll(float x, float y, float vscrollTicks) {
        long now = SystemClock.uptimeMillis();
        MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[1];
        props[0] = new MotionEvent.PointerProperties();
        props[0].id = 0;
        props[0].toolType = MotionEvent.TOOL_TYPE_MOUSE;

        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[1];
        coords[0] = new MotionEvent.PointerCoords();
        coords[0].x = x;
        coords[0].y = y;
        coords[0].setAxisValue(MotionEvent.AXIS_VSCROLL, vscrollTicks);

        MotionEvent ev = MotionEvent.obtain(
            now, now,
            MotionEvent.ACTION_SCROLL,
            1, props, coords,
            0, 0, 1.0f, 1.0f, 0, 0,
            InputDevice.SOURCE_MOUSE, 0
        );
        boolean handled = splitRoot.dispatchGenericMotionEvent(ev);
        ev.recycle();
        return handled;
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        applyImmersiveMode();
        loadHubFromIntent(intent);
    }

    @Override
    protected void onResume() {
        super.onResume();
        applyImmersiveMode();
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (hasFocus) applyImmersiveMode();
    }

    private void applyImmersiveMode() {
        View decor = getWindow().getDecorView();
        decor.setSystemUiVisibility(
            View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
            | View.SYSTEM_UI_FLAG_LAYOUT_STABLE
            | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
            | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
            | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
            | View.SYSTEM_UI_FLAG_FULLSCREEN
        );
    }

    @Override
    public void onBackPressed() {
        // Keep Back locked inside Zone 3 — never accidentally exit PC Hub!
        if (customVideoView != null && customVideoCallback != null) {
            customVideoCallback.onCustomViewHidden();
        } else if (webApp != null && webApp.canGoBack()) {
            webApp.goBack();
        }
    }

    @Override
    protected void onDestroy() {
        kvmRunning = false;
        uiHandler.removeCallbacks(hubRetryRunnable);
        uiHandler.removeCallbacks(hideImeRunnable);
        if (clipMgr != null && clipListener != null) {
            try { clipMgr.removePrimaryClipChangedListener(clipListener); } catch (Exception ignored) {}
        }
        super.onDestroy();
    }

    // ===== 60FPS COSMIC POINTER CURSOR OVERLAY =====
    private static class CursorOverlayView extends View {
        float cx = 640f;
        float cy = 360f;
        boolean visible = false;

        private final Paint fillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint strokePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint glowPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Path arrowPath = new Path();

        CursorOverlayView(Context ctx) {
            super(ctx);
            fillPaint.setColor(Color.WHITE);
            fillPaint.setStyle(Paint.Style.FILL);

            strokePaint.setColor(Color.parseColor("#040612"));
            strokePaint.setStyle(Paint.Style.STROKE);
            strokePaint.setStrokeWidth(2.6f);
            strokePaint.setStrokeJoin(Paint.Join.ROUND);

            glowPaint.setColor(Color.parseColor("#6638BDF8"));
            glowPaint.setStyle(Paint.Style.STROKE);
            glowPaint.setStrokeWidth(6.5f);
            glowPaint.setStrokeJoin(Paint.Join.ROUND);

            // Crisp pointer arrow (24px tall)
            arrowPath.moveTo(0f, 0f);
            arrowPath.lineTo(0f, 26f);
            arrowPath.lineTo(7f, 20f);
            arrowPath.lineTo(12f, 30f);
            arrowPath.lineTo(16f, 28f);
            arrowPath.lineTo(11f, 18f);
            arrowPath.lineTo(19f, 18f);
            arrowPath.close();
        }

        void setCursor(float x, float y, boolean show) {
            cx = Math.max(0f, Math.min(getWidth() > 0 ? getWidth() - 1 : 1279f, x));
            cy = Math.max(0f, Math.min(getHeight() > 0 ? getHeight() - 1 : 719f, y));
            visible = show;
            invalidate();
        }

        void hideCursor() {
            if (visible) {
                visible = false;
                invalidate();
            }
        }

        @Override
        protected void onDraw(Canvas canvas) {
            if (!visible) return;
            canvas.save();
            canvas.translate(cx, cy);
            canvas.drawPath(arrowPath, glowPaint);
            canvas.drawPath(arrowPath, strokePaint);
            canvas.drawPath(arrowPath, fillPaint);
            canvas.restore();
        }

        @Override
        public boolean onTouchEvent(MotionEvent event) {
            return false; // Always pass real touches through!
        }
    }
}
