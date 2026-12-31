package com.pchub.kiosk;

import android.net.Uri;
import android.webkit.WebView;

/**
 * Lightweight host/path ad blocker & YouTube ad-skipper for Zone 3 WebView.
 */
final class AdBlocker {
    private AdBlocker() {}

    private static final String[] BLOCKED_AD_HOSTS = new String[] {
        "doubleclick.net", "googlesyndication.com", "googleadservices.com", "adservice.google.com",
        "pagead2.googlesyndication.com", "tpc.googlesyndication.com", "2mdn.net",
        "google-analytics.com", "googletagmanager.com", "fundingchoicesmessages.google.com",
        "ads.tiktok.com", "ads-sg.tiktok.com", "ads-va.tiktok.com", "ads-api.tiktok.com",
        "business-api.tiktok.com", "analytics.tiktok.com", "analytics-sg.tiktok.com",
        "p16-ad-sg.ibyteimg.com", "v16-ad.tiktokcdn.com",
        "adnxs.com", "taboola.com", "outbrain.com", "criteo.com", "criteo.net",
        "pubmatic.com", "rubiconproject.com", "openx.net", "scorecardresearch.com",
        "moatads.com", "amazon-adsystem.com", "mgid.com", "popads.net", "propellerads.com",
        "admicro.vn", "adtima.vn", "ants.vn", "eclick.vn", "sentry.io", "hotjar.com", "clarity.ms"
    };

    static boolean isBlockedAdRequest(Uri uri) {
        if (uri == null) return false;
        String host = uri.getHost();
        if (host != null) {
            String h = host.toLowerCase();
            // NEVER block login / security / OAuth endpoints!
            if (h.contains("mssdk") || h.contains("passport") || h.contains("accounts.google.com")) {
                return false;
            }
            for (String blocked : BLOCKED_AD_HOSTS) {
                if (h.equals(blocked) || h.endsWith("." + blocked)) {
                    return true;
                }
            }
        }
        String path = uri.getPath();
        if (path != null) {
            String p = path.toLowerCase();
            if (p.contains("/pagead/") || p.contains("/api/stats/ads")
                || p.contains("/ptracking") || p.contains("/get_midroll_info")) {
                return true;
            }
        }
        return false;
    }

    static void injectYouTubeAdBlock(WebView view) {
        if (view == null) return;
        String js =
            "(function(){"
            + "if(!document.getElementById('pchub-yt-ad')){"
            + "var st=document.createElement('style');st.id='pchub-yt-ad';"
            + "st.textContent='ytm-promoted-sparkles-web-renderer,ad-slot-renderer,ytm-companion-slot,ytm-in-feed-ad-layout-renderer,ytm-statement-banner-renderer,.ytp-ad-overlay-container,.ytp-ad-message-container{display:none!important;}';"
            + "if(document.head)document.head.appendChild(st);}"
            + "if(!window.__pchubYtAdSkip){window.__pchubYtAdSkip=true;"
            + "setInterval(function(){"
            + "var skip=document.querySelector('.ytp-skip-ad-button,.ytp-ad-skip-button,.ytp-ad-skip-button-modern');"
            + "if(skip){try{skip.click();}catch(_){}}"
            + "var pl=document.querySelector('.html5-video-player.ad-showing');"
            + "if(pl){var v=pl.querySelector('video');if(v&&v.duration&&isFinite(v.duration)&&v.currentTime<v.duration-0.2){v.muted=true;v.currentTime=v.duration-0.1;}}"
            + "},450);}"
            + "})();";
        view.evaluateJavascript(js, null);
    }
}
