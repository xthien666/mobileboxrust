package com.pchub.kiosk;

import android.app.Activity;
import android.app.ActivityManager;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.SharedPreferences;
import android.content.res.Configuration;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Color;
import android.graphics.Matrix;
import android.graphics.SurfaceTexture;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.hardware.Camera;
import android.media.AudioManager;
import android.net.Uri;
import android.os.BatteryManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Looper;
import android.os.Message;
import android.os.SystemClock;
import android.provider.Settings;
import android.text.InputType;
import android.text.TextUtils;
import android.util.Base64;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.ScaleGestureDetector;
import android.view.Surface;
import android.view.TextureView;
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
import android.webkit.WebResourceResponse;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.Button;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.BufferedReader;
import java.io.ByteArrayInputStream;
import java.io.DataInputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.net.URL;
import java.net.URLDecoder;
import java.text.SimpleDateFormat;
import java.util.Date;
import java.util.List;
import java.util.Locale;

public class MainActivity extends Activity {
    private static final String HUB_USB = "http://127.0.0.1:8765/?layout=pane";
    private static final String KVM_HOST_USB = "127.0.0.1";
    private static final int HUB_PORT = 8765;
    private static final int KVM_PORT = 8766;
    private static final String PREFS_NAME = "pchub_kiosk_prefs";
    private static final String PREF_LAN_HOST = "lan_host";
    private static final String DEFAULT_ZONE3_URL = "https://m.youtube.com";
    private static final String DEFAULT_GOOGLE_URL = "https://www.google.com";
    private static final int DEFAULT_BRIGHTNESS = 128; // 50% sustained readability target

    private LinearLayout splitRoot;
    private WebView webHub;
    private View centerDivider;
    private LinearLayout zone3Pane;
    private WebView webApp;
    private WebView webGoogle;
    private boolean webGoogleLoaded = false;
    private FrameLayout zone3Container;
    private EditText urlBar;
    private CursorOverlayView cursorView;
    private HandOverlayView handOverlayView;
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

    // 4-Tab Swipeable Zone 3 Deck: 0 = YouTube, 1 = TikTok PC Stream, 2 = Google/Web, 3 = Media & Cam
    private int zone3Page = 0;
    private volatile boolean zone3YtIsShorts = false;
    private FrameLayout tiktokPage;
    private FrameLayout tiktokFrame;
    private ImageView tiktokStreamView;
    private LinearLayout tiktokIdleOverlay;
    private TextView tiktokStreamStatusTxt;
    private volatile boolean tiktokStreamRunning = false;
    private Thread tiktokStreamThread;
    private volatile HttpURLConnection activeStreamConn = null;
    private Button tiktokAudioBtn;
    private Button tiktokProxBtn;
    private Button tiktokZoomBtn;
    private float tiktokZoomScale = 1.0f;
    private float tiktokPanX = 0f;
    private float tiktokPanY = 0f;
    private boolean tiktokManualCleanUi = false;
    private boolean tiktokCleanUiActive = false;
    private ScaleGestureDetector tiktokScaleDetector;
    private Button toolbarGestureBtn;
    private TextView gestureToastView;
    private TextView handPoseBadge;
    private ProximityGestureEngine proximityEngine;
    private PhoneCameraStreamer phoneCamStreamer;
    private volatile boolean shieldEcoPausedCam = false;
    // Hybrid gesture modes: 2 = Phone Front-Cam -> PC MediaPipe v2.7, 1 = Eco STK3013 (<1mA), 0 = OFF
    private static final int GESTURE_OFF = 0;
    private static final int GESTURE_ECO_PROX = 1;
    private static final int GESTURE_CAMERA = 2;
    private volatile int gestureMode = GESTURE_CAMERA;
    private volatile boolean tiktokAudioOn = true;
    private final TikTokAudioEngine tiktokAudioEngine = new TikTokAudioEngine();
    private Bitmap tiktokBufA = null;
    private Bitmap tiktokBufB = null;
    private boolean tiktokUseBufA = true;
    private long lastTapTikTokMs = 0L;
    private Button tasksTabBtn;
    private LinearLayout taskManagerPane;
    private LinearLayout taskListBox;
    private TextView taskRamLabel;
    private View taskRamFill;
    private TextView taskStatusLine;
    private boolean taskManagerVisible = false;
    private TextView powerShieldBanner;
    private long lastShieldBannerMs = 0L;
    private long lastTikTokWheelMs = 0L;
    private int lastCamPreviewW = 640;
    private int lastCamPreviewH = 480;
    private int lastCamOrient = 0;

    // Embedded In-Zone-3 Hardware Camera (serialized on dedicated thread -> zero race/crash!)
    private FrameLayout cameraPane;
    private TextureView cameraTexture;
    private TextView cameraStatusTxt;
    private Button cameraSwitchBtn;
    private Camera activeCamera;
    private HandlerThread cameraThread;
    private Handler cameraHandler;
    private final Object cameraLock = new Object();
    private volatile boolean cameraVisible = false;
    private volatile int currentCameraFacing = Camera.CameraInfo.CAMERA_FACING_FRONT;
    private volatile boolean takingPicture = false;
    private volatile SurfaceTexture pendingSurface = null;

    private View customVideoView;
    private WebChromeClient.CustomViewCallback customVideoCallback;

    private final Handler uiHandler = new Handler(Looper.getMainLooper());
    private String currentHubUrl = HUB_USB;
    private boolean triedHubLan = false;
    private volatile boolean kvmRunning = true;
    private volatile Socket activeKvmSocket = null;
    private Thread kvmThread;
    private Thread telemetryThread;
    private volatile int lastKnownBrightness = DEFAULT_BRIGHTNESS;
    private volatile int userTargetBrightness = DEFAULT_BRIGHTNESS;
    private volatile boolean shieldDimmedBrightness = false;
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
        return JSONObject.quote(s == null ? "" : s);
    }

    private String getConfiguredLanHost() {
        try {
            SharedPreferences sp = getSharedPreferences(PREFS_NAME, MODE_PRIVATE);
            String host = sp.getString(PREF_LAN_HOST, "");
            return isPrivateLanHost(host) ? host : "";
        } catch (Exception ignored) {
            return "";
        }
    }

    private void saveLanHostIfPrivate(String host) {
        if (!isPrivateLanHost(host)) return;
        try {
            getSharedPreferences(PREFS_NAME, MODE_PRIVATE)
                .edit()
                .putString(PREF_LAN_HOST, host)
                .apply();
        } catch (Exception ignored) {}
    }

    private String getLanBaseUrl() {
        String h = getConfiguredLanHost();
        return h.isEmpty() ? "" : ("http://" + h + ":" + HUB_PORT);
    }

    private static boolean isPrivateLanHost(String host) {
        if (host == null || host.isEmpty()) return false;
        if (host.startsWith("192.168.") || host.startsWith("10.")) return true;
        if (host.startsWith("172.")) {
            String[] p = host.split("\\.");
            if (p.length == 4) {
                try {
                    int b = Integer.parseInt(p[1]);
                    return b >= 16 && b <= 31;
                } catch (Exception ignored) {}
            }
        }
        return false;
    }

    private static boolean isTrustedHubUrl(String urlStr) {
        if (urlStr == null) return false;
        try {
            Uri uri = Uri.parse(urlStr);
            String scheme = uri.getScheme();
            String host = uri.getHost();
            if (!"http".equalsIgnoreCase(scheme) && !"https".equalsIgnoreCase(scheme)) return false;
            if (host == null) return false;
            return "127.0.0.1".equals(host) || "localhost".equalsIgnoreCase(host) || isPrivateLanHost(host);
        } catch (Exception ignored) {
            return false;
        }
    }

    private static boolean isTrustedMediaOrigin(Uri origin) {
        if (origin == null) return false;
        String host = origin.getHost();
        if (host == null) return false;
        String h = host.toLowerCase(Locale.US);
        return "127.0.0.1".equals(h)
            || "localhost".equals(h)
            || h.equals("youtube.com") || h.endsWith(".youtube.com")
            || h.equals("messenger.com") || h.endsWith(".messenger.com")
            || h.equals("facebook.com") || h.endsWith(".facebook.com");
    }

    private boolean postHubApi(String path, String jsonBody) {
        if (postJson("http://127.0.0.1:" + HUB_PORT + path, jsonBody)) {
            return true;
        }
        String lanBase = getLanBaseUrl();
        return !lanBase.isEmpty() && postJson(lanBase + path, jsonBody);
    }

    private String getHubApi(String path) {
        String resp = getUrlText("http://127.0.0.1:" + HUB_PORT + path);
        if (resp != null) return resp;
        String lanBase = getLanBaseUrl();
        return lanBase.isEmpty() ? null : getUrlText(lanBase + path);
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
        centerDivider = new View(this);
        centerDivider.setBackgroundColor(Color.parseColor("#4C1D95"));
        centerDivider.setLayoutParams(new LinearLayout.LayoutParams(dp(1), ViewGroup.LayoutParams.MATCH_PARENT));
        splitRoot.addView(centerDivider);

        // ===== RIGHT PANE (44%): LOCKED-IN ZONE 3 (YOUTUBE / WEB / MESSENGER / CAMERA) =====
        zone3Pane = new LinearLayout(this);
        zone3Pane.setOrientation(LinearLayout.VERTICAL);
        zone3Pane.setBackgroundColor(Color.parseColor("#06091A"));
        zone3Pane.setLayoutParams(new LinearLayout.LayoutParams(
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
            @Override public void onClick(View v) {
                showTaskManager(false);
                closeEmbeddedCamera();
                switchZone3Page(0, 1);
                String u = webApp != null ? webApp.getUrl() : null;
                if (u == null || u.isEmpty() || "about:blank".equals(u) || !u.toLowerCase().contains("youtube.com")) {
                    if (webApp != null) webApp.loadUrl(DEFAULT_ZONE3_URL);
                }
            }
        }));
        bar.addView(makeToolBtn("Web", Color.parseColor("#38BDF8"), Color.parseColor("#7DD3FC"), new View.OnClickListener() {
            @Override public void onClick(View v) {
                showTaskManager(false);
                closeEmbeddedCamera();
                switchZone3Page(2, -1);
            }
        }));
        bar.addView(makeToolBtn("Mess", Color.parseColor("#60A5FA"), Color.parseColor("#93C5FD"), new View.OnClickListener() {
            @Override public void onClick(View v) {
                showTaskManager(false);
                closeEmbeddedCamera();
                switchZone3Page(2, -1);
                if (webGoogle != null) {
                    webGoogleLoaded = true;
                    webGoogle.loadUrl("https://www.messenger.com");
                }
            }
        }));
        bar.addView(makeToolBtn("◁", Color.parseColor("#475569"), Color.parseColor("#E2E8F0"), new View.OnClickListener() {
            @Override public void onClick(View v) {
                WebView activeWv = getActiveZone3WebView();
                if (taskManagerVisible) {
                    showTaskManager(false);
                } else if (cameraVisible) {
                    closeEmbeddedCamera();
                } else if (customVideoView != null && customVideoCallback != null) {
                    customVideoCallback.onCustomViewHidden();
                } else if ((zone3Page == 0 || zone3Page == 2) && activeWv != null && activeWv.canGoBack()) {
                    activeWv.goBack();
                } else if (zone3Page != 0) {
                    switchZone3Page(0, 1);
                }
            }
        }));
        bar.addView(makeToolBtn("↻", Color.parseColor("#475569"), Color.parseColor("#E2E8F0"), new View.OnClickListener() {
            @Override public void onClick(View v) {
                if (zone3Page == 1) {
                    startTikTokPcStream(true);
                } else {
                    WebView activeWv = getActiveZone3WebView();
                    if (activeWv != null) activeWv.reload();
                }
            }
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

        // Whole-Hub AI Hand Gesture toggle button (🖐) right on Top Zone 3 Toolbar!
        toolbarGestureBtn = makeToolBtn("🖐", Color.parseColor("#38BDF8"), Color.parseColor("#BAE6FD"), new View.OnClickListener() {
            @Override public void onClick(View v) { toggleGestureModeFromUser(); }
        });
        bar.addView(toolbarGestureBtn);

        // Quick 1-tap cycle button for Media deck (Page 3)
        mediaTabBtn = makeToolBtn("♪", Color.parseColor("#C084FC"), Color.parseColor("#E9D5FF"), new View.OnClickListener() {
            @Override public void onClick(View v) {
                showTaskManager(false);
                closeEmbeddedCamera();
                switchZone3Page(zone3Page == 3 ? 0 : 3, zone3Page == 3 ? 1 : -1);
            }
        });
        bar.addView(mediaTabBtn);

        // Multitasking / Background Task Manager button (▣)
        tasksTabBtn = makeToolBtn("▣", Color.parseColor("#38BDF8"), Color.parseColor("#BAE6FD"), new View.OnClickListener() {
            @Override public void onClick(View v) {
                closeEmbeddedCamera();
                showTaskManager(!taskManagerVisible);
            }
        });
        ((LinearLayout.LayoutParams) tasksTabBtn.getLayoutParams()).setMargins(0, 0, 0, 0);
        bar.addView(tasksTabBtn);

        zone3Pane.addView(bar);

        // Zone 3 Swipeable 3-Page Container: Page 0 = Web/YT, Page 1 = TikTok (9:16), Page 2 = Media & Camera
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

        // Page 2: Dedicated Google/Web WebView (lazy-loaded on first switch, zero reload when switching YT <-> Google!)
        webGoogle = new WebView(this);
        webGoogle.setBackgroundColor(Color.parseColor("#040612"));
        webGoogle.setVisibility(View.GONE);
        webGoogle.setLayoutParams(new FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT
        ));
        configureZone3WebView(webGoogle);
        webGoogle.onPause();
        zone3Container.addView(webGoogle);

        // Page 1: True 9:16 TikTok Container strictly inside Zone 3 (NEVER exits PC Hub!)
        tiktokPage = buildTikTok916Page();
        tiktokPage.setVisibility(View.GONE);
        zone3Container.addView(tiktokPage, new FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT
        ));

        // Page 2: Spacious Cosmic Media & Camera Panel
        mediaDeckView = buildMediaDeckPanel();
        mediaDeckView.setVisibility(View.GONE);
        zone3Container.addView(mediaDeckView, new FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT
        ));

        // Embedded Native Hardware Camera strictly locked INSIDE Zone 3 (true undistorted aspect ratio!)
        cameraPane = buildEmbeddedCameraPane();
        cameraPane.setVisibility(View.GONE);
        zone3Container.addView(cameraPane, new FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT
        ));

        // Multitasking / Background Task Manager Drawer inside Zone 3
        taskManagerPane = buildTaskManagerPane();
        taskManagerPane.setVisibility(View.GONE);
        zone3Container.addView(taskManagerPane, new FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT
        ));

        // Floating Proximity Gesture Feedback Pill inside Zone 3
        gestureToastView = new TextView(this);
        gestureToastView.setVisibility(View.GONE);
        gestureToastView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        gestureToastView.setTypeface(null, Typeface.BOLD);
        gestureToastView.setTextColor(Color.parseColor("#E0F2FE"));
        gestureToastView.setGravity(Gravity.CENTER);
        gestureToastView.setPadding(dp(14), dp(7), dp(14), dp(7));
        GradientDrawable gtBg = new GradientDrawable();
        gtBg.setColor(Color.parseColor("#EE0B1228"));
        gtBg.setCornerRadius(dp(14));
        gtBg.setStroke(dp(1), Color.parseColor("#38BDF8"));
        gestureToastView.setBackground(gtBg);
        FrameLayout.LayoutParams gtLp = new FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT
        );
        gtLp.gravity = Gravity.TOP | Gravity.CENTER_HORIZONTAL;
        gtLp.setMargins(0, dp(12), 0, 0);
        zone3Container.addView(gestureToastView, gtLp);

        // Live subtle 21-keypoint hand pose indicator badge (top-right inside Zone 3)
        handPoseBadge = new TextView(this);
        handPoseBadge.setVisibility(View.GONE);
        handPoseBadge.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10f);
        handPoseBadge.setTypeface(null, Typeface.BOLD);
        handPoseBadge.setTextColor(Color.parseColor("#BAE6FD"));
        handPoseBadge.setPadding(dp(7), dp(3), dp(7), dp(3));
        GradientDrawable hpBg = new GradientDrawable();
        hpBg.setColor(Color.parseColor("#CC071224"));
        hpBg.setCornerRadius(dp(9));
        hpBg.setStroke(dp(1), Color.parseColor("#38BDF8"));
        handPoseBadge.setBackground(hpBg);
        FrameLayout.LayoutParams hpLp = new FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT
        );
        hpLp.gravity = Gravity.TOP | Gravity.END;
        hpLp.setMargins(0, dp(6), dp(36), 0);
        zone3Container.addView(handPoseBadge, hpLp);

        zone3Pane.addView(zone3Container);

        splitRoot.addView(zone3Pane);

        root.addView(splitRoot);

        // ===== ZONE-3 PC WEBCAM HAND CONTROL v2.6 OVERLAY =====
        handOverlayView = new HandOverlayView(this);
        handOverlayView.setLayoutParams(new FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT
        ));
        root.addView(handOverlayView);

        // ===== TOPMOST 60FPS VIRTUAL PC MOUSE CURSOR OVERLAY =====
        cursorView = new CursorOverlayView(this);
        cursorView.setLayoutParams(new FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT
        ));
        root.addView(cursorView);

        // ===== 24/7 ANTI-BROWNOUT POWER SHIELD BANNER (AUTO-HIDES) =====
        powerShieldBanner = new TextView(this);
        powerShieldBanner.setVisibility(View.GONE);
        powerShieldBanner.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10.5f);
        powerShieldBanner.setTypeface(null, Typeface.BOLD);
        powerShieldBanner.setTextColor(Color.parseColor("#FEF08A"));
        powerShieldBanner.setGravity(Gravity.CENTER);
        powerShieldBanner.setPadding(dp(12), dp(6), dp(12), dp(6));
        GradientDrawable psBg = new GradientDrawable();
        psBg.setColor(Color.parseColor("#EE1E1B4B"));
        psBg.setCornerRadius(dp(10));
        psBg.setStroke(dp(1), Color.parseColor("#F59E0B"));
        powerShieldBanner.setBackground(psBg);
        FrameLayout.LayoutParams psLp = new FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT
        );
        psLp.gravity = Gravity.BOTTOM | Gravity.CENTER_HORIZONTAL;
        psLp.setMargins(dp(12), 0, dp(12), dp(12));
        root.addView(powerShieldBanner, psLp);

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
        initSustainedBrightness();
        initProximityGestureEngine();

        loadHubFromIntent(getIntent());
        webApp.loadUrl(DEFAULT_ZONE3_URL);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            applyMultiWindowLayout(isInMultiWindowMode());
        }
        startKvmClient();
        startTelemetryReporter();
        setupClipboardSync();
    }

    private void applyMultiWindowLayout(boolean inSplit) {
        if (webHub == null || zone3Pane == null || centerDivider == null) return;
        LinearLayout.LayoutParams hubLp = (LinearLayout.LayoutParams) webHub.getLayoutParams();
        if (inSplit) {
            closeEmbeddedCamera();
            centerDivider.setVisibility(View.GONE);
            zone3Pane.setVisibility(View.GONE);
            hubLp.weight = 100f;
        } else {
            centerDivider.setVisibility(View.VISIBLE);
            zone3Pane.setVisibility(View.VISIBLE);
            hubLp.weight = 56f;
        }
        webHub.setLayoutParams(hubLp);
        splitRoot.requestLayout();
    }

    @Override
    public void onMultiWindowModeChanged(boolean isInMultiWindowMode, Configuration newConfig) {
        super.onMultiWindowModeChanged(isInMultiWindowMode, newConfig);
        applyMultiWindowLayout(isInMultiWindowMode);
        applyImmersiveMode();
    }

    @SuppressWarnings("deprecation")
    @Override
    public void onMultiWindowModeChanged(boolean isInMultiWindowMode) {
        super.onMultiWindowModeChanged(isInMultiWindowMode);
        applyMultiWindowLayout(isInMultiWindowMode);
        applyImmersiveMode();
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

        // LOCKED-IN NAVIGATION + AD BLOCKER: NEVER launch external apps & block ads in Zone 3!
        wv.setWebViewClient(new WebViewClient() {
            @Override
            public WebResourceResponse shouldInterceptRequest(WebView view, WebResourceRequest request) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP && request != null && request.getUrl() != null) {
                    if (AdBlocker.isBlockedAdRequest(request.getUrl())) {
                        return new WebResourceResponse("text/plain", "utf-8", 204, "No Content", null, new ByteArrayInputStream(new byte[0]));
                    }
                }
                return super.shouldInterceptRequest(view, request);
            }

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
            public void doUpdateVisitedHistory(WebView view, String url, boolean isReload) {
                super.doUpdateVisitedHistory(view, url, isReload);
                if (view == webApp && url != null) {
                    boolean isShorts = url.toLowerCase().contains("/shorts/");
                    if (isShorts != zone3YtIsShorts) {
                        zone3YtIsShorts = isShorts;
                        syncGestureContextToPc();
                    }
                    if (zone3Page == 0 && !urlBar.hasFocus() && url.startsWith("http")) {
                        urlBar.setText(url.replace("https://", "").replace("http://", ""));
                    }
                }
            }

            @Override
            public void onPageFinished(WebView view, String url) {
                if (url != null && url.startsWith("http")) {
                    if (view == getActiveZone3WebView() && !urlBar.hasFocus()) {
                        urlBar.setText(url.replace("https://", "").replace("http://", ""));
                    }
                    if (view == webApp) {
                        boolean isShorts = url.toLowerCase().contains("/shorts/");
                        if (isShorts != zone3YtIsShorts) {
                            zone3YtIsShorts = isShorts;
                            syncGestureContextToPc();
                        }
                        if (url.contains("youtube.com")) {
                            AdBlocker.injectYouTubeAdBlock(view);
                        }
                    }
                }
                applyImmersiveMode();
            }
        });

        // LOCKED-IN VIDEO FULLSCREEN: Keep YouTube fullscreen video trapped INSIDE Zone 3 only!
        wv.setWebChromeClient(new WebChromeClient() {
            @Override
            public android.graphics.Bitmap getDefaultVideoPoster() {
                android.graphics.Bitmap bmp = android.graphics.Bitmap.createBitmap(1, 1, android.graphics.Bitmap.Config.ARGB_8888);
                bmp.eraseColor(Color.BLACK);
                return bmp;
            }

            @Override
            public void onPermissionRequest(final PermissionRequest request) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP && request != null) {
                    if (isTrustedMediaOrigin(request.getOrigin())) {
                        request.grant(request.getResources());
                    } else {
                        request.deny();
                    }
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
        // Block Play Store / App Store hijack redirects (e.g., TikTok "Open App" auto-redirect)
        if (low.contains("play.google.com/store") || low.contains("onelink.me")
            || low.contains("apps.apple.com") || low.contains(".app.link/")) {
            return true;
        }
        if (low.startsWith("http://") || low.startsWith("https://")) {
            return false; // Stay inside Zone 3 WebView!
        }
        // If site tries to escape via intent://, extract safe http fallback (NEVER Play Store!)
        if (low.startsWith("intent://")) {
            int idx = url.indexOf("browser_fallback_url=");
            if (idx >= 0) {
                String rest = url.substring(idx + "browser_fallback_url=".length());
                int end = rest.indexOf(';');
                if (end >= 0) rest = rest.substring(0, end);
                try {
                    String decoded = URLDecoder.decode(rest, "UTF-8");
                    String decLow = decoded.toLowerCase();
                    if ((decLow.startsWith("http://") || decLow.startsWith("https://"))
                        && !decLow.contains("play.google.com/store")) {
                        view.loadUrl(decoded);
                    }
                } catch (Exception ignored) {}
            }
            return true; // Block external app launch!
        }
        // Block ALL external schemes (vnd.youtube://, market://, fb://, snssdk://, tel:, etc.)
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
                closeEmbeddedCamera();
                if (customVideoView != null && customVideoCallback != null) {
                    customVideoCallback.onCustomViewHidden();
                }
                boolean isYt = (url != null && url.toLowerCase().contains("youtube.com"));
                if (isYt || zone3Page != 2) {
                    switchZone3Page(0, 1);
                    if (webApp != null) webApp.loadUrl(url);
                } else {
                    switchZone3Page(2, -1);
                    webGoogleLoaded = true;
                    if (webGoogle != null) webGoogle.loadUrl(url);
                }
            }
        });
    }

    private void loadHubFromIntent(Intent intent) {
        String target = HUB_USB;
        if (intent != null && intent.hasExtra("url")) {
            String extra = intent.getStringExtra("url");
            if (isTrustedHubUrl(extra)) {
                Uri parsed = Uri.parse(extra);
                if (parsed.getHost() != null && isPrivateLanHost(parsed.getHost())) {
                    saveLanHostIfPrivate(parsed.getHost());
                }
                target = extra.contains("layout=pane") ? extra : (extra + (extra.contains("?") ? "&" : "?") + "layout=pane");
            }
        }
        if (intent != null && intent.hasExtra("zone3_url")) {
            String z3 = intent.getStringExtra("zone3_url");
            if (z3 != null && (z3.startsWith("http://") || z3.startsWith("https://"))) {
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
        String lanBase = getLanBaseUrl();
        if (!triedHubLan && !lanBase.isEmpty() && currentHubUrl.startsWith("http://127.0.0.1")) {
            triedHubLan = true;
            currentHubUrl = lanBase + "/?layout=pane";
            webHub.loadUrl(currentHubUrl);
            return;
        }
        triedHubLan = false;
        currentHubUrl = HUB_USB;
        String waitHtml =
            "<html><body style='margin:0;height:100vh;display:flex;flex-direction:column;align-items:center;"
            + "justify-content:center;background:#040612;color:#E2E8F0;font-family:sans-serif;text-align:center;'>"
            + "<div style='font-size:15px;font-weight:700;color:#38BDF8;margin-bottom:6px;'>PC HUB — Đang chờ PC...</div>"
            + "<div style='font-size:11px;color:#94A3B8;'>Cắm USB & mở pc-hub.exe (127.0.0.1:8765)</div></body></html>";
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
                    String lanHost = getConfiguredLanHost();
                    String host = (useLan && !lanHost.isEmpty()) ? lanHost : KVM_HOST_USB;
                    Socket sock = null;
                    try {
                        sock = new Socket();
                        activeKvmSocket = sock;
                        sock.connect(new InetSocketAddress(host, KVM_PORT), 2000);
                        sock.setTcpNoDelay(true);
                        syncGestureContextToPc();
                        BufferedReader br = new BufferedReader(new InputStreamReader(sock.getInputStream(), "UTF-8"));
                        String line;
                        while (kvmRunning && (line = br.readLine()) != null) {
                            handleKvmCommand(line);
                        }
                    } catch (Exception ignored) {
                        if (!lanHost.isEmpty()) useLan = !useLan;
                    } finally {
                        uiHandler.post(new Runnable() {
                            @Override public void run() {
                                if (cursorView != null) cursorView.hideCursor();
                                if (handOverlayView != null) handOverlayView.hideAll();
                            }
                        });
                        if (activeKvmSocket == sock) activeKvmSocket = null;
                        if (sock != null) {
                            try { sock.close(); } catch (Exception ignored) {}
                        }
                    }
                    if (kvmRunning) {
                        try { Thread.sleep(1500); } catch (InterruptedException ignored) {}
                    }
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
                                // In TikTok PC Stream mode, convert PC mouse wheel flick into instant Next/Prev video!
                                if (zone3Page == 1 && !cameraVisible && !taskManagerVisible
                                    && x >= webHub.getWidth() && rawDelta != 0) {
                                    long nowMs = SystemClock.uptimeMillis();
                                    if (nowMs - lastTikTokWheelMs >= 320L) {
                                        lastTikTokWheelMs = nowMs;
                                        sendTikTokPcInput(rawDelta < 0 ? "next" : "prev", null, null);
                                    }
                                    break;
                                }
                                float vscroll = (rawDelta / 120.0f) * 3.0f;
                                boolean handled = dispatchVirtualScroll(x, y, vscroll);
                                if (!handled) {
                                    // Smart fallback: scroll deepest scrollable container at (x, y) or window
                                    WebView target = (x >= webHub.getWidth()) ? getActiveZone3WebView() : webHub;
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
                        if (taskManagerVisible) {
                            showTaskManager(false);
                        } else if (cameraVisible) {
                            closeEmbeddedCamera();
                        } else if (zone3Page != 0) {
                            switchZone3Page(0, 1);
                        } else if (customVideoView != null && customVideoCallback != null) {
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
                                WebView activeZ3 = getActiveZone3WebView();
                                WebView target = (cursorView.cx < webHub.getWidth()) ? webHub : activeZ3;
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
                                WebView activeZ3 = getActiveZone3WebView();
                                WebView target = (cursorView.cx < webHub.getWidth()) ? webHub : activeZ3;
                                String jsIns =
                                    "(function(t){var el=document.activeElement;"
                                    + "if(!el||el===document.body||el===document.documentElement){"
                                    + "el=document.querySelector('input[type=\"search\"],input[name=\"search_query\"],input[type=\"text\"],input[type=\"email\"],input[type=\"tel\"],input[type=\"number\"],input:not([type]),textarea,[contenteditable=\"true\"]');"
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
                            userTargetBrightness = level;
                            shieldDimmedBrightness = false;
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
                                    WebView activeZ3 = getActiveZone3WebView();
                                WebView target = (cursorView.cx < webHub.getWidth()) ? webHub : activeZ3;
                                    String jsPaste =
                                        "(function(t){var el=document.activeElement;"
                                        + "if(!el||el===document.body||el===document.documentElement){"
                                        + "el=document.querySelector('input[type=\"search\"],input[name=\"search_query\"],input[type=\"text\"],input[type=\"email\"],input[type=\"tel\"],input[type=\"number\"],input:not([type]),textarea,[contenteditable=\"true\"]');"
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
                    case 'A': { // Open native embedded Camera inside Zone 3
                        if ("camera".equalsIgnoreCase(rest.trim())) {
                            openStockCamera();
                        }
                        break;
                    }
                    case 'T': { // Toggle TikTok 9:16 page strictly inside Zone 3 (NEVER exits PC Hub!)
                        boolean open = rest.trim().equals("1");
                        showTaskManager(false);
                        closeEmbeddedCamera();
                        switchZone3Page(open ? 1 : 0, open ? -1 : 1);
                        break;
                    }
                    case 'H': { // Zone-3 PC Webcam Hand Control v2.6 stream (H M ... | H E ... | H HIDE)
                        handleHandV2Kvm(rest);
                        break;
                    }
                }
            }
        });
    }

    private WebView getActiveZone3WebView() {
        return (zone3Page == 2 && webGoogle != null) ? webGoogle : webApp;
    }

    private String getZone3TabName() {
        if (zone3Page == 1) return "tiktok";
        if (zone3Page == 2) return "google";
        if (zone3Page == 3) return "media";
        return "youtube";
    }

    private void syncGestureContextToPc() {
        final String tab = getZone3TabName();
        final boolean shorts = (zone3Page == 0 && zone3YtIsShorts);
        new Thread(new Runnable() {
            @Override public void run() {
                String body = "{\"tab\":" + jsQuote(tab) + ",\"yt_shorts\":" + (shorts ? "true" : "false") + "}";
                postHubApi("/api/gesture/context", body);
            }
        }).start();
    }

    private void dispatchZone3ShortsSwipe(final boolean goNext) {
        if (zone3Container == null) return;
        int[] loc = new int[2];
        zone3Container.getLocationInWindow(loc);
        float w = zone3Container.getWidth();
        float h = zone3Container.getHeight();
        if (w <= 20f || h <= 20f) return;
        final float x = loc[0] + w * 0.50f;
        final float startY = loc[1] + h * (goNext ? 0.78f : 0.24f);
        final float endY = loc[1] + h * (goNext ? 0.20f : 0.80f);
        final long downTime = SystemClock.uptimeMillis();
        mouseDownTime = downTime;
        dispatchVirtualTouch(MotionEvent.ACTION_DOWN, x, startY);
        final int steps = 6;
        for (int i = 1; i <= steps; i++) {
            final float frac = (float) i / (float) steps;
            final float curY = startY + (endY - startY) * frac;
            final boolean isLast = (i == steps);
            uiHandler.postDelayed(new Runnable() {
                @Override public void run() {
                    mouseDownTime = downTime;
                    dispatchVirtualTouch(isLast ? MotionEvent.ACTION_UP : MotionEvent.ACTION_MOVE, x, curY);
                }
            }, i * 26L);
        }
    }

    private void handleHandV2Kvm(String rest) {
        if (rest == null || rest.isEmpty() || handOverlayView == null || zone3Pane == null) return;
        if (rest.startsWith("HIDE")) {
            handOverlayView.hideAll();
            return;
        }
        if (rest.startsWith("CAM ")) {
            try {
                int fps = Integer.parseInt(rest.substring(4).trim());
                if (fps <= 0) {
                    if (gestureMode == GESTURE_CAMERA) {
                        gestureMode = GESTURE_OFF;
                        updateTikTokProxBtnStyle();
                        updateProximityGestureState();
                    }
                } else if (phoneCamStreamer != null) {
                    phoneCamStreamer.setTargetFps(fps);
                }
            } catch (Exception ignored) {}
            return;
        }
        if (zone3Pane.getWidth() > 20 && zone3Pane.getHeight() > 20) {
            handOverlayView.updateZone3Bounds(zone3Pane.getLeft(), zone3Pane.getTop(), zone3Pane.getWidth(), zone3Pane.getHeight());
        }
        if (rest.startsWith("M ")) {
            if (kvmOnPhone) {
                handOverlayView.hideAll();
                return;
            }
            String[] p = rest.substring(2).split(" ");
            if (p.length >= 8) {
                try {
                    boolean show = "1".equals(p[0]);
                    float nx = Float.parseFloat(p[1]);
                    float ny = Float.parseFloat(p[2]);
                    boolean fist = "1".equals(p[3]);
                    String axis = p[4];
                    boolean awake = "1".equals(p[5]);
                    int holdPct = Integer.parseInt(p[6]);
                    int edge = Integer.parseInt(p[7]);
                    if ((show || awake || holdPct > 0) && phoneCamStreamer != null) {
                        phoneCamStreamer.notifyHandActivity();
                    }
                    handOverlayView.updateState(show, nx, ny, fist, axis, awake, holdPct, edge);
                } catch (Exception ignored) {}
            }
            return;
        }
        if (rest.startsWith("E ")) {
            if (phoneCamStreamer != null) {
                phoneCamStreamer.notifyHandActivity();
            }
            String payload = rest.substring(2);
            int barIdx = payload.indexOf('|');
            String cmdPart = barIdx >= 0 ? payload.substring(0, barIdx) : payload;
            String label = barIdx >= 0 ? payload.substring(barIdx + 1) : "";
            String[] p = cmdPart.trim().split(" ");
            if (p.length == 0) return;
            String action = p[0];
            String a1 = p.length > 1 ? p[1] : "0";
            String a2 = p.length > 2 ? p[2] : "0";
            switch (action) {
                case "wake":
                    showGestureToast(label.isEmpty() ? "⚡ Đã đánh thức Ô 3!" : label, "#34D399");
                    break;
                case "sleep":
                    showGestureToast(label.isEmpty() ? "💤 Tự ngủ (15s)" : label, "#818CF8");
                    break;
                case "tab_next":
                    showGestureToast(label.isEmpty() ? "✊ Đổi tab ➔" : label, "#38BDF8");
                    switchZone3Page((zone3Page + 1) % 4, -1);
                    break;
                case "tab_prev":
                    showGestureToast(label.isEmpty() ? "✊ ⬅ Đổi tab" : label, "#C084FC");
                    switchZone3Page((zone3Page + 3) % 4, 1);
                    break;
                case "tiktok_next":
                    if (zone3Page == 1) {
                        showGestureToast(label.isEmpty() ? "▼ TikTok tiếp" : label, "#38BDF8");
                        sendTikTokPcInput("next", null, null);
                    }
                    break;
                case "tiktok_prev":
                    if (zone3Page == 1) {
                        showGestureToast(label.isEmpty() ? "▲ TikTok trước" : label, "#C084FC");
                        sendTikTokPcInput("prev", null, null);
                    }
                    break;
                case "zoom":
                    if (zone3Page == 1) {
                        try {
                            float sc = Math.max(0.80f, Math.min(2.00f, Float.parseFloat(a1)));
                            boolean isFinal = "1".equals(a2);
                            tiktokZoomScale = sc;
                            if (sc <= 1.02f) {
                                tiktokManualCleanUi = false;
                            }
                            applyTikTokZoomTransform(isFinal);
                        } catch (Exception ignored) {}
                    }
                    break;
                case "pan":
                    if (zone3Page == 1 && tiktokZoomScale > 1.05f && tiktokFrame != null) {
                        try {
                            float dnx = Float.parseFloat(a1);
                            float dny = Float.parseFloat(a2);
                            tiktokPanX += dnx * tiktokFrame.getWidth();
                            tiktokPanY += dny * tiktokFrame.getHeight();
                            applyTikTokZoomTransform(false);
                        } catch (Exception ignored) {}
                    }
                    break;
                case "shorts_next":
                    if (zone3Page == 0) {
                        showGestureToast(label.isEmpty() ? "▼ YT Shorts tiếp" : label, "#F472B6");
                        dispatchZone3ShortsSwipe(true);
                    }
                    break;
                case "shorts_prev":
                    if (zone3Page == 0) {
                        showGestureToast(label.isEmpty() ? "▲ YT Shorts trước" : label, "#C084FC");
                        dispatchZone3ShortsSwipe(false);
                    }
                    break;
                case "media_next":
                    showGestureToast(label.isEmpty() ? "⏭ Bài tiếp" : label, "#38BDF8");
                    sendPcActionAsync("media_next");
                    break;
                case "media_prev":
                    showGestureToast(label.isEmpty() ? "⏮ Bài trước" : label, "#C084FC");
                    sendPcActionAsync("media_prev");
                    break;
                case "play_pause":
                    handleAiGestureEvent("play_pause", 0, label.isEmpty() ? "✊ Dừng / Phát ⏯" : label);
                    break;
                case "scroll":
                    try {
                        int dy = Integer.parseInt(a1);
                        WebView activeWv = getActiveZone3WebView();
                        if ((zone3Page == 0 || zone3Page == 2) && activeWv != null) {
                            activeWv.evaluateJavascript("window.scrollBy(0," + dy + ");", null);
                        }
                    } catch (Exception ignored) {}
                    break;
                case "click":
                    try {
                        float nx = Math.max(0f, Math.min(1f, Float.parseFloat(a1)));
                        float ny = Math.max(0f, Math.min(1f, Float.parseFloat(a2)));
                        final float sx = zone3Pane.getLeft() + nx * zone3Pane.getWidth();
                        final float sy = zone3Pane.getTop() + ny * zone3Pane.getHeight();
                        mouseDownTime = SystemClock.uptimeMillis();
                        dispatchVirtualTouch(MotionEvent.ACTION_DOWN, sx, sy);
                        uiHandler.postDelayed(new Runnable() {
                            @Override public void run() {
                                dispatchVirtualTouch(MotionEvent.ACTION_UP, sx, sy);
                            }
                        }, 45L);
                        if (!label.isEmpty()) showGestureToast(label, "#38BDF8");
                    } catch (Exception ignored) {}
                    break;
            }
        }
    }

    // ===== OPTION B: ULTRA-LIGHT PC -> PHONE 460x640 TIKTOK STREAM PLAYER (ZERO WEBVIEW OVERHEAD!) =====
    private Button makeStreamRailBtn(String label, int borderColor, int textColor, View.OnClickListener click) {
        Button b = new Button(this);
        b.setText(label);
        b.setAllCaps(false);
        b.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f);
        b.setTextColor(textColor);
        b.setPadding(0, 0, 0, 0);
        b.setMinWidth(0);
        b.setMinimumWidth(0);
        b.setMinHeight(0);
        b.setMinimumHeight(0);
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(Color.parseColor("#111936"));
        bg.setCornerRadius(dp(8));
        bg.setStroke(dp(1), borderColor);
        b.setBackground(bg);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(dp(28), dp(26));
        lp.setMargins(0, dp(2), 0, dp(2));
        b.setLayoutParams(lp);
        b.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) {
                v.animate().scaleX(0.86f).scaleY(0.86f).setDuration(55).withEndAction(new Runnable() {
                    @Override public void run() {
                        v.animate().scaleX(1f).scaleY(1f).setDuration(75).start();
                    }
                }).start();
                click.onClick(v);
            }
        });
        return b;
    }

    private FrameLayout buildTikTok916Page() {
        FrameLayout outer = new FrameLayout(this);
        outer.setBackgroundColor(Color.parseColor("#040612"));
        outer.setClickable(true);

        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setLayoutParams(new FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT
        ));

        // Left/Main Stage: Centered 9:16 Native ImageView (zero Chromium JS, ~300mA phone draw!)
        tiktokFrame = new FrameLayout(this);
        tiktokFrame.setBackgroundColor(Color.parseColor("#040612"));
        tiktokFrame.setClipChildren(true);
        tiktokFrame.setClipToPadding(true);
        tiktokFrame.setLayoutParams(new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1f));

        tiktokStreamView = new ImageView(this);
        tiktokStreamView.setBackgroundColor(Color.BLACK);
        // Full-bleed CENTER_CROP fills 100% of Zone 3 right up to the slim control rail (zero side gaps!)
        tiktokStreamView.setScaleType(ImageView.ScaleType.CENTER_CROP);
        tiktokStreamView.setLayoutParams(new FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT
        ));

        tiktokScaleDetector = new ScaleGestureDetector(this, new ScaleGestureDetector.SimpleOnScaleGestureListener() {
            @Override
            public boolean onScale(ScaleGestureDetector detector) {
                float factor = detector.getScaleFactor();
                if (Float.isNaN(factor) || Float.isInfinite(factor)) return false;
                float next = tiktokZoomScale * factor;
                if (next < 0.80f) next = 0.80f;
                if (next > 2.00f) next = 2.00f;
                if (Math.abs(next - 1.00f) < 0.025f) next = 1.00f;
                tiktokZoomScale = next;
                applyTikTokZoomTransform(false);
                return true;
            }
            @Override
            public void onScaleEnd(ScaleGestureDetector detector) {
                applyTikTokZoomTransform(true);
            }
        });

        tiktokStreamView.setOnTouchListener(new View.OnTouchListener() {
            private float sx = 0f, sy = 0f;
            private float lastRawX = 0f, lastRawY = 0f;
            private boolean wasMultiTouch = false;
            private boolean panned = false;

            @Override
            public boolean onTouch(View v, MotionEvent ev) {
                if (!tiktokStreamRunning) return false;
                if (tiktokScaleDetector != null) {
                    tiktokScaleDetector.onTouchEvent(ev);
                }
                int ptrs = ev.getPointerCount();
                if (ptrs >= 2 || (tiktokScaleDetector != null && tiktokScaleDetector.isInProgress()) || tiktokZoomScale > 1.05f) {
                    if (v.getParent() != null) v.getParent().requestDisallowInterceptTouchEvent(true);
                }
                switch (ev.getActionMasked()) {
                    case MotionEvent.ACTION_DOWN:
                        sx = ev.getRawX();
                        sy = ev.getRawY();
                        lastRawX = sx;
                        lastRawY = sy;
                        wasMultiTouch = false;
                        panned = false;
                        return true;
                    case MotionEvent.ACTION_POINTER_DOWN:
                        wasMultiTouch = true;
                        return true;
                    case MotionEvent.ACTION_MOVE:
                        if (ptrs >= 2) {
                            wasMultiTouch = true;
                            return true;
                        }
                        if (!wasMultiTouch && tiktokZoomScale > 1.05f) {
                            float mdx = ev.getRawX() - lastRawX;
                            float mdy = ev.getRawY() - lastRawY;
                            if (Math.abs(ev.getRawX() - sx) > dp(6) || Math.abs(ev.getRawY() - sy) > dp(6)) {
                                panned = true;
                            }
                            lastRawX = ev.getRawX();
                            lastRawY = ev.getRawY();
                            tiktokPanX += mdx;
                            tiktokPanY += mdy;
                            applyTikTokZoomTransform(false);
                            return true;
                        }
                        return true;
                    case MotionEvent.ACTION_UP:
                    case MotionEvent.ACTION_CANCEL:
                        if (wasMultiTouch || panned) {
                            wasMultiTouch = false;
                            panned = false;
                            return true;
                        }
                        float dx = ev.getRawX() - sx;
                        float dy = ev.getRawY() - sy;
                        if (tiktokZoomScale <= 1.08f && Math.abs(dy) > dp(42) && Math.abs(dy) > Math.abs(dx) * 1.4f) {
                            sendTikTokPcInput(dy < 0 ? "next" : "prev", null, null);
                            return true;
                        }
                        if (Math.abs(dx) < dp(18) && Math.abs(dy) < dp(18)) {
                            long now = SystemClock.uptimeMillis();
                            if (now - lastTapTikTokMs < 300L) {
                                lastTapTikTokMs = 0L;
                                sendTikTokPcInput("like", null, null);
                            } else {
                                lastTapTikTokMs = now;
                                if (tiktokCleanUiActive || tiktokZoomScale > 1.05f) {
                                    sendTikTokPcInput("play_pause", null, null);
                                } else {
                                    float vw = Math.max(1f, v.getWidth());
                                    float vh = Math.max(1f, v.getHeight());
                                    float nx = Math.max(0.02f, Math.min(0.98f, ev.getX() / vw));
                                    float ny = Math.max(0.02f, Math.min(0.98f, ev.getY() / vh));
                                    sendTikTokPcInput("tap", nx, ny);
                                }
                            }
                            return true;
                        }
                        break;
                }
                return false;
            }
        });
        tiktokFrame.addView(tiktokStreamView);

        // Clean Pre-Start / Reconnecting Overlay Card
        tiktokIdleOverlay = new LinearLayout(this);
        tiktokIdleOverlay.setOrientation(LinearLayout.VERTICAL);
        tiktokIdleOverlay.setGravity(Gravity.CENTER);
        tiktokIdleOverlay.setBackgroundColor(Color.parseColor("#EE06091A"));
        tiktokIdleOverlay.setPadding(dp(16), dp(16), dp(16), dp(16));
        tiktokIdleOverlay.setLayoutParams(new FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT
        ));

        TextView head = new TextView(this);
        head.setText("✦ TIKTOK PC STREAM");
        head.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        head.setTypeface(null, Typeface.BOLD);
        head.setTextColor(Color.parseColor("#FCE7F3"));
        head.setGravity(Gravity.CENTER);
        tiktokIdleOverlay.addView(head);

        TextView sub = new TextView(this);
        sub.setText("Stream 360×640 qua USB từ Brave PC\nMượt • Chặn QC • Mát máy 24/7\n🖐 Dựng 0.4s: Đánh thức • ✊ Nắm–bung: Phát/Dừng\n✊ Kéo dọc: Lướt video liên tục • ✊ Kéo ngang: Đổi 4 tab");
        sub.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10f);
        sub.setTextColor(Color.parseColor("#94A3B8"));
        sub.setGravity(Gravity.CENTER);
        LinearLayout.LayoutParams subLp = new LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT
        );
        subLp.setMargins(0, dp(6), 0, dp(12));
        sub.setLayoutParams(subLp);
        tiktokIdleOverlay.addView(sub);

        Button startBtn = makeDeckActionBtn("▶ Mở TikTok từ PC", Color.parseColor("#3B0D2C"), Color.parseColor("#F472B6"), Color.parseColor("#FCE7F3"), 12f);
        startBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { startTikTokPcStream(true); }
        });
        LinearLayout.LayoutParams sbLp = new LinearLayout.LayoutParams(dp(165), dp(38));
        startBtn.setLayoutParams(sbLp);
        tiktokIdleOverlay.addView(startBtn);

        tiktokStreamStatusTxt = new TextView(this);
        tiktokStreamStatusTxt.setText("Bấm Mở hoặc vuốt sang để tự động chạy");
        tiktokStreamStatusTxt.setTextSize(TypedValue.COMPLEX_UNIT_SP, 9.2f);
        tiktokStreamStatusTxt.setTextColor(Color.parseColor("#7DD3FC"));
        tiktokStreamStatusTxt.setGravity(Gravity.CENTER);
        LinearLayout.LayoutParams stLp = new LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT
        );
        stLp.setMargins(0, dp(10), 0, 0);
        tiktokStreamStatusTxt.setLayoutParams(stLp);
        tiktokIdleOverlay.addView(tiktokStreamStatusTxt);

        tiktokFrame.addView(tiktokIdleOverlay);
        row.addView(tiktokFrame);

        // Ultra-Slim Right Native Control Rail (32dp wide -> maximizes TikTok video screen ratio!)
        LinearLayout rail = new LinearLayout(this);
        rail.setOrientation(LinearLayout.VERTICAL);
        rail.setGravity(Gravity.CENTER);
        rail.setBackgroundColor(Color.parseColor("#050816"));
        rail.setPadding(dp(2), dp(4), dp(2), dp(4));
        rail.setLayoutParams(new LinearLayout.LayoutParams(dp(32), ViewGroup.LayoutParams.MATCH_PARENT));

        rail.addView(makeStreamRailBtn("▲", Color.parseColor("#38BDF8"), Color.parseColor("#BAE6FD"), new View.OnClickListener() {
            @Override public void onClick(View v) { sendTikTokPcInput("prev", null, null); }
        }));
        rail.addView(makeStreamRailBtn("▼", Color.parseColor("#38BDF8"), Color.parseColor("#BAE6FD"), new View.OnClickListener() {
            @Override public void onClick(View v) { sendTikTokPcInput("next", null, null); }
        }));
        rail.addView(makeStreamRailBtn("⏯", Color.parseColor("#C084FC"), Color.parseColor("#E9D5FF"), new View.OnClickListener() {
            @Override public void onClick(View v) { sendTikTokPcInput("play_pause", null, null); }
        }));
        rail.addView(makeStreamRailBtn("♥", Color.parseColor("#F472B6"), Color.parseColor("#FBCFE8"), new View.OnClickListener() {
            @Override public void onClick(View v) { sendTikTokPcInput("like", null, null); }
        }));
        tiktokZoomBtn = makeStreamRailBtn("🔍", Color.parseColor("#38BDF8"), Color.parseColor("#BAE6FD"), new View.OnClickListener() {
            @Override public void onClick(View v) { cycleTikTokZoomCleanMode(); }
        });
        updateTikTokZoomBtnStyle();
        rail.addView(tiktokZoomBtn);
        tiktokProxBtn = makeStreamRailBtn("🖐", Color.parseColor("#38BDF8"), Color.parseColor("#BAE6FD"), new View.OnClickListener() {
            @Override public void onClick(View v) { toggleGestureModeFromUser(); }
        });
        updateTikTokProxBtnStyle();
        rail.addView(tiktokProxBtn);
        tiktokAudioBtn = makeStreamRailBtn("♪", Color.parseColor("#34D399"), Color.parseColor("#A7F3D0"), new View.OnClickListener() {
            @Override public void onClick(View v) {
                tiktokAudioOn = !tiktokAudioOn;
                updateTikTokAudioBtnStyle();
                if (tiktokAudioOn && tiktokStreamRunning) {
                    startTikTokAudioLoop();
                } else {
                    stopTikTokAudioLoop();
                }
            }
        });
        rail.addView(tiktokAudioBtn);
        rail.addView(makeStreamRailBtn("✕", Color.parseColor("#FB7185"), Color.parseColor("#FECDD3"), new View.OnClickListener() {
            @Override public void onClick(View v) {
                stopTikTokPcStream(true);
                switchZone3Page(0, 1);
            }
        }));
        row.addView(rail);

        outer.addView(row);
        return outer;
    }

    private void startTikTokPcStream(final boolean launchOnPc) {
        if (tiktokStreamRunning) return;
        tiktokStreamRunning = true;
        uiHandler.post(new Runnable() {
            @Override public void run() {
                if (tiktokStreamStatusTxt != null) {
                    tiktokStreamStatusTxt.setText("Đang mở cửa sổ Brave TikTok trên PC...");
                }
            }
        });
        tiktokStreamThread = new Thread(new Runnable() {
            @Override
            public void run() {
                // Keep JPEG decoder slightly below audio thread so Snapdragon 617 NEVER starves sound!
                try {
                    android.os.Process.setThreadPriority(android.os.Process.THREAD_PRIORITY_BACKGROUND);
                } catch (Exception ignored) {}
                String startBody = launchOnPc ? "{\"launch\":true}" : "{\"launch\":false}";
                postHubApi("/api/tiktok/start", startBody);

                byte[] frameBuf = new byte[64 * 1024];
                boolean useLan = false;
                while (tiktokStreamRunning && kvmRunning) {
                    String lanBase = getLanBaseUrl();
                    String urlStr = (useLan && !lanBase.isEmpty())
                        ? (lanBase + "/api/tiktok/raw")
                        : ("http://127.0.0.1:" + HUB_PORT + "/api/tiktok/raw");
                    HttpURLConnection conn = null;
                    try {
                        conn = (HttpURLConnection) new URL(urlStr).openConnection();
                        activeStreamConn = conn;
                        conn.setConnectTimeout(2500);
                        conn.setReadTimeout(8000);
                        conn.connect();
                        DataInputStream dis = new DataInputStream(conn.getInputStream());
                        while (tiktokStreamRunning && kvmRunning) {
                            int len = dis.readInt();
                            if (len <= 0 || len > 1024 * 1024) break;
                            if (frameBuf.length < len) {
                                frameBuf = new byte[Math.max(len, frameBuf.length * 2)];
                            }
                            dis.readFully(frameBuf, 0, len);

                            BitmapFactory.Options opts = new BitmapFactory.Options();
                            opts.inMutable = true;
                            opts.inPreferredConfig = Bitmap.Config.RGB_565;
                            Bitmap targetReuse = tiktokUseBufA ? tiktokBufA : tiktokBufB;
                            if (targetReuse != null && !targetReuse.isRecycled()) {
                                opts.inBitmap = targetReuse;
                            }
                            Bitmap decoded = null;
                            try {
                                decoded = BitmapFactory.decodeByteArray(frameBuf, 0, len, opts);
                            } catch (IllegalArgumentException reuseMismatch) {
                                opts.inBitmap = null;
                                decoded = BitmapFactory.decodeByteArray(frameBuf, 0, len, opts);
                            }
                            if (decoded != null) {
                                if (tiktokUseBufA) tiktokBufA = decoded;
                                else tiktokBufB = decoded;
                                tiktokUseBufA = !tiktokUseBufA;
                                final Bitmap ready = decoded;
                                uiHandler.post(new Runnable() {
                                    @Override public void run() {
                                        if (tiktokStreamView != null && tiktokStreamRunning) {
                                            tiktokStreamView.setImageBitmap(ready);
                                            if (tiktokIdleOverlay != null && tiktokIdleOverlay.getVisibility() == View.VISIBLE) {
                                                tiktokIdleOverlay.setVisibility(View.GONE);
                                            }
                                        }
                                    }
                                });
                            }
                        }
                    } catch (Exception ignored) {
                        if (!getLanBaseUrl().isEmpty()) useLan = !useLan;
                    } finally {
                        if (conn != null) {
                            try { conn.disconnect(); } catch (Exception ignored) {}
                        }
                        if (activeStreamConn == conn) activeStreamConn = null;
                    }
                    if (tiktokStreamRunning) {
                        try { Thread.sleep(700); } catch (InterruptedException ignored) {}
                    }
                }
            }
        }, "PcHubTikTokStream");
        tiktokStreamThread.setDaemon(true);
        tiktokStreamThread.start();
        if (tiktokAudioOn) {
            startTikTokAudioLoop();
        }
        if (tiktokCleanUiActive) {
            uiHandler.postDelayed(new Runnable() {
                @Override public void run() {
                    if (tiktokStreamRunning && tiktokCleanUiActive) {
                        sendTikTokCleanUi(true);
                    }
                }
            }, 2200L);
        }
    }

    private void cycleTikTokZoomCleanMode() {
        // 5-step cycle matching gesture notches: Normal 1.0x -> Clean 1.0x -> 1.25x -> 1.50x -> 2.00x -> Normal 1.0x
        if (!tiktokCleanUiActive && Math.abs(tiktokZoomScale - 1.0f) < 0.05f) {
            tiktokManualCleanUi = true;
            tiktokZoomScale = 1.0f;
            tiktokPanX = 0f;
            tiktokPanY = 0f;
            applyTikTokZoomTransform(true);
        } else if (tiktokCleanUiActive && tiktokZoomScale < 1.15f) {
            tiktokManualCleanUi = true;
            tiktokZoomScale = 1.25f;
            tiktokPanX = 0f;
            tiktokPanY = 0f;
            applyTikTokZoomTransform(true);
        } else if (tiktokZoomScale >= 1.15f && tiktokZoomScale < 1.40f) {
            tiktokManualCleanUi = true;
            tiktokZoomScale = 1.50f;
            tiktokPanX = 0f;
            tiktokPanY = 0f;
            applyTikTokZoomTransform(true);
        } else if (tiktokZoomScale >= 1.40f && tiktokZoomScale < 1.85f) {
            tiktokManualCleanUi = true;
            tiktokZoomScale = 2.00f;
            tiktokPanX = 0f;
            tiktokPanY = 0f;
            applyTikTokZoomTransform(true);
        } else {
            tiktokManualCleanUi = false;
            tiktokZoomScale = 1.0f;
            tiktokPanX = 0f;
            tiktokPanY = 0f;
            applyTikTokZoomTransform(true);
        }
    }

    private void applyTikTokZoomTransform(boolean showToast) {
        if (tiktokStreamView == null || tiktokFrame == null) return;
        float s = Math.max(0.80f, Math.min(2.00f, tiktokZoomScale));
        tiktokZoomScale = s;
        float fw = Math.max(1f, tiktokFrame.getWidth());
        float fh = Math.max(1f, tiktokFrame.getHeight());
        if (s <= 1.01f) {
            tiktokPanX = 0f;
            tiktokPanY = 0f;
        } else {
            float maxX = fw * (s - 1.0f) * 0.5f;
            float maxY = fh * (s - 1.0f) * 0.5f;
            tiktokPanX = Math.max(-maxX, Math.min(maxX, tiktokPanX));
            tiktokPanY = Math.max(-maxY, Math.min(maxY, tiktokPanY));
        }
        tiktokStreamView.setScaleX(s);
        tiktokStreamView.setScaleY(s);
        tiktokStreamView.setTranslationX(tiktokPanX);
        tiktokStreamView.setTranslationY(tiktokPanY);

        boolean wantClean = tiktokManualCleanUi || (s > 1.05f);
        if (wantClean != tiktokCleanUiActive) {
            tiktokCleanUiActive = wantClean;
            sendTikTokCleanUi(wantClean);
        }
        updateTikTokZoomBtnStyle();

        if (showToast) {
            String msg;
            String color;
            if (Math.abs(s - 1.0f) < 0.03f) {
                msg = tiktokCleanUiActive ? "✦ Xem sạch 1.0× • Đã ẩn tiêu đề & cột tim" : "🔍 Mặc định 1.0× • Hiện tiêu đề";
                color = tiktokCleanUiActive ? "#34D399" : "#38BDF8";
            } else if (s > 1.05f) {
                msg = String.format(Locale.US, "🔍 Phóng to %.2f× • Ẩn tiêu đề & cột tim", s);
                color = "#F472B6";
            } else {
                msg = String.format(Locale.US, "🔍 Thu nhỏ %.2f×", s);
                color = "#BAE6FD";
            }
            showGestureToast(msg, color);
        }
    }

    private void updateTikTokZoomBtnStyle() {
        if (tiktokZoomBtn == null) return;
        GradientDrawable bg = new GradientDrawable();
        bg.setCornerRadius(dp(8));
        if (tiktokZoomScale > 1.05f) {
            tiktokZoomBtn.setText(String.format(Locale.US, "%.1f×", tiktokZoomScale));
            tiktokZoomBtn.setTextSize(TypedValue.COMPLEX_UNIT_SP, 9.5f);
            tiktokZoomBtn.setTextColor(Color.parseColor("#FBCFE8"));
            bg.setColor(Color.parseColor("#3B0D2C"));
            bg.setStroke(dp(1), Color.parseColor("#F472B6"));
        } else if (tiktokZoomScale < 0.96f) {
            tiktokZoomBtn.setText(String.format(Locale.US, "%.1f×", tiktokZoomScale));
            tiktokZoomBtn.setTextSize(TypedValue.COMPLEX_UNIT_SP, 9.5f);
            tiktokZoomBtn.setTextColor(Color.parseColor("#BAE6FD"));
            bg.setColor(Color.parseColor("#0C2744"));
            bg.setStroke(dp(1), Color.parseColor("#38BDF8"));
        } else if (tiktokCleanUiActive) {
            tiktokZoomBtn.setText("✦");
            tiktokZoomBtn.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f);
            tiktokZoomBtn.setTextColor(Color.parseColor("#A7F3D0"));
            bg.setColor(Color.parseColor("#0D2B26"));
            bg.setStroke(dp(1), Color.parseColor("#34D399"));
        } else {
            tiktokZoomBtn.setText("🔍");
            tiktokZoomBtn.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f);
            tiktokZoomBtn.setTextColor(Color.parseColor("#BAE6FD"));
            bg.setColor(Color.parseColor("#111936"));
            bg.setStroke(dp(1), Color.parseColor("#38BDF8"));
        }
        tiktokZoomBtn.setBackground(bg);
    }

    private void sendTikTokCleanUi(final boolean enabled) {
        new Thread(new Runnable() {
            @Override public void run() {
                postHubApi("/api/tiktok/input", enabled ? "{\"action\":\"clean_ui\",\"enabled\":true}" : "{\"action\":\"clean_ui\",\"enabled\":false}");
            }
        }).start();
    }

    private void updateTikTokAudioBtnStyle() {
        if (tiktokAudioBtn == null) return;
        tiktokAudioBtn.setText(tiktokAudioOn ? "♪" : "×♪");
        tiktokAudioBtn.setTextColor(tiktokAudioOn ? Color.parseColor("#A7F3D0") : Color.parseColor("#64748B"));
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(tiktokAudioOn ? Color.parseColor("#0D2B26") : Color.parseColor("#111936"));
        bg.setCornerRadius(dp(8));
        bg.setStroke(dp(1), tiktokAudioOn ? Color.parseColor("#34D399") : Color.parseColor("#475569"));
        tiktokAudioBtn.setBackground(bg);
    }

    private void toggleGestureModeFromUser() {
        final boolean enable = (gestureMode != GESTURE_CAMERA);
        shieldEcoPausedCam = false;
        gestureMode = enable ? GESTURE_CAMERA : GESTURE_OFF;
        if (handOverlayView != null) {
            handOverlayView.setPcEnabled(enable);
        }
        showGestureToast(
            enable ? "🖐 Camera ĐT cử chỉ (Ô 3): BẬT" : "🖐 Camera ĐT cử chỉ: TẮT (0mA / 0% PC)",
            enable ? "#38BDF8" : "#94A3B8"
        );
        updateTikTokProxBtnStyle();
        updateProximityGestureState();
        new Thread(new Runnable() {
            @Override public void run() {
                postHubApi("/api/gesture/toggle", enable ? "{\"enabled\":true}" : "{\"enabled\":false}");
                if (enable) {
                    syncGestureContextToPc();
                }
            }
        }).start();
    }

    private void applyGestureBtnLook(Button btn) {
        if (btn == null) return;
        GradientDrawable bg = new GradientDrawable();
        bg.setCornerRadius(dp(8));
        if (gestureMode == GESTURE_CAMERA) {
            btn.setText("🖐");
            btn.setTextColor(Color.parseColor("#BAE6FD"));
            bg.setColor(Color.parseColor("#0C2744"));
            bg.setStroke(dp(1), Color.parseColor("#38BDF8"));
        } else if (gestureMode == GESTURE_ECO_PROX) {
            btn.setText("☾🖐");
            btn.setTextColor(Color.parseColor("#FDE68A"));
            bg.setColor(Color.parseColor("#271F0A"));
            bg.setStroke(dp(1), Color.parseColor("#F59E0B"));
        } else {
            btn.setText("×🖐");
            btn.setTextColor(Color.parseColor("#64748B"));
            bg.setColor(Color.parseColor("#111936"));
            bg.setStroke(dp(1), Color.parseColor("#475569"));
        }
        btn.setBackground(bg);
    }

    private void updateTikTokProxBtnStyle() {
        applyGestureBtnLook(tiktokProxBtn);
        applyGestureBtnLook(toolbarGestureBtn);
        if (gestureMode != GESTURE_CAMERA && handPoseBadge != null) {
            handPoseBadge.setVisibility(View.GONE);
        }
    }

    private final Runnable hideGestureToastRunnable = new Runnable() {
        @Override
        public void run() {
            if (gestureToastView != null) {
                gestureToastView.animate().alpha(0f).setDuration(180).withEndAction(new Runnable() {
                    @Override public void run() {
                        if (gestureToastView != null) gestureToastView.setVisibility(View.GONE);
                    }
                }).start();
            }
        }
    };

    private void showGestureToast(final String text, final String accentHex) {
        if (gestureToastView == null) return;
        uiHandler.post(new Runnable() {
            @Override public void run() {
                uiHandler.removeCallbacks(hideGestureToastRunnable);
                gestureToastView.animate().cancel();
                gestureToastView.setText(text);
                int accent = Color.parseColor(accentHex);
                gestureToastView.setTextColor(accent);
                GradientDrawable bg = new GradientDrawable();
                bg.setColor(Color.parseColor("#EE0B1228"));
                bg.setCornerRadius(dp(14));
                bg.setStroke(dp(1), accent);
                gestureToastView.setBackground(bg);
                gestureToastView.setAlpha(1f);
                gestureToastView.setVisibility(View.VISIBLE);
                gestureToastView.bringToFront();
                uiHandler.postDelayed(hideGestureToastRunnable, 750L);
            }
        });
    }

    private void initSustainedBrightness() {
        int sysB = DEFAULT_BRIGHTNESS;
        try {
            sysB = Settings.System.getInt(getContentResolver(), Settings.System.SCREEN_BRIGHTNESS, DEFAULT_BRIGHTNESS);
        } catch (Exception ignored) {}
        // Hold at least 50% (128/255) on launch so previous aggressive dim doesn't leave screen too dark
        int startB = Math.max(DEFAULT_BRIGHTNESS, Math.min(255, sysB));
        lastKnownBrightness = startB;
        userTargetBrightness = startB;
        shieldDimmedBrightness = false;
        WindowManager.LayoutParams lp = getWindow().getAttributes();
        lp.screenBrightness = Math.max(0.05f, startB / 255.0f);
        getWindow().setAttributes(lp);
    }

    private void toggleZone3WebPlayPause() {
        WebView targetWv = getActiveZone3WebView();
        if (targetWv == null) {
            sendPcActionAsync("media_play_pause");
            return;
        }
        String js = "(function(){"
            + "var v=document.querySelector('video');"
            + "if(v){if(v.paused){v.play().catch(function(){});return 'play';}else{v.pause();return 'pause';}}"
            + "var b=document.querySelector('.ytp-play-button,button[aria-label*=\"Play\"],button[aria-label*=\"Pause\"]');"
            + "if(b){b.click();return 'btn';}"
            + "return 'none';})();";
        targetWv.evaluateJavascript(js, new android.webkit.ValueCallback<String>() {
            @Override
            public void onReceiveValue(String value) {
                if (value == null || value.contains("none")) {
                    sendPcActionAsync("media_play_pause");
                }
            }
        });
    }

    private void handleAiGestureEvent(String event, int value, String label) {
        if (event == null || event.isEmpty()) return;
        switch (event) {
            case "scroll":
                if (zone3Page == 0 && webApp != null) {
                    webApp.evaluateJavascript(
                        "(function(){try{window.scrollBy({top:" + value + ",behavior:'smooth'});}catch(e){window.scrollBy(0," + value + ");}})();",
                        null
                    );
                }
                break;
            case "page_next":
                showGestureToast(label.isEmpty() ? "☝️ Trang tiếp ➔" : label, "#38BDF8");
                switchZone3Page((zone3Page + 1) % 3, -1);
                break;
            case "page_prev":
                showGestureToast(label.isEmpty() ? "☝️ ⬅ Trang trước" : label, "#C084FC");
                switchZone3Page((zone3Page + 2) % 3, 1);
                break;
            case "tiktok_next":
                showGestureToast(label.isEmpty() ? "▼ Tiếp theo" : label, "#38BDF8");
                sendTikTokPcInput("next", null, null);
                break;
            case "tiktok_prev":
                showGestureToast(label.isEmpty() ? "▲ Video trước" : label, "#C084FC");
                sendTikTokPcInput("prev", null, null);
                break;
            case "tiktok_like":
                showGestureToast(label.isEmpty() ? "✌️ Thả tim ♥" : label, "#F472B6");
                sendTikTokPcInput("like", null, null);
                break;
            case "tiktok_mute":
                tiktokAudioOn = !tiktokAudioOn;
                updateTikTokAudioBtnStyle();
                if (tiktokAudioOn && tiktokStreamRunning) startTikTokAudioLoop();
                else stopTikTokAudioLoop();
                showGestureToast(tiktokAudioOn ? "✊ Bật tiếng TikTok ♪" : "✊ Tắt tiếng TikTok ×♪", "#F59E0B");
                break;
            case "play_pause":
                showGestureToast(label.isEmpty() ? "✊ Dừng / Phát ⏯" : label, "#34D399");
                if (zone3Page == 1) {
                    sendTikTokPcInput("play_pause", null, null);
                } else if (zone3Page == 0 || zone3Page == 2) {
                    toggleZone3WebPlayPause();
                } else {
                    mediaIsPlaying = !mediaIsPlaying;
                    if (mediaPlayBtn != null) mediaPlayBtn.setText(mediaIsPlaying ? "❚❚" : "▶");
                    sendPcActionAsync("media_play_pause");
                }
                break;
            case "media_next":
                showGestureToast(label.isEmpty() ? "⏭ Bài tiếp" : label, "#38BDF8");
                sendPcActionAsync("media_next");
                break;
            case "media_prev":
                showGestureToast(label.isEmpty() ? "⏮ Bài trước" : label, "#C084FC");
                sendPcActionAsync("media_prev");
                break;
            case "web_back":
                if (zone3Page == 0 && webApp != null && webApp.canGoBack()) {
                    showGestureToast(label.isEmpty() ? "✌️ Quay lại ◁" : label, "#C084FC");
                    webApp.goBack();
                }
                break;
            case "web_reload":
                if (zone3Page == 0 && webApp != null) {
                    showGestureToast(label.isEmpty() ? "👍 Tải lại trang ↻" : label, "#38BDF8");
                    webApp.reload();
                }
                break;
            case "vol_delta":
            case "pc_mute":
                // Already executed directly inside pc-hub.exe CoreAudio COM; display live confirmation pill
                if (!label.isEmpty()) {
                    showGestureToast(label, "#34D399");
                }
                break;
        }
    }

    private void initProximityGestureEngine() {
        // Zone-3 Hand Control v2.7: Phone Front Camera (320x240, adaptive 4 FPS sleep / 15 FPS awake)
        // streams over persistent USB WebSocket to PC MediaPipe (0% AI CPU on Snapdragon 617!).
        // STK3013 proximity (< 1 mA) stays ready as zero-power dark-room / low-voltage fallback.
        proximityEngine = new ProximityGestureEngine(this, uiHandler, new ProximityGestureEngine.Listener() {
            @Override public void onSingleWave() {
                if (zone3Page == 1) handleAiGestureEvent("tiktok_next", 0, "🌙 STK3013 • Video tiếp ▼");
                else if (zone3Page == 3) handleAiGestureEvent("media_next", 0, "🌙 STK3013 • Bài tiếp ⏭");
                else handleAiGestureEvent("scroll", 380, "🌙 STK3013 • Cuộn xuống");
            }
            @Override public void onHoldCover() {
                handleAiGestureEvent("play_pause", 0, "🌙 STK3013 • Dừng / Phát ⏯");
            }
        });
        phoneCamStreamer = new PhoneCameraStreamer(this, uiHandler, new PhoneCameraStreamer.Listener() {
            @Override public void onDarkRoomFallback() {
                if (gestureMode == GESTURE_CAMERA) {
                    gestureMode = GESTURE_ECO_PROX;
                    updateTikTokProxBtnStyle();
                    updateProximityGestureState();
                    showGestureToast("🌙 Phòng tối — chuyển STK3013 (<1mA, bấm 🖐 để bật Cam)", "#FDE68A");
                }
            }
            @Override public void onIdleDeepSleep() {
                if (gestureMode == GESTURE_CAMERA) {
                    gestureMode = GESTURE_ECO_PROX;
                    updateTikTokProxBtnStyle();
                    updateProximityGestureState();
                    showGestureToast("💤 5 phút nghỉ — tắt Cam về 0mA (bấm 🖐 để bật lại)", "#818CF8");
                }
            }
            @Override public void onCameraError(String msg) {
                if (gestureMode == GESTURE_CAMERA) {
                    gestureMode = GESTURE_ECO_PROX;
                    updateTikTokProxBtnStyle();
                    updateProximityGestureState();
                    showGestureToast("⚠ Cam ĐT bận — dùng tạm STK3013 (<1mA)", "#F59E0B");
                }
            }
        });
        updateTikTokProxBtnStyle();
        updateProximityGestureState();
    }

    private void updateProximityGestureState() {
        boolean inStandby = (standbyOverlay != null && standbyOverlay.getVisibility() == View.VISIBLE);
        boolean hubReady = !cameraVisible && !taskManagerVisible && !inStandby;

        boolean runPhoneCam = hubReady && (gestureMode == GESTURE_CAMERA)
            && phoneCamStreamer != null && phoneCamStreamer.isAvailable();
        if (phoneCamStreamer != null) {
            if (runPhoneCam) {
                phoneCamStreamer.setEndpoint(KVM_HOST_USB, HUB_PORT);
                phoneCamStreamer.start();
            } else {
                phoneCamStreamer.stopAsync();
            }
        }
        if (handOverlayView != null) {
            handOverlayView.setPcEnabled(gestureMode == GESTURE_CAMERA && hubReady);
        }

        // Only run STK3013 proximity fallback in ECO_PROX mode (OFF when Phone-Cam v2.7 is active!)
        boolean runProx = hubReady && (gestureMode == GESTURE_ECO_PROX)
            && proximityEngine != null && proximityEngine.isAvailable();
        if (proximityEngine != null) {
            if (runProx) proximityEngine.start();
            else proximityEngine.stop();
        }
        if (handPoseBadge != null) {
            handPoseBadge.setVisibility(View.GONE);
        }
    }

    private void startTikTokAudioLoop() {
        if (!tiktokStreamRunning || !tiktokAudioOn) return;
        String primaryUrl = "http://127.0.0.1:" + HUB_PORT + "/api/tiktok/audio";
        String lanBase = getLanBaseUrl();
        String fallbackUrl = lanBase.isEmpty() ? null : (lanBase + "/api/tiktok/audio");
        tiktokAudioEngine.start(primaryUrl, fallbackUrl);
    }

    private void stopTikTokAudioLoop() {
        tiktokAudioEngine.stop();
    }

    private void stopTikTokPcStream(final boolean closePcWindow) {
        if (!closePcWindow && !tiktokStreamRunning && activeStreamConn == null && !tiktokAudioEngine.isRunning()) {
            return;
        }
        tiktokStreamRunning = false;
        stopTikTokAudioLoop();
        HttpURLConnection c = activeStreamConn;
        if (c != null) {
            try { c.disconnect(); } catch (Exception ignored) {}
            activeStreamConn = null;
        }
        uiHandler.post(new Runnable() {
            @Override public void run() {
                if (closePcWindow && tiktokIdleOverlay != null) {
                    tiktokIdleOverlay.setVisibility(View.VISIBLE);
                    if (tiktokStreamStatusTxt != null) {
                        tiktokStreamStatusTxt.setText("Đã tắt TikTok PC Stream (0% CPU PC)");
                    }
                }
            }
        });
        new Thread(new Runnable() {
            @Override public void run() {
                String body = closePcWindow ? "{\"close_window\":true}" : "{\"close_window\":false}";
                postHubApi("/api/tiktok/stop", body);
            }
        }).start();
    }

    private void sendTikTokPcInput(final String action, final Float nx, final Float ny) {
        if ("next".equals(action) || "prev".equals(action)) {
            tiktokAudioEngine.requestFlush();
            // Re-center pan on new video while preserving current Zoom notch & Clean Mode!
            if (tiktokPanX != 0f || tiktokPanY != 0f) {
                uiHandler.post(new Runnable() {
                    @Override public void run() {
                        tiktokPanX = 0f;
                        tiktokPanY = 0f;
                        applyTikTokZoomTransform(false);
                    }
                });
            }
        }
        new Thread(new Runnable() {
            @Override public void run() {
                StringBuilder sb = new StringBuilder();
                sb.append("{\"action\":").append(jsQuote(action));
                if (nx != null && ny != null) {
                    sb.append(",\"nx\":").append(String.format(Locale.US, "%.4f", nx));
                    sb.append(",\"ny\":").append(String.format(Locale.US, "%.4f", ny));
                }
                sb.append("}");
                postHubApi("/api/tiktok/input", sb.toString());
            }
        }).start();
    }

    private void pauseWebViewMedia(WebView wv) {
        if (wv == null) return;
        try {
            wv.evaluateJavascript("(function(){document.querySelectorAll('video,audio').forEach(function(e){try{e.pause();}catch(_){}});})();", null);
        } catch (Exception ignored) {}
    }

    private void updateStripIndicators() {
        if (mediaTabBtn != null) {
            mediaTabBtn.setText(zone3Page == 3 ? "YT" : (mediaIsPlaying ? "▶" : "♪"));
        }
    }

    private void switchZone3Page(int targetPage, int slideDir) {
        if (targetPage < 0 || targetPage > 3) return;
        showTaskManager(false);
        zone3Page = targetPage;
        mediaDeckVisible = (targetPage == 3);
        int w = zone3Container != null ? zone3Container.getWidth() : dp(280);
        if (w <= 0) w = dp(280);
        float startX = (slideDir < 0) ? (w * 0.25f) : (-w * 0.25f);

        // Page 0: YouTube WebView
        if (webApp != null) {
            if (targetPage == 0) {
                webApp.setVisibility(View.VISIBLE);
                webApp.onResume();
                String u = webApp.getUrl();
                if (u != null && u.startsWith("http") && !urlBar.hasFocus()) {
                    urlBar.setText(u.replace("https://", "").replace("http://", ""));
                }
            } else {
                pauseWebViewMedia(webApp);
                webApp.onPause();
                webApp.setVisibility(View.GONE);
            }
        }
        // Page 1: TikTok PC Stream (9:16)
        if (tiktokPage != null) {
            if (targetPage == 1) {
                tiktokPage.setVisibility(View.VISIBLE);
                tiktokPage.setTranslationX(startX);
                tiktokPage.setAlpha(0f);
                tiktokPage.animate().translationX(0f).alpha(1f).setDuration(150).start();
                startTikTokPcStream(true);
            } else {
                stopTikTokPcStream(false);
                tiktokPage.setVisibility(View.GONE);
            }
        }
        // Page 2: Dedicated Google/Web WebView (lazy-loaded once, preserved when switching tabs!)
        if (webGoogle != null) {
            if (targetPage == 2) {
                webGoogle.setVisibility(View.VISIBLE);
                webGoogle.onResume();
                if (!webGoogleLoaded) {
                    webGoogleLoaded = true;
                    webGoogle.loadUrl(DEFAULT_GOOGLE_URL);
                }
                String gu = webGoogle.getUrl();
                if (gu != null && gu.startsWith("http") && !urlBar.hasFocus()) {
                    urlBar.setText(gu.replace("https://", "").replace("http://", ""));
                }
            } else {
                pauseWebViewMedia(webGoogle);
                webGoogle.onPause();
                webGoogle.setVisibility(View.GONE);
            }
        }
        // Page 3: Media & Camera Deck
        if (mediaDeckView != null) {
            if (targetPage == 3) {
                mediaDeckView.setVisibility(View.VISIBLE);
                mediaDeckView.setTranslationX(startX);
                mediaDeckView.setAlpha(0f);
                mediaDeckView.animate().translationX(0f).alpha(1f).setDuration(150).start();
            } else {
                mediaDeckView.setVisibility(View.GONE);
            }
        }
        updateStripIndicators();
        updateProximityGestureState();
        syncGestureContextToPc();
    }

    // ===== MULTITASKING / BACKGROUND TASK MANAGER INSIDE ZONE 3 =====
    private LinearLayout buildTaskManagerPane() {
        LinearLayout pane = new LinearLayout(this);
        pane.setOrientation(LinearLayout.VERTICAL);
        pane.setBackgroundColor(Color.parseColor("#06091A"));
        pane.setPadding(dp(10), dp(8), dp(10), dp(8));
        pane.setClickable(true);

        // Header Row
        LinearLayout head = new LinearLayout(this);
        head.setOrientation(LinearLayout.HORIZONTAL);
        head.setGravity(Gravity.CENTER_VERTICAL);
        head.setLayoutParams(new LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT
        ));

        TextView title = new TextView(this);
        title.setText("✦ ĐA NHIỆM • TÁC VỤ NGẦM");
        title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10.5f);
        title.setTypeface(null, Typeface.BOLD);
        title.setTextColor(Color.parseColor("#BAE6FD"));
        title.setLayoutParams(new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        head.addView(title);

        head.addView(makeToolBtn("↻", Color.parseColor("#38BDF8"), Color.parseColor("#BAE6FD"), new View.OnClickListener() {
            @Override public void onClick(View v) { refreshTaskManager(); }
        }));
        Button closeBtn = makeToolBtn("✕", Color.parseColor("#FB7185"), Color.parseColor("#FECDD3"), new View.OnClickListener() {
            @Override public void onClick(View v) { showTaskManager(false); }
        });
        ((LinearLayout.LayoutParams) closeBtn.getLayoutParams()).setMargins(0, 0, 0, 0);
        head.addView(closeBtn);
        pane.addView(head);

        // Live Phone RAM Card
        LinearLayout ramCard = new LinearLayout(this);
        ramCard.setOrientation(LinearLayout.VERTICAL);
        ramCard.setPadding(dp(8), dp(6), dp(8), dp(6));
        GradientDrawable rcBg = new GradientDrawable();
        rcBg.setColor(Color.parseColor("#0E1530"));
        rcBg.setCornerRadius(dp(8));
        rcBg.setStroke(dp(1), Color.parseColor("#334155"));
        ramCard.setBackground(rcBg);
        LinearLayout.LayoutParams rcLp = new LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT
        );
        rcLp.setMargins(0, dp(6), 0, dp(6));
        ramCard.setLayoutParams(rcLp);

        taskRamLabel = new TextView(this);
        taskRamLabel.setText("RAM ĐT: đang đọc...");
        taskRamLabel.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10f);
        taskRamLabel.setTypeface(null, Typeface.BOLD);
        taskRamLabel.setTextColor(Color.parseColor("#E2E8F0"));
        ramCard.addView(taskRamLabel);

        FrameLayout barTrack = new FrameLayout(this);
        GradientDrawable trBg = new GradientDrawable();
        trBg.setColor(Color.parseColor("#1E293B"));
        trBg.setCornerRadius(dp(4));
        barTrack.setBackground(trBg);
        LinearLayout.LayoutParams trLp = new LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, dp(6)
        );
        trLp.setMargins(0, dp(4), 0, 0);
        barTrack.setLayoutParams(trLp);

        taskRamFill = new View(this);
        GradientDrawable fillBg = new GradientDrawable(
            GradientDrawable.Orientation.LEFT_RIGHT,
            new int[] { Color.parseColor("#38BDF8"), Color.parseColor("#C084FC") }
        );
        fillBg.setCornerRadius(dp(4));
        taskRamFill.setBackground(fillBg);
        taskRamFill.setLayoutParams(new FrameLayout.LayoutParams(dp(80), ViewGroup.LayoutParams.MATCH_PARENT));
        barTrack.addView(taskRamFill);
        ramCard.addView(barTrack);

        taskStatusLine = new TextView(this);
        taskStatusLine.setText("Chọn từng tác vụ để tắt hoặc bấm Dọn tất cả");
        taskStatusLine.setTextSize(TypedValue.COMPLEX_UNIT_SP, 9f);
        taskStatusLine.setTextColor(Color.parseColor("#94A3B8"));
        LinearLayout.LayoutParams stLp = new LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT
        );
        stLp.setMargins(0, dp(3), 0, 0);
        taskStatusLine.setLayoutParams(stLp);
        ramCard.addView(taskStatusLine);
        pane.addView(ramCard);

        // Scrollable Tasks Container
        ScrollView sv = new ScrollView(this);
        sv.setOverScrollMode(View.OVER_SCROLL_NEVER);
        LinearLayout.LayoutParams svLp = new LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f
        );
        svLp.setMargins(0, 0, 0, dp(6));
        sv.setLayoutParams(svLp);

        taskListBox = new LinearLayout(this);
        taskListBox.setOrientation(LinearLayout.VERTICAL);
        sv.addView(taskListBox, new FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT
        ));
        pane.addView(sv);

        // Bottom Actions: Clean All Background + Native Android Recents
        LinearLayout foot = new LinearLayout(this);
        foot.setOrientation(LinearLayout.HORIZONTAL);
        foot.setLayoutParams(new LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, dp(36)
        ));

        Button cleanAllBtn = makeDeckActionBtn("✦ Dọn tất cả ngầm", Color.parseColor("#0D2B26"), Color.parseColor("#34D399"), Color.parseColor("#A7F3D0"), 11.5f);
        cleanAllBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { killAllBackgroundTasks(); }
        });
        LinearLayout.LayoutParams caLp = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1.8f);
        caLp.setMargins(0, 0, dp(6), 0);
        cleanAllBtn.setLayoutParams(caLp);
        foot.addView(cleanAllBtn);

        Button recentsBtn = makeDeckActionBtn("⊞ ĐT", Color.parseColor("#141B3A"), Color.parseColor("#818CF8"), Color.parseColor("#C7D2FE"), 11f);
        recentsBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) {
                new Thread(new Runnable() {
                    @Override public void run() {
                        postHubApi("/api/phone/key", "{\"key\":\"recent\"}");
                    }
                }).start();
            }
        });
        recentsBtn.setLayoutParams(new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 0.7f));
        foot.addView(recentsBtn);
        pane.addView(foot);

        return pane;
    }

    private void showTaskManager(boolean show) {
        if (taskManagerPane == null) return;
        taskManagerVisible = show;
        if (show) {
            taskManagerPane.setVisibility(View.VISIBLE);
            taskManagerPane.bringToFront();
            refreshTaskManager();
        } else {
            taskManagerPane.setVisibility(View.GONE);
        }
        updateProximityGestureState();
    }

    private void updatePhoneRamBar() {
        try {
            ActivityManager am = (ActivityManager) getSystemService(Context.ACTIVITY_SERVICE);
            if (am == null || taskRamLabel == null) return;
            ActivityManager.MemoryInfo mi = new ActivityManager.MemoryInfo();
            am.getMemoryInfo(mi);
            long totalMb = mi.totalMem / (1024L * 1024L);
            long availMb = mi.availMem / (1024L * 1024L);
            long usedMb = Math.max(0L, totalMb - availMb);
            int pct = totalMb > 0 ? (int) Math.round((usedMb * 100.0) / totalMb) : 50;
            taskRamLabel.setText(String.format(java.util.Locale.US,
                "RAM ĐT: %d / %d MB (%d%%) • Trống %d MB", usedMb, totalMb, pct, availMb));
            if (taskRamFill != null && taskRamFill.getParent() instanceof View) {
                final int parentW = ((View) taskRamFill.getParent()).getWidth();
                final int targetW = parentW > 0 ? Math.max(dp(10), (parentW * pct) / 100) : dp(Math.max(10, pct * 2));
                ViewGroup.LayoutParams lp = taskRamFill.getLayoutParams();
                lp.width = targetW;
                taskRamFill.setLayoutParams(lp);
            }
        } catch (Exception ignored) {}
    }

    private void addTaskSectionHeader(String label) {
        TextView tv = new TextView(this);
        tv.setText(label);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 9f);
        tv.setTypeface(null, Typeface.BOLD);
        tv.setTextColor(Color.parseColor("#7DD3FC"));
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT
        );
        lp.setMargins(0, dp(4), 0, dp(3));
        tv.setLayoutParams(lp);
        taskListBox.addView(tv);
    }

    private void addTaskRow(String name, String sub, boolean active, View.OnClickListener onKill) {
        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setPadding(dp(8), dp(5), dp(6), dp(5));
        GradientDrawable rBg = new GradientDrawable();
        rBg.setColor(active ? Color.parseColor("#111936") : Color.parseColor("#0A0F24"));
        rBg.setCornerRadius(dp(7));
        rBg.setStroke(dp(1), active ? Color.parseColor("#334155") : Color.parseColor("#1E293B"));
        row.setBackground(rBg);
        LinearLayout.LayoutParams rLp = new LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT
        );
        rLp.setMargins(0, 0, 0, dp(4));
        row.setLayoutParams(rLp);

        LinearLayout col = new LinearLayout(this);
        col.setOrientation(LinearLayout.VERTICAL);
        col.setLayoutParams(new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        TextView t1 = new TextView(this);
        t1.setText(name);
        t1.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10.5f);
        t1.setTypeface(null, Typeface.BOLD);
        t1.setTextColor(active ? Color.parseColor("#F1F5FF") : Color.parseColor("#64748B"));
        t1.setSingleLine(true);
        t1.setEllipsize(TextUtils.TruncateAt.END);
        col.addView(t1);

        TextView t2 = new TextView(this);
        t2.setText(sub);
        t2.setTextSize(TypedValue.COMPLEX_UNIT_SP, 8.8f);
        t2.setTextColor(active ? Color.parseColor("#94A3B8") : Color.parseColor("#475569"));
        t2.setSingleLine(true);
        t2.setEllipsize(TextUtils.TruncateAt.END);
        col.addView(t2);
        row.addView(col);

        if (active && onKill != null) {
            Button killBtn = makeToolBtn("✕ Tắt", Color.parseColor("#FB7185"), Color.parseColor("#FECDD3"), onKill);
            ((LinearLayout.LayoutParams) killBtn.getLayoutParams()).setMargins(dp(4), 0, 0, 0);
            row.addView(killBtn);
        } else {
            TextView idle = new TextView(this);
            idle.setText("Đã tắt");
            idle.setTextSize(TypedValue.COMPLEX_UNIT_SP, 9f);
            idle.setTextColor(Color.parseColor("#475569"));
            idle.setPadding(dp(6), 0, dp(4), 0);
            row.addView(idle);
        }
        taskListBox.addView(row);
    }

    private void refreshTaskManager() {
        updatePhoneRamBar();
        if (taskListBox == null) return;
        taskListBox.removeAllViews();

        addTaskSectionHeader("TÁC VỤ TRONG Ô 3");
        addTaskRow("TikTok PC Stream", tiktokStreamRunning ? "Đang stream 360×640 từ PC • Tắt về 0%" : "Đã tắt (0% PC / 0 MB ĐT)", tiktokStreamRunning, new View.OnClickListener() {
            @Override public void onClick(View v) {
                stopTikTokPcStream(true);
                if (zone3Page == 1) switchZone3Page(0, 1);
                if (taskStatusLine != null) taskStatusLine.setText("✓ Đã tắt hẳn TikTok PC Stream (0% CPU)!");
                refreshTaskManager();
            }
        });

        String webCur = (webApp != null && webApp.getUrl() != null) ? webApp.getUrl() : "";
        boolean webActive = !webCur.isEmpty() && !"about:blank".equals(webCur);
        String webHost = webActive ? webCur.replace("https://", "").replace("http://", "") : "Đã giải phóng";
        addTaskRow("Trình duyệt Web / YT", webHost, webActive, new View.OnClickListener() {
            @Override public void onClick(View v) {
                if (webApp != null) {
                    pauseWebViewMedia(webApp);
                    webApp.loadUrl("about:blank");
                    webApp.clearHistory();
                }
                if (taskStatusLine != null) taskStatusLine.setText("✓ Đã tắt tab Web / YT khỏi RAM!");
                refreshTaskManager();
            }
        });

        addTaskSectionHeader("ỨNG DỤNG NGẦM TRÊN ĐIỆN THOẠI");
        final TextView loadingTv = new TextView(this);
        loadingTv.setText("Đang quét tiến trình ngầm...");
        loadingTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 9.5f);
        loadingTv.setTextColor(Color.parseColor("#64748B"));
        loadingTv.setPadding(dp(4), dp(4), dp(4), dp(4));
        taskListBox.addView(loadingTv);

        new Thread(new Runnable() {
            @Override public void run() {
                final String finalResp = getHubApi("/api/phone/tasks");
                uiHandler.post(new Runnable() {
                    @Override public void run() {
                        if (taskListBox == null) return;
                        taskListBox.removeView(loadingTv);
                        if (finalResp == null) {
                            TextView err = new TextView(MainActivity.this);
                            err.setText("Mở pc-hub.exe trên PC để quét & tắt app ngầm ADB.");
                            err.setTextSize(TypedValue.COMPLEX_UNIT_SP, 9.2f);
                            err.setTextColor(Color.parseColor("#94A3B8"));
                            taskListBox.addView(err);
                            return;
                        }
                        try {
                            JSONObject obj = new JSONObject(finalResp);
                            JSONArray arr = obj.optJSONArray("tasks");
                            if (arr == null || arr.length() == 0) {
                                TextView empty = new TextView(MainActivity.this);
                                empty.setText("✓ Không có ứng dụng ngầm nặng nào đang chạy!");
                                empty.setTextSize(TypedValue.COMPLEX_UNIT_SP, 9.5f);
                                empty.setTextColor(Color.parseColor("#34D399"));
                                empty.setPadding(dp(4), dp(4), dp(4), dp(4));
                                taskListBox.addView(empty);
                                return;
                            }
                            for (int i = 0; i < arr.length(); i++) {
                                JSONObject it = arr.getJSONObject(i);
                                final String pkg = it.optString("package", "");
                                final String lbl = it.optString("label", pkg);
                                double mb = it.optDouble("ram_mb", 0.0);
                                String sub = String.format(java.util.Locale.US, "%.0f MB • %s", mb, pkg);
                                addTaskRow(lbl, sub, true, new View.OnClickListener() {
                                    @Override public void onClick(View v) {
                                        killSingleBgPackage(pkg, lbl);
                                    }
                                });
                            }
                        } catch (Exception ignored) {}
                    }
                });
            }
        }).start();
    }

    private void killSingleBgPackage(final String pkg, final String label) {
        if (taskStatusLine != null) taskStatusLine.setText("Đang tắt " + label + "...");
        new Thread(new Runnable() {
            @Override public void run() {
                String body = "{\"package\":" + jsQuote(pkg) + "}";
                postHubApi("/api/phone/kill_task", body);
                uiHandler.post(new Runnable() {
                    @Override public void run() {
                        if (taskStatusLine != null) taskStatusLine.setText("✓ Đã tắt " + label + "!");
                        refreshTaskManager();
                    }
                });
            }
        }).start();
    }

    private void killAllBackgroundTasks() {
        if (taskStatusLine != null) taskStatusLine.setText("Đang dọn tất cả tác vụ ngầm...");
        // Also unload inactive Zone 3 WebView to maximize free RAM!
        if (zone3Page != 1 && tiktokStreamRunning) {
            stopTikTokPcStream(false);
        } else if (zone3Page != 0 && webApp != null) {
            pauseWebViewMedia(webApp);
            webApp.onPause();
            webApp.loadUrl("about:blank");
        }
        new Thread(new Runnable() {
            @Override public void run() {
                postHubApi("/api/phone/kill_task", "{\"package\":\"__ALL__\"}");
                uiHandler.post(new Runnable() {
                    @Override public void run() {
                        if (taskStatusLine != null) taskStatusLine.setText("✓ Đã dọn sạch tất cả tác vụ ngầm!");
                        refreshTaskManager();
                    }
                });
            }
        }).start();
    }

    private String getUrlText(String urlStr) {
        HttpURLConnection conn = null;
        try {
            conn = (HttpURLConnection) new URL(urlStr).openConnection();
            conn.setRequestMethod("GET");
            conn.setConnectTimeout(1800);
            conn.setReadTimeout(2500);
            if (conn.getResponseCode() >= 200 && conn.getResponseCode() < 300) {
                BufferedReader br = new BufferedReader(new InputStreamReader(conn.getInputStream(), "UTF-8"));
                StringBuilder sb = new StringBuilder();
                String line;
                while ((line = br.readLine()) != null) sb.append(line);
                br.close();
                return sb.toString();
            }
        } catch (Exception ignored) {
        } finally {
            if (conn != null) conn.disconnect();
        }
        return null;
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
        switchZone3Page(show ? 3 : 0, show ? -1 : 1);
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
                postHubApi("/api/pc/action", "{\"action\":" + jsQuote(action) + "}");
            }
        }).start();
    }

    private void openStockCamera() {
        openEmbeddedCamera();
    }

    private void ensureCameraThread() {
        if (cameraThread == null) {
            cameraThread = new HandlerThread("PcHubCamera");
            cameraThread.start();
            cameraHandler = new Handler(cameraThread.getLooper());
        }
    }

    @SuppressWarnings("deprecation")
    private FrameLayout buildEmbeddedCameraPane() {
        ensureCameraThread();
        FrameLayout wrap = new FrameLayout(this);
        wrap.setBackgroundColor(Color.BLACK);
        wrap.setClickable(true);

        cameraTexture = new TextureView(this);
        cameraTexture.setLayoutParams(new FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT
        ));
        cameraTexture.setSurfaceTextureListener(new TextureView.SurfaceTextureListener() {
            @Override
            public void onSurfaceTextureAvailable(SurfaceTexture surface, int width, int height) {
                pendingSurface = surface;
                if (cameraVisible) {
                    postCameraOpen(surface);
                }
            }
            @Override
            public void onSurfaceTextureSizeChanged(SurfaceTexture surface, int width, int height) {
                applyCameraAspectTransform(width, height, lastCamPreviewW, lastCamPreviewH, lastCamOrient);
            }
            @Override
            public boolean onSurfaceTextureDestroyed(SurfaceTexture surface) {
                pendingSurface = null;
                releaseActiveCameraSync();
                return true;
            }
            @Override public void onSurfaceTextureUpdated(SurfaceTexture surface) {}
        });
        wrap.addView(cameraTexture);

        // Top floating status pill inside Zone 3 Camera
        cameraStatusTxt = new TextView(this);
        cameraStatusTxt.setText("● CAM TRƯỚC • TRONG Ô 3");
        cameraStatusTxt.setTextSize(TypedValue.COMPLEX_UNIT_SP, 9.5f);
        cameraStatusTxt.setTypeface(null, Typeface.BOLD);
        cameraStatusTxt.setTextColor(Color.parseColor("#A7F3D0"));
        cameraStatusTxt.setPadding(dp(8), dp(3), dp(8), dp(3));
        GradientDrawable stBg = new GradientDrawable();
        stBg.setColor(Color.parseColor("#AA040612"));
        stBg.setCornerRadius(dp(99));
        stBg.setStroke(dp(1), Color.parseColor("#34D399"));
        cameraStatusTxt.setBackground(stBg);
        FrameLayout.LayoutParams stLp = new FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT
        );
        stLp.gravity = Gravity.TOP | Gravity.START;
        stLp.setMargins(dp(8), dp(8), 0, 0);
        wrap.addView(cameraStatusTxt, stLp);

        // Bottom floating controls bar inside Zone 3 Camera
        LinearLayout ctrl = new LinearLayout(this);
        ctrl.setOrientation(LinearLayout.HORIZONTAL);
        ctrl.setGravity(Gravity.CENTER);
        ctrl.setBackgroundColor(Color.parseColor("#BB040612"));
        ctrl.setPadding(dp(8), dp(6), dp(8), dp(6));

        cameraSwitchBtn = makeDeckActionBtn("🔄 Đổi Cam", Color.parseColor("#141B3A"), Color.parseColor("#38BDF8"), Color.parseColor("#BAE6FD"), 11f);
        cameraSwitchBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { switchEmbeddedCamera(); }
        });
        LinearLayout.LayoutParams swLp = new LinearLayout.LayoutParams(0, dp(34), 1f);
        swLp.setMargins(0, 0, dp(6), 0);
        cameraSwitchBtn.setLayoutParams(swLp);
        ctrl.addView(cameraSwitchBtn);

        Button snapBtn = makeDeckActionBtn("📸 Chụp", Color.parseColor("#0D2B26"), Color.parseColor("#34D399"), Color.WHITE, 11.5f);
        snapBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { captureEmbeddedPhoto(); }
        });
        LinearLayout.LayoutParams shLp = new LinearLayout.LayoutParams(0, dp(34), 1f);
        shLp.setMargins(0, 0, dp(6), 0);
        snapBtn.setLayoutParams(shLp);
        ctrl.addView(snapBtn);

        Button closeBtn = makeDeckActionBtn("✕ Đóng", Color.parseColor("#2B111C"), Color.parseColor("#FB7185"), Color.parseColor("#FECDD3"), 11f);
        closeBtn.setOnClickListener(new View.OnClickListener() {
            @Override public void onClick(View v) { closeEmbeddedCamera(); }
        });
        closeBtn.setLayoutParams(new LinearLayout.LayoutParams(0, dp(34), 0.9f));
        ctrl.addView(closeBtn);

        FrameLayout.LayoutParams cLp = new FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT
        );
        cLp.gravity = Gravity.BOTTOM;
        wrap.addView(ctrl, cLp);

        return wrap;
    }

    @SuppressWarnings("deprecation")
    private int findCameraId(int desiredFacing) {
        int count = Camera.getNumberOfCameras();
        int fallback = -1;
        Camera.CameraInfo info = new Camera.CameraInfo();
        for (int i = 0; i < count; i++) {
            Camera.getCameraInfo(i, info);
            if (fallback < 0) fallback = i;
            if (info.facing == desiredFacing) return i;
        }
        return fallback;
    }

    private void openEmbeddedCamera() {
        if (cameraPane == null) return;
        ensureCameraThread();
        boolean wasVisible = cameraVisible;
        // Ensure gesture phone-camera releases hardware synchronously BEFORE opening Embedded Camera!
        if (phoneCamStreamer != null && phoneCamStreamer.isRunning()) {
            phoneCamStreamer.stopBlocking();
        }
        cameraVisible = true;
        updateProximityGestureState();
        cameraPane.setVisibility(View.VISIBLE);
        cameraPane.bringToFront();
        SurfaceTexture st = cameraTexture.isAvailable() ? cameraTexture.getSurfaceTexture() : pendingSurface;
        if (st != null && (!wasVisible || activeCamera == null)) {
            postCameraOpen(st);
        }
    }

    private void closeEmbeddedCamera() {
        if (!cameraVisible && activeCamera == null) {
            if (cameraPane != null) cameraPane.setVisibility(View.GONE);
            return;
        }
        cameraVisible = false;
        updateProximityGestureState();
        ensureCameraThread();
        cameraHandler.removeCallbacksAndMessages(null);
        // Detach & release camera cleanly on background thread BEFORE setting TextureView GONE!
        cameraHandler.post(new Runnable() {
            @Override
            public void run() {
                releaseActiveCameraSync();
                uiHandler.post(new Runnable() {
                    @Override
                    public void run() {
                        if (!cameraVisible && cameraPane != null) {
                            cameraPane.setVisibility(View.GONE);
                        }
                    }
                });
            }
        });
    }

    @SuppressWarnings("deprecation")
    private void switchEmbeddedCamera() {
        if (!cameraVisible) return;
        currentCameraFacing = (currentCameraFacing == Camera.CameraInfo.CAMERA_FACING_FRONT)
            ? Camera.CameraInfo.CAMERA_FACING_BACK
            : Camera.CameraInfo.CAMERA_FACING_FRONT;
        SurfaceTexture st = cameraTexture.isAvailable() ? cameraTexture.getSurfaceTexture() : pendingSurface;
        if (st != null) {
            postCameraOpen(st);
        }
    }

    private void postCameraOpen(final SurfaceTexture surface) {
        ensureCameraThread();
        cameraHandler.removeCallbacksAndMessages(null);
        cameraHandler.post(new Runnable() {
            @Override
            public void run() {
                startCameraOnSurfaceSync(surface);
            }
        });
    }

    @SuppressWarnings("deprecation")
    private void startCameraOnSurfaceSync(SurfaceTexture surface) {
        synchronized (cameraLock) {
            releaseActiveCameraSync();
            if (!cameraVisible || surface == null) return;

            int camId = findCameraId(currentCameraFacing);
            if (camId < 0) {
                uiHandler.post(new Runnable() {
                    @Override public void run() {
                        if (cameraStatusTxt != null) cameraStatusTxt.setText("⚠ Không tìm thấy Camera");
                    }
                });
                return;
            }
            try {
                Camera cam = Camera.open(camId);
                if (!cameraVisible) {
                    try { cam.release(); } catch (Exception ignored) {}
                    return;
                }
                Camera.CameraInfo info = new Camera.CameraInfo();
                Camera.getCameraInfo(camId, info);
                int rotation = getWindowManager().getDefaultDisplay().getRotation();
                int degrees = 0;
                switch (rotation) {
                    case Surface.ROTATION_0: degrees = 0; break;
                    case Surface.ROTATION_90: degrees = 90; break;
                    case Surface.ROTATION_180: degrees = 180; break;
                    case Surface.ROTATION_270: degrees = 270; break;
                }
                int displayOrient;
                if (info.facing == Camera.CameraInfo.CAMERA_FACING_FRONT) {
                    displayOrient = (info.orientation + degrees) % 360;
                    displayOrient = (360 - displayOrient) % 360;
                } else {
                    displayOrient = (info.orientation - degrees + 360) % 360;
                }
                cam.setDisplayOrientation(displayOrient);

                Camera.Parameters params = cam.getParameters();
                // Pick crisp, low-RAM preview size (~640x480) to keep SM-G5700 3GB RAM rock-solid!
                List<Camera.Size> sizes = params.getSupportedPreviewSizes();
                if (sizes != null && !sizes.isEmpty()) {
                    Camera.Size best = sizes.get(0);
                    int bestDiff = Integer.MAX_VALUE;
                    for (Camera.Size sz : sizes) {
                        int diff = Math.abs(sz.width - 640) + Math.abs(sz.height - 480);
                        if (diff < bestDiff) {
                            bestDiff = diff;
                            best = sz;
                        }
                    }
                    params.setPreviewSize(best.width, best.height);
                }
                // Pick lightweight JPEG picture size (~1280x960) to prevent 13MP OOM crashes!
                List<Camera.Size> picSizes = params.getSupportedPictureSizes();
                if (picSizes != null && !picSizes.isEmpty()) {
                    Camera.Size bestPic = picSizes.get(0);
                    int bestDiff = Integer.MAX_VALUE;
                    for (Camera.Size sz : picSizes) {
                        int diff = Math.abs(sz.width - 1280) + Math.abs(sz.height - 960);
                        if (diff < bestDiff) {
                            bestDiff = diff;
                            bestPic = sz;
                        }
                    }
                    params.setPictureSize(bestPic.width, bestPic.height);
                }
                List<String> focusModes = params.getSupportedFocusModes();
                if (focusModes != null && focusModes.contains(Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE)) {
                    params.setFocusMode(Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE);
                }
                try { cam.setParameters(params); } catch (Exception ignored) {}
                cam.setPreviewTexture(surface);
                cam.startPreview();
                activeCamera = cam;
                takingPicture = false;

                Camera.Size actualPreview = cam.getParameters().getPreviewSize();
                final int pw = actualPreview != null ? actualPreview.width : 640;
                final int ph = actualPreview != null ? actualPreview.height : 480;
                final int orient = displayOrient;
                lastCamPreviewW = pw;
                lastCamPreviewH = ph;
                lastCamOrient = orient;

                final String lbl = (info.facing == Camera.CameraInfo.CAMERA_FACING_FRONT)
                    ? "● CAM TRƯỚC • ĐÚNG TỈ LỆ"
                    : "● CAM SAU • ĐÚNG TỈ LỆ";
                uiHandler.post(new Runnable() {
                    @Override public void run() {
                        if (cameraTexture != null) {
                            applyCameraAspectTransform(cameraTexture.getWidth(), cameraTexture.getHeight(), pw, ph, orient);
                        }
                        if (cameraStatusTxt != null) cameraStatusTxt.setText(lbl);
                    }
                });
            } catch (Exception e) {
                releaseActiveCameraSync();
                final String err = "⚠ Lỗi mở Camera: " + e.getMessage();
                uiHandler.post(new Runnable() {
                    @Override public void run() {
                        if (cameraStatusTxt != null) cameraStatusTxt.setText(err);
                    }
                });
            }
        }
    }

    @SuppressWarnings("deprecation")
    private void captureEmbeddedPhoto() {
        if (!cameraVisible || takingPicture) return;
        ensureCameraThread();
        takingPicture = true;
        if (cameraStatusTxt != null) cameraStatusTxt.setText("📸 Đang chụp...");
        cameraHandler.post(new Runnable() {
            @Override
            public void run() {
                synchronized (cameraLock) {
                    if (activeCamera == null || !cameraVisible) {
                        takingPicture = false;
                        return;
                    }
                    final Camera capturedCam = activeCamera;
                    try {
                        capturedCam.takePicture(null, null, new Camera.PictureCallback() {
                            @Override
                            public void onPictureTaken(final byte[] data, Camera camera) {
                                new Thread(new Runnable() {
                                    @Override
                                    public void run() {
                                        String savedMsg = "⚠ Lỗi lưu ảnh";
                                        try {
                                            File dir = new File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DCIM), "PCHub");
                                            if (!dir.exists()) dir.mkdirs();
                                            String ts = new SimpleDateFormat("yyyyMMdd_HHmmss", Locale.US).format(new Date());
                                            File out = new File(dir, "pchub_" + ts + ".jpg");
                                            FileOutputStream fos = new FileOutputStream(out);
                                            fos.write(data);
                                            fos.close();
                                            savedMsg = "✓ Đã lưu: DCIM/PCHub/" + out.getName();
                                        } catch (Exception ignored) {}
                                        final String msg = savedMsg;
                                        uiHandler.post(new Runnable() {
                                            @Override public void run() {
                                                if (cameraStatusTxt != null && cameraVisible) cameraStatusTxt.setText(msg);
                                            }
                                        });
                                    }
                                }).start();

                                // Safely resume preview ONLY if the exact same camera is still open & visible!
                                cameraHandler.post(new Runnable() {
                                    @Override
                                    public void run() {
                                        synchronized (cameraLock) {
                                            if (cameraVisible && activeCamera == capturedCam) {
                                                try { activeCamera.startPreview(); } catch (Exception ignored) {}
                                            }
                                            takingPicture = false;
                                        }
                                    }
                                });
                            }
                        });
                    } catch (Exception e) {
                        takingPicture = false;
                    }
                }
            }
        });
    }

    @SuppressWarnings("deprecation")
    private void releaseActiveCameraSync() {
        synchronized (cameraLock) {
            if (activeCamera != null) {
                try { activeCamera.setPreviewCallback(null); } catch (Exception ignored) {}
                try { activeCamera.stopPreview(); } catch (Exception ignored) {}
                try { activeCamera.setPreviewTexture(null); } catch (Exception ignored) {}
                try { activeCamera.release(); } catch (Exception ignored) {}
                activeCamera = null;
            }
            takingPicture = false;
        }
    }

    // Keeps TextureView Camera preview in 100% true undistorted proportion (center-crop, zero stretching!)
    private void applyCameraAspectTransform(int viewW, int viewH, int previewW, int previewH, int displayOrient) {
        if (cameraTexture == null || viewW <= 0 || viewH <= 0 || previewW <= 0 || previewH <= 0) return;
        boolean swapped = (displayOrient == 90 || displayOrient == 270);
        float bufW = swapped ? previewH : previewW;
        float bufH = swapped ? previewW : previewH;
        float viewRatio = (float) viewW / (float) viewH;
        float bufRatio = bufW / bufH;

        float scaleX = 1.0f;
        float scaleY = 1.0f;
        if (bufRatio > viewRatio) {
            scaleX = bufRatio / viewRatio;
        } else {
            scaleY = viewRatio / bufRatio;
        }
        Matrix m = new Matrix();
        m.setScale(scaleX, scaleY, viewW * 0.5f, viewH * 0.5f);
        cameraTexture.setTransform(m);
    }

    // Horizontal swipe detector for Zone 3: Swipe Left / Right smoothly cycles Web <-> TikTok 9:16 <-> Media & Cam!
    private class SwipeableZone3Layout extends FrameLayout {
        private float downX = 0f;
        private float downY = 0f;
        private boolean handledSwipe = false;

        SwipeableZone3Layout(Context ctx) {
            super(ctx);
        }

        @Override
        public boolean onInterceptTouchEvent(MotionEvent ev) {
            if (cameraVisible || taskManagerVisible) return super.onInterceptTouchEvent(ev);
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
                        if (Math.abs(dx) > Math.abs(dy) * 1.8f && Math.abs(dx) > dp(62)) {
                            handledSwipe = true;
                            if (dx < 0) {
                                // Swipe Left -> Next tab (0: YT -> 1: TikTok -> 2: Google -> 3: Media -> 0)
                                switchZone3Page((zone3Page + 1) % 4, -1);
                            } else {
                                // Swipe Right -> Prev tab
                                switchZone3Page((zone3Page + 3) % 4, 1);
                            }
                            return true;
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
            if (phoneCamStreamer != null && phoneCamStreamer.isRunning()) {
                phoneCamStreamer.stopBlocking();
            }
            closeEmbeddedCamera();
            standbyOverlay.setVisibility(View.VISIBLE);
            lp.screenBrightness = 0.01f;
        } else {
            standbyOverlay.setVisibility(View.GONE);
            int restoreB = userTargetBrightness >= 2 ? userTargetBrightness : DEFAULT_BRIGHTNESS;
            lastKnownBrightness = restoreB;
            shieldDimmedBrightness = false;
            lp.screenBrightness = Math.max(0.01f, restoreB / 255.0f);
        }
        getWindow().setAttributes(lp);
        applyImmersiveMode();
        updateProximityGestureState();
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
                    try { Thread.sleep(5000); } catch (InterruptedException ignored) {}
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
                bright = Settings.System.getInt(getContentResolver(), Settings.System.SCREEN_BRIGHTNESS, DEFAULT_BRIGHTNESS);
            } catch (Exception ignored) {
                bright = DEFAULT_BRIGHTNESS;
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

        // Real-time 24/7 Anti-Brownout & Thermal Protection Watchdog (prevents degraded-battery shutdown!)
        applyBrownoutShield(voltMv, tempC, cap);

        postHubApi("/api/phone/report", json);
    }

    private void applyBrownoutShield(final int voltMv, final float tempC, final int cap) {
        if (voltMv <= 0) return;
        // 4-Tier Anti-Brownout Shield for degraded 2016 SM-G5700 battery (sustains 50% brightness):
        //   Tier 4 Emergency (< 3.50V or >= 44.0C): drop brightness to 35% floor + stop stream & cam
        //   Tier 3 Protect   (< 3.58V or >= 42.5C): pause Phone Cam (0 mA) -> STK3013 (<1 mA), keep 50% brightness
        //   Tier 2 Eco-Cap   (< 3.68V or >= 41.0C): cap Phone Cam to (7000,7000) 7 FPS, keep 50% brightness
        //   Tier 1 Recovered (>= 3.74V and < 39.5C): restore full 15 FPS awake & auto-resume cam if shield paused it
        final boolean tier4Emergency = (voltMv < 3500) || (tempC >= 44.0f);
        final boolean tier3StopCam = (voltMv < 3580) || (tempC >= 42.5f);
        final boolean tier2EcoCap = (voltMv < 3680) || (tempC >= 41.0f);
        final boolean tier1Recovered = (voltMv >= 3740) && (tempC < 39.5f);

        if (!tier4Emergency && !tier3StopCam && !tier2EcoCap
            && !(tier1Recovered && (shieldDimmedBrightness || shieldEcoPausedCam))) {
            if (phoneCamStreamer != null && tier1Recovered) {
                phoneCamStreamer.setEcoPowerCap(false);
            }
            return;
        }

        uiHandler.post(new Runnable() {
            @Override public void run() {
                if (standbyOverlay != null && standbyOverlay.getVisibility() == View.VISIBLE) return;

                // Tier 3 / 4: cut Phone Camera (~150-220 mA) BEFORE ever touching 50% brightness!
                if ((tier4Emergency || tier3StopCam) && gestureMode == GESTURE_CAMERA
                    && phoneCamStreamer != null && phoneCamStreamer.isRunning()) {
                    shieldEcoPausedCam = true;
                    gestureMode = GESTURE_ECO_PROX;
                    phoneCamStreamer.stopAsync();
                    updateTikTokProxBtnStyle();
                    updateProximityGestureState();
                    showShieldNotice(String.format(java.util.Locale.US,
                        "⚡ Bảo vệ pin (%.2fV • %.1f°C) — tạm tắt Cam cử chỉ, giữ STK3013 (<1mA) & sáng 50%%",
                        voltMv / 1000.0f, tempC));
                } else if (tier2EcoCap && phoneCamStreamer != null) {
                    // Tier 2: cap Phone Cam hardware clock to 7 FPS while keeping 50% brightness!
                    phoneCamStreamer.setEcoPowerCap(true);
                } else if (tier1Recovered) {
                    if (phoneCamStreamer != null) {
                        phoneCamStreamer.setEcoPowerCap(false);
                    }
                    if (shieldEcoPausedCam && gestureMode == GESTURE_ECO_PROX) {
                        shieldEcoPausedCam = false;
                        gestureMode = GESTURE_CAMERA;
                        updateTikTokProxBtnStyle();
                        updateProximityGestureState();
                        showShieldNotice(String.format(java.util.Locale.US,
                            "✓ Pin ổn định (%.2fV • %.1f°C) — tự bật lại Camera cử chỉ!",
                            voltMv / 1000.0f, tempC));
                    }
                }

                if (tier4Emergency) {
                    int safeCap = 88; // ~35% readable emergency floor (never pitch-dark!)
                    int curB = lastKnownBrightness >= 2 ? lastKnownBrightness : DEFAULT_BRIGHTNESS;
                    if (curB > safeCap) {
                        lastKnownBrightness = safeCap;
                        shieldDimmedBrightness = true;
                        WindowManager.LayoutParams lp = getWindow().getAttributes();
                        lp.screenBrightness = Math.max(0.05f, safeCap / 255.0f);
                        getWindow().setAttributes(lp);
                    }
                    closeEmbeddedCamera();
                    if (tiktokStreamRunning) {
                        stopTikTokPcStream(false);
                        if (zone3Page == 1) switchZone3Page(0, 1);
                    }
                    showShieldNotice(String.format(java.util.Locale.US,
                        "⚡ Bảo vệ chống sập nguồn (%.2fV • %.1f°C) — đã tạm giảm sáng & ngắt stream",
                        voltMv / 1000.0f, tempC));
                } else if (tier3StopCam) {
                    // Hold 50% (128/255) ceiling: never dim below 50% on Tier 3 dip
                    int safeCap = DEFAULT_BRIGHTNESS;
                    int curB = lastKnownBrightness >= 2 ? lastKnownBrightness : DEFAULT_BRIGHTNESS;
                    if (curB > safeCap) {
                        lastKnownBrightness = safeCap;
                        shieldDimmedBrightness = true;
                        WindowManager.LayoutParams lp = getWindow().getAttributes();
                        lp.screenBrightness = Math.max(0.05f, safeCap / 255.0f);
                        getWindow().setAttributes(lp);
                    }
                    if (zone3Page != 1 && tiktokStreamRunning) {
                        stopTikTokPcStream(false);
                    }
                } else if (tier1Recovered && shieldDimmedBrightness) {
                    // Auto-recover user's target brightness (default 50%) once voltage & temp stabilize
                    int restoreB = Math.max(DEFAULT_BRIGHTNESS, Math.min(255, userTargetBrightness));
                    shieldDimmedBrightness = false;
                    lastKnownBrightness = restoreB;
                    WindowManager.LayoutParams lp = getWindow().getAttributes();
                    lp.screenBrightness = Math.max(0.05f, restoreB / 255.0f);
                    getWindow().setAttributes(lp);
                }
            }
        });
    }

    private void showShieldNotice(final String msg) {
        if (powerShieldBanner == null) return;
        long now = SystemClock.uptimeMillis();
        if (now - lastShieldBannerMs < 15000L) return;
        lastShieldBannerMs = now;
        powerShieldBanner.setText(msg);
        powerShieldBanner.setVisibility(View.VISIBLE);
        powerShieldBanner.bringToFront();
        uiHandler.postDelayed(new Runnable() {
            @Override public void run() {
                if (powerShieldBanner != null) powerShieldBanner.setVisibility(View.GONE);
            }
        }, 6000);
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
                                postHubApi("/api/clipboard", "{\"text\":" + jsQuote(text) + "}");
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
    protected void onPause() {
        if (proximityEngine != null) {
            proximityEngine.stop();
        }
        if (phoneCamStreamer != null) {
            phoneCamStreamer.stopBlocking();
        }
        stopTikTokPcStream(false);
        if (cameraHandler != null) {
            cameraHandler.removeCallbacksAndMessages(null);
        }
        releaseActiveCameraSync();
        if (webHub != null) {
            try { webHub.onPause(); } catch (Exception ignored) {}
        }
        if (webApp != null) {
            try { webApp.onPause(); } catch (Exception ignored) {}
        }
        if (webGoogle != null) {
            try { webGoogle.onPause(); } catch (Exception ignored) {}
        }
        super.onPause();
    }

    @Override
    protected void onResume() {
        super.onResume();
        applyImmersiveMode();
        if (webHub != null) {
            try { webHub.onResume(); } catch (Exception ignored) {}
        }
        if (webApp != null && zone3Page == 0) {
            try { webApp.onResume(); } catch (Exception ignored) {}
        }
        if (webGoogle != null && zone3Page == 2) {
            try { webGoogle.onResume(); } catch (Exception ignored) {}
        }
        if (zone3Page == 1 && !cameraVisible) {
            startTikTokPcStream(false);
        }
        if (cameraVisible && cameraTexture != null && cameraTexture.isAvailable()) {
            postCameraOpen(cameraTexture.getSurfaceTexture());
        }
        updateProximityGestureState();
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
        if (taskManagerVisible) {
            showTaskManager(false);
        } else if (cameraVisible) {
            closeEmbeddedCamera();
        } else if (zone3Page != 0) {
            switchZone3Page(0, 1);
        } else if (customVideoView != null && customVideoCallback != null) {
            customVideoCallback.onCustomViewHidden();
        } else if (webApp != null && webApp.canGoBack()) {
            webApp.goBack();
        }
    }

    private static void destroyWebViewSafe(WebView wv) {
        if (wv == null) return;
        try {
            if (wv.getParent() instanceof ViewGroup) {
                ((ViewGroup) wv.getParent()).removeView(wv);
            }
            wv.stopLoading();
            wv.loadUrl("about:blank");
            wv.clearHistory();
            wv.removeAllViews();
            wv.destroy();
        } catch (Exception ignored) {}
    }

    @Override
    protected void onDestroy() {
        kvmRunning = false;
        Socket ks = activeKvmSocket;
        if (ks != null) {
            try { ks.close(); } catch (Exception ignored) {}
            activeKvmSocket = null;
        }
        if (proximityEngine != null) {
            proximityEngine.stop();
            proximityEngine = null;
        }
        if (phoneCamStreamer != null) {
            phoneCamStreamer.destroy();
            phoneCamStreamer = null;
        }
        stopTikTokPcStream(false);
        if (cameraHandler != null) {
            cameraHandler.removeCallbacksAndMessages(null);
        }
        releaseActiveCameraSync();
        if (cameraThread != null) {
            try { cameraThread.quitSafely(); } catch (Exception ignored) {}
            cameraThread = null;
            cameraHandler = null;
        }
        uiHandler.removeCallbacksAndMessages(null);
        if (clipMgr != null && clipListener != null) {
            try { clipMgr.removePrimaryClipChangedListener(clipListener); } catch (Exception ignored) {}
        }
        if (tiktokBufA != null && !tiktokBufA.isRecycled()) {
            tiktokBufA.recycle();
            tiktokBufA = null;
        }
        if (tiktokBufB != null && !tiktokBufB.isRecycled()) {
            tiktokBufB.recycle();
            tiktokBufB = null;
        }
        destroyWebViewSafe(webHub);
        webHub = null;
        destroyWebViewSafe(webApp);
        webApp = null;
        destroyWebViewSafe(webGoogle);
        webGoogle = null;
        super.onDestroy();
    }
}
