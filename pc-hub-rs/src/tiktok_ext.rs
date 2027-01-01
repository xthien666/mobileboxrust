use std::path::{Path, PathBuf};

// Embedded MV3 Browser Extension assets for isolated TikTok PC -> Phone audio & full-bleed stage.
// Runs ONLY inside the isolated `data/tiktok-pc-profile` Brave window (never touches the user's main Brave).

fn build_manifest_json(port: u16) -> String {
    format!(
        r#"{{
  "manifest_version": 3,
  "name": "PC Hub TikTok Isolated Phone Audio",
  "version": "2.0",
  "permissions": ["declarativeNetRequest", "tabs"],
  "host_permissions": [
    "*://*.tiktok.com/*",
    "*://*.tiktokcdn.com/*",
    "*://*.tiktokcdn-us.com/*",
    "*://*.tiktokcdn-eu.com/*",
    "*://*.tiktokcdn-asia.com/*",
    "*://*.tiktokcdn.net/*",
    "*://*.tiktokv.com/*",
    "*://*.ttwstatic.com/*",
    "*://*.byteoversea.com/*",
    "*://*.bytecdn.cn/*",
    "*://*.bytedance.com/*",
    "*://*.ibyteimg.com/*",
    "*://*.musical.ly/*",
    "*://*.akamaized.net/*",
    "http://127.0.0.1:{port}/*"
  ],
  "background": {{
    "service_worker": "bg_v20.js"
  }},
  "web_accessible_resources": [{{
    "resources": ["worklet.js"],
    "matches": ["*://*.tiktok.com/*"]
  }}],
  "declarative_net_request": {{
    "rule_resources": [{{
      "id": "cors_rules",
      "enabled": true,
      "path": "rules.json"
    }}]
  }},
  "content_scripts": [
    {{
      "matches": ["*://*.tiktok.com/*"],
      "js": ["cors_patch.js"],
      "run_at": "document_start",
      "world": "MAIN",
      "all_frames": false
    }},
    {{
      "matches": ["*://*.tiktok.com/*"],
      "js": ["content.js"],
      "run_at": "document_start",
      "all_frames": false
    }}
  ]
}}"#,
        port = port
    )
}

// Dedicated Real-Time AudioWorkletProcessor (runs OFF the TikTok React main thread -> ZERO GC/scroll crackle!)
const EXT_WORKLET_JS: &str = r#"class PcHubPcmProcessor extends AudioWorkletProcessor {
  constructor() {
    super();
    this.chunkFrames = 1024; // 21.33ms @ 48kHz
    this.buf = new Int16Array(this.chunkFrames * 2);
    this.off = 0;
    this.peak = 0;
  }
  process(inputs, outputs) {
    // Keep outputs strictly silent (0.0) so PC speakers / CS2 headset NEVER hear TikTok!
    if (outputs && outputs[0]) {
      for (let ch = 0; ch < outputs[0].length; ch++) {
        outputs[0][ch].fill(0);
      }
    }
    const inp = inputs && inputs[0];
    if (!inp || !inp.length) return true;
    const inL = inp[0];
    const inR = inp.length > 1 ? inp[1] : inL;
    const n = inL.length;
    for (let i = 0; i < n; i++) {
      let l = inL[i];
      let r = inR[i];
      if (l > 1) l = 1; else if (l < -1) l = -1;
      if (r > 1) r = 1; else if (r < -1) r = -1;
      const il = (l * 32767) | 0;
      const ir = (r * 32767) | 0;
      const al = il < 0 ? -il : il;
      const ar = ir < 0 ? -ir : ir;
      if (al > this.peak) this.peak = al;
      if (ar > this.peak) this.peak = ar;
      this.buf[this.off++] = il;
      this.buf[this.off++] = ir;
      if (this.off >= this.buf.length) {
        const out = this.buf;
        const pk = this.peak;
        this.buf = new Int16Array(this.chunkFrames * 2);
        this.off = 0;
        this.peak = 0;
        this.port.postMessage({ pcm: out.buffer, pk }, [out.buffer]);
      }
    }
    return true;
  }
}
registerProcessor("pchub-pcm-proc", PcHubPcmProcessor);
"#;

const EXT_CORS_PATCH_JS: &str = r#"(function () {
  "use strict";
  if (window.__pchubCorsPatched) return;
  window.__pchubCorsPatched = true;

  function ensureCo(el) {
    if (!el) return;
    try {
      if (!el.getAttribute || !el.getAttribute("crossorigin")) {
        el.setAttribute("crossorigin", "use-credentials");
      }
    } catch (_) {}
  }

  function isMediaTag(tag) {
    if (typeof tag !== "string") return false;
    var t = tag.toLowerCase();
    return t === "video" || t === "audio";
  }

  var origCreate = Document.prototype.createElement;
  Document.prototype.createElement = function (tag, opts) {
    var el = origCreate.call(this, tag, opts);
    if (isMediaTag(tag)) ensureCo(el);
    return el;
  };

  var origCreateNS = Document.prototype.createElementNS;
  Document.prototype.createElementNS = function (ns, tag, opts) {
    var el = origCreateNS.call(this, ns, tag, opts);
    if (isMediaTag(tag)) ensureCo(el);
    return el;
  };

  // Prevent TikTok/xgplayer from wiping crossOrigin on recycled <video> elements!
  var origRemoveAttr = Element.prototype.removeAttribute;
  Element.prototype.removeAttribute = function (name) {
    if (typeof name === "string" && name.toLowerCase() === "crossorigin"
        && (this instanceof HTMLMediaElement)) {
      return;
    }
    return origRemoveAttr.call(this, name);
  };

  var origSetAttr = Element.prototype.setAttribute;
  Element.prototype.setAttribute = function (name, val) {
    if (typeof name === "string") {
      var low = name.toLowerCase();
      if (low === "crossorigin" && (this instanceof HTMLMediaElement)) {
        if (!val) val = "use-credentials";
      } else if (low === "src" && (this instanceof HTMLMediaElement)) {
        if (typeof val === "string" && val.indexOf("http") === 0) ensureCo(this);
      }
    }
    return origSetAttr.call(this, name, val);
  };

  var srcDesc = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, "src");
  if (srcDesc && srcDesc.set && srcDesc.get) {
    Object.defineProperty(HTMLMediaElement.prototype, "src", {
      configurable: true,
      get: function () { return srcDesc.get.call(this); },
      set: function (val) {
        if (typeof val === "string" && val.indexOf("http") === 0) ensureCo(this);
        return srcDesc.set.call(this, val);
      }
    });
  }

  var coDesc = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, "crossOrigin");
  if (coDesc && coDesc.set && coDesc.get) {
    Object.defineProperty(HTMLMediaElement.prototype, "crossOrigin", {
      configurable: true,
      get: function () { return coDesc.get.call(this); },
      set: function (val) {
        if (!val) val = "use-credentials";
        return coDesc.set.call(this, val);
      }
    });
  }

  // Attach detached new Audio() / <video> elements into a hidden DOM host on play() so content.js hooks slideshows too!
  var origPlay = HTMLMediaElement.prototype.play;
  HTMLMediaElement.prototype.play = function () {
    try {
      if (!this.isConnected && document.documentElement) {
        var host = document.getElementById("__pchub_media_host");
        if (!host) {
          host = origCreate.call(document, "div");
          host.id = "__pchub_media_host";
          host.style.display = "none";
          document.documentElement.appendChild(host);
        }
        ensureCo(this);
        host.appendChild(this);
      }
    } catch (_) {}
    return origPlay.apply(this, arguments);
  };
})();
"#;

const EXT_RULES_JSON: &str = r#"[
  {
    "id": 1,
    "priority": 1,
    "action": {
      "type": "modifyHeaders",
      "responseHeaders": [
        { "header": "Access-Control-Allow-Origin", "operation": "set", "value": "https://www.tiktok.com" },
        { "header": "Access-Control-Allow-Credentials", "operation": "set", "value": "true" }
      ]
    },
    "condition": {
      "initiatorDomains": ["tiktok.com"],
      "resourceTypes": ["media"]
    }
  }
]"#;

fn build_bg_js(port: u16, ws_token: &str) -> String {
    format!(
        r#"const WS_URL = "ws://127.0.0.1:{port}/api/tiktok/audio_in?token={ws_token}";
let ws = null;
let connecting = false;
let lastInfo = "sw20_started";
let activePort = null;
let bgCmds = 0;

function dedupTabs(keepTabId) {{
  try {{
    chrome.tabs.query({{ url: "*://*.tiktok.com/*" }}, (tabs) => {{
      if (!tabs || tabs.length <= 1) return;
      for (const t of tabs) {{
        if (keepTabId && t.id === keepTabId) continue;
        if (!keepTabId && t.id === tabs[0].id) continue;
        try {{ chrome.tabs.remove(t.id); }} catch (_) {{}}
      }}
    }});
  }} catch (_) {{}}
}}

function connectWs() {{
  if (connecting) return;
  if (ws && (ws.readyState === WebSocket.OPEN || ws.readyState === WebSocket.CONNECTING)) return;
  connecting = true;
  try {{
    ws = new WebSocket(WS_URL);
    ws.binaryType = "arraybuffer";
    ws.onopen = () => {{
      connecting = false;
      try {{ ws.send(lastInfo); }} catch (_) {{}}
    }};
    ws.onmessage = (ev) => {{
      if (typeof ev.data === "string" && activePort) {{
        try {{
          const cmd = JSON.parse(ev.data);
          bgCmds++;
          activePort.postMessage({{ cmd }});
        }} catch (_) {{}}
      }}
    }};
    ws.onclose = () => {{
      connecting = false;
      ws = null;
      setTimeout(connectWs, 1000);
    }};
    ws.onerror = () => {{
      connecting = false;
      try {{ if (ws) ws.close(); }} catch (_) {{}}
    }};
  }} catch (_) {{
    connecting = false;
    setTimeout(connectWs, 1200);
  }}
}}

function b64ToBytes(b64) {{
  const bin = atob(b64);
  const len = bin.length;
  const u8 = new Uint8Array(len);
  for (let i = 0; i < len; i++) u8[i] = bin.charCodeAt(i);
  return u8;
}}

chrome.runtime.onConnect.addListener((port) => {{
  if (port.name !== "pchub-pcm") return;
  // Strictly allow ONLY ONE active TikTok tab/port -> ZERO 2-tab audio interleaving crackle!
  if (activePort && activePort !== port) {{
    try {{ activePort.disconnect(); }} catch (_) {{}}
  }}
  activePort = port;
  const tabId = port.sender && port.sender.tab ? port.sender.tab.id : null;
  dedupTabs(tabId);
  connectWs();

  port.onDisconnect.addListener(() => {{
    if (activePort === port) activePort = null;
  }});

  port.onMessage.addListener((msg) => {{
    if (port !== activePort) return;
    if (!ws || ws.readyState !== WebSocket.OPEN) {{
      connectWs();
      return;
    }}
    if (msg && msg.pcm) {{
      if (ws.bufferedAmount > 49152) return;
      try {{
        const u8 = b64ToBytes(msg.pcm);
        ws.send(u8.buffer);
      }} catch (_) {{}}
    }} else if (msg && msg.fallback) {{
      try {{ ws.send("__FALLBACK__:" + msg.fallback); }} catch (_) {{}}
    }} else if (msg && msg.info) {{
      lastInfo = "bg=20/" + bgCmds + " " + msg.info;
      try {{ ws.send(lastInfo); }} catch (_) {{}}
    }}
  }});
}});

connectWs();
"#,
        port = port,
        ws_token = ws_token
    )
}

const EXT_CONTENT_JS: &str = r##"(function () {
  "use strict";
  if (window.__pchubAudioBridge) return;
  window.__pchubAudioBridge = true;

  var ctx = null;
  var sinkNode = null;
  var zeroGain = null;
  var engineName = "none";
  var workletLoading = false;
  var mediaSources = [];
  var port = null;
  var hooked = new WeakSet();
  var hookedCount = 0;
  var lastPeak = 0;
  var packetsSent = 0;
  var lastSendMs = 0;
  var keepAliveB64 = null;
  var anyPlaying = false;
  var silentRun = 0;
  var lastCmd = "none";
  var sidebarHideRuns = 0;
  var cleanUiEnabled = false;

  // Inject clean full-bleed dark mode CSS: hides TikTok's bright white left sidebar & bottom gaps,
  // plus supports instant toggleable Clean Mode (hides captions/author/Follow/seekbar/right heart rail via opacity:0
  // so 100% of video is unobstructed while keeping remote Like/Play buttons clickable!).
  function injectCleanStageCss() {
    try {
      if (document.getElementById("__pchub_clean_css")) return;
      var root = document.head || document.documentElement;
      if (!root) return;
      var st = document.createElement("style");
      st.id = "__pchub_clean_css";
      st.textContent = [
        "html, body, #app, main, [class*='DivBodyContainer'], [class*='DivLayoutContainer'], [class*='MainContent'] {",
        "  background: #000000 !important; background-color: #000000 !important;",
        "  margin: 0 !important; padding: 0 !important; overflow-x: hidden !important;",
        "}",
        "[data-e2e='nav-sidebar'], [class*='SideNav'], [class*='DivSideNav'], [class*='SideNavContainer'],",
        "[class*='DivLeftSidebar'], [class*='LeftSidebar'], [class*='NavBar'], [class*='BottomBanner'],",
        "[class*='DivPromotion'], [class*='FixedBottom'] {",
        "  display: none !important; width: 0 !important; min-width: 0 !important; max-width: 0 !important;",
        "}",
        "[id='main-content-homepage_hot'], [id='column-list-container'], [class*='DivMainContainer'], [class*='ColumnList'] {",
        "  width: 100vw !important; max-width: 100vw !important; margin-left: 0 !important; padding-left: 0 !important; padding-right: 0 !important;",
        "  background: #000000 !important;",
        "}",
        "article, [data-e2e='recommend-list-item-container'], [id^='column-item-video-container-'] {",
        "  max-width: 100vw !important; margin: 0 auto !important; padding: 0 !important; background: #000000 !important;",
        "}",
        "html.__pchub_clean_ui [data-pchub-ui='1']:not(:has(video)):not(:has(canvas)),",
        "html.__pchub_clean_ui [data-e2e='video-desc']:not(:has(video)), html.__pchub_clean_ui [data-e2e='browse-video-desc']:not(:has(video)),",
        "html.__pchub_clean_ui [data-e2e='video-music']:not(:has(video)), html.__pchub_clean_ui [data-e2e='browse-music']:not(:has(video)),",
        "html.__pchub_clean_ui [data-e2e='follow-button'], html.__pchub_clean_ui [data-e2e='feed-follow'],",
        "html.__pchub_clean_ui [data-e2e='like-icon'], html.__pchub_clean_ui [data-e2e='comment-icon'],",
        "html.__pchub_clean_ui [data-e2e='share-icon'], html.__pchub_clean_ui [data-e2e='undefined-icon'],",
        "html.__pchub_clean_ui [data-e2e='collect-icon'], html.__pchub_clean_ui [data-e2e='arrow-left'],",
        "html.__pchub_clean_ui [data-e2e='arrow-right'], html.__pchub_clean_ui [data-e2e='video-author-uniqueid'] {",
        "  opacity: 0 !important; pointer-events: none !important; transition: opacity 0.12s ease !important;",
        "}",
        "html.__pchub_clean_ui video, html.__pchub_clean_ui canvas {",
        "  opacity: 1 !important; visibility: visible !important;",
        "}",
        "::-webkit-scrollbar { width: 0 !important; height: 0 !important; display: none !important; }"
      ].join("\n");
      root.appendChild(st);
    } catch (_) {}
  }

  function containsMainMedia(el) {
    try {
      if (!el) return false;
      var tag = el.tagName;
      if (tag === "VIDEO" || tag === "CANVAS") return true;
      if (el.querySelector && (el.querySelector("video") || el.querySelector("canvas"))) return true;
      if (tag === "IMG") {
        var r0 = el.getBoundingClientRect();
        if (r0.width >= 100 || r0.height >= 100 || (el.naturalWidth || 0) >= 160) return true;
      }
      var imgs = el.querySelectorAll ? el.querySelectorAll("img") : [];
      for (var i = 0; i < imgs.length; i++) {
        var im = imgs[i];
        var r = im.getBoundingClientRect();
        if (r.width >= 100 || r.height >= 100 || (im.naturalWidth || 0) >= 160) return true;
      }
    } catch (_) {}
    return false;
  }

  function clearAllCleanUiTags() {
    try {
      var prev = document.querySelectorAll("[data-pchub-ui='1']");
      for (var i = 0; i < prev.length; i++) prev[i].removeAttribute("data-pchub-ui");
    } catch (_) {}
  }

  // Zero-black-screen overlay tagger: NEVER tags broad card/video wrappers!
  // 1) Self-heals first: strips data-pchub-ui from any element that now contains <video>/<canvas>/photo <img>.
  // 2) Only tags compact right-edge action columns (width <= 125px) and compact bottom caption/control bars (height <= 36% vh).
  function tagCleanUiOverlays() {
    try {
      // 1. Self-heal: immediately un-tag anything that holds video/canvas/large photo!
      var existing = document.querySelectorAll("[data-pchub-ui='1']");
      for (var e = 0; e < existing.length; e++) {
        if (containsMainMedia(existing[e])) {
          existing[e].removeAttribute("data-pchub-ui");
        }
      }

      var vw = window.innerWidth || 460;
      var vh = window.innerHeight || 682;

      // 2. Right-edge action buttons & floating ^/v arrows (narrow column on right edge only!)
      var rightEls = document.querySelectorAll("button, section, [role='button'], [data-e2e='like-icon'], [data-e2e='undefined-icon'], [data-e2e='collect-icon']");
      for (var rIdx = 0; rIdx < rightEls.length; rIdx++) {
        var re = rightEls[rIdx];
        if (containsMainMedia(re)) continue;
        var rr = re.getBoundingClientRect();
        if (rr.width <= 0 || rr.height <= 0) continue;
        if (rr.left >= vw * 0.72 && rr.width <= 125 && rr.height <= vh * 0.70) {
          re.setAttribute("data-pchub-ui", "1");
          var rp = re.parentElement;
          for (var rup = 0; rup < 3 && rp && rp !== document.body; rup++) {
            if (containsMainMedia(rp)) break;
            var rpr = rp.getBoundingClientRect();
            if (rpr.left >= vw * 0.68 && rpr.width <= 135 && rpr.height <= vh * 0.75) {
              rp.setAttribute("data-pchub-ui", "1");
            } else {
              break;
            }
            rp = rp.parentElement;
          }
        }
      }

      // 3. Bottom-36% overlay controls & captions (strictly height <= 36% vh -> can NEVER cover video/photo!)
      var botAnchors = document.querySelectorAll(
        "a[href*='/@'], a[href*='/music/'], a[href*='/tag/'], " +
        "button, [role='button'], [role='switch'], [role='slider'], input"
      );
      for (var bIdx = 0; bIdx < botAnchors.length; bIdx++) {
        var be = botAnchors[bIdx];
        if (containsMainMedia(be)) continue;
        var br = be.getBoundingClientRect();
        if (br.width <= 0 || br.height <= 0) continue;
        if (br.top >= vh * 0.60 && br.bottom <= vh + 24 && br.height <= vh * 0.34) {
          be.setAttribute("data-pchub-ui", "1");
          var bp = be.parentElement;
          for (var bup = 0; bup < 4 && bp && bp !== document.body; bup++) {
            if (containsMainMedia(bp)) break;
            var bpr = bp.getBoundingClientRect();
            if (bpr.top >= vh * 0.58 && bpr.height <= vh * 0.38) {
              bp.setAttribute("data-pchub-ui", "1");
            } else {
              break;
            }
            bp = bp.parentElement;
          }
        }
      }
    } catch (_) {}
  }

  // Dynamically hide any narrow left icon sidebar at startup (capped runs -> zero ongoing layout reflow!)
  function hideWhiteLeftSidebar() {
    if (sidebarHideRuns >= 6) return;
    sidebarHideRuns++;
    try {
      var vw = window.innerWidth || 460;
      var vh = window.innerHeight || 640;
      var leftEl = document.elementFromPoint(18, Math.round(vh * 0.45));
      while (leftEl && leftEl !== document.body && leftEl !== document.documentElement) {
        var r = leftEl.getBoundingClientRect();
        if (r.left <= 6 && r.width >= 40 && r.width <= 115 && r.height >= vh * 0.6) {
          leftEl.style.setProperty("display", "none", "important");
          leftEl.style.setProperty("width", "0px", "important");
          break;
        }
        leftEl = leftEl.parentElement;
      }
      var midEl = document.elementFromPoint(Math.round(vw * 0.6), Math.round(vh * 0.5));
      while (midEl && midEl !== document.body && midEl !== document.documentElement) {
        var mr = midEl.getBoundingClientRect();
        if (mr.left >= 40 && mr.left <= 120 && mr.height >= vh * 0.6) {
          midEl.style.setProperty("margin-left", "0px", "important");
          midEl.style.setProperty("padding-left", "0px", "important");
          midEl.style.setProperty("left", "0px", "important");
          midEl.style.setProperty("width", "100vw", "important");
          midEl.style.setProperty("max-width", "100vw", "important");
        }
        midEl = midEl.parentElement;
      }
    } catch (_) {}
  }

  function getActiveMedia() {
    var vids = document.querySelectorAll("video");
    var best = null;
    var bestScore = -1e9;
    var midY = (window.innerHeight || 760) * 0.5;
    for (var i = 0; i < vids.length; i++) {
      var v = vids[i];
      var r = v.getBoundingClientRect();
      if (r.width < 60 || r.height < 60) continue;
      if (r.bottom < 0 || r.top > (window.innerHeight || 900)) continue;
      var cy = (r.top + r.bottom) * 0.5;
      var score = -Math.abs(cy - midY) + (v.paused ? 0 : 120);
      if (score > bestScore) { bestScore = score; best = v; }
    }
    if (best) return best;
    var auds = document.querySelectorAll("audio");
    for (var j = 0; j < auds.length; j++) {
      if (!auds[j].paused) return auds[j];
    }
    if (auds.length > 0) return auds[0];
    return vids.length > 0 ? vids[0] : null;
  }

  function findFeedItems() {
    var sels = [
      'article[data-e2e="recommend-list-item-container"]',
      '[data-e2e="recommend-list-item-container"]',
      '[id^="column-item-video-container-"]',
      'article'
    ];
    for (var s = 0; s < sels.length; s++) {
      var nodes = document.querySelectorAll(sels[s]);
      var vis = [];
      for (var i = 0; i < nodes.length; i++) {
        var r = nodes[i].getBoundingClientRect();
        if (r.width >= 150 && r.height >= 250) vis.push(nodes[i]);
      }
      if (vis.length >= 2) return vis;
    }
    return [];
  }

  function findCenterItemIndex(items) {
    if (!items.length) return -1;
    var bestIdx = 0;
    var bestDist = 1e9;
    var midY = (window.innerHeight || 760) * 0.5;
    for (var i = 0; i < items.length; i++) {
      var r = items[i].getBoundingClientRect();
      var cy = (r.top + r.bottom) * 0.5;
      var d = Math.abs(cy - midY);
      if (d < bestDist) { bestDist = d; bestIdx = i; }
    }
    return bestIdx;
  }

  function findMainFeedScroller() {
    var cx = (window.innerWidth || 430) * 0.5;
    var cy = (window.innerHeight || 760) * 0.5;
    var el = document.elementFromPoint(cx, cy);
    while (el && el !== document.body && el !== document.documentElement) {
      try {
        var st = getComputedStyle(el);
        if ((st.overflowY === "auto" || st.overflowY === "scroll")
            && el.scrollHeight > el.clientHeight + 80
            && el.clientHeight >= 250) {
          return el;
        }
      } catch (_) {}
      el = el.parentElement;
    }
    var cands = document.querySelectorAll("#column-list-container, main, [class*='Feed'], [class*='Column'], [class*='List'], div");
    var best = null;
    var bestArea = 0;
    for (var i = 0; i < cands.length; i++) {
      var c = cands[i];
      if (c.scrollHeight <= c.clientHeight + 80 || c.clientHeight < 250) continue;
      try {
        var cs = getComputedStyle(c);
        if (cs.overflowY !== "auto" && cs.overflowY !== "scroll") continue;
        var r = c.getBoundingClientRect();
        if (r.width < 180 || r.height < 250) continue;
        var area = r.width * r.height;
        if (area > bestArea) { bestArea = area; best = c; }
      } catch (_) {}
    }
    return best || document.scrollingElement || document.documentElement;
  }

  function findClosestVisible(selector, root) {
    var els = (root || document).querySelectorAll(selector);
    if (!els.length) return null;
    var best = null;
    var bestDist = 1e9;
    var midY = (window.innerHeight || 760) * 0.5;
    for (var i = 0; i < els.length; i++) {
      var r = els[i].getBoundingClientRect();
      if (r.width < 8 || r.height < 8) continue;
      if (r.bottom < 0 || r.top > (window.innerHeight || 900)) continue;
      var cy = (r.top + r.bottom) * 0.5;
      var dist = Math.abs(cy - midY);
      if (dist < bestDist) { bestDist = dist; best = els[i]; }
    }
    return best;
  }

  function handleRemoteCmd(cmd) {
    if (!cmd || !cmd.action) return;
    var act = cmd.action;
    lastCmd = act;
    if (act === "next" || act === "prev") {
      var isNext = (act === "next");
      var key = isNext ? "ArrowDown" : "ArrowUp";
      var kc = isNext ? 40 : 38;
      try {
        var sel = isNext
          ? 'button[data-e2e="arrow-right"], button[aria-label*="Go to next" i], button[aria-label*="next video" i]'
          : 'button[data-e2e="arrow-left"], button[aria-label*="Go to previous" i], button[aria-label*="previous video" i]';
        var btn = findClosestVisible(sel);
        if (btn && !btn.disabled) {
          btn.click();
          lastCmd = act + ":btn";
          return;
        }
      } catch (_) {}

      var sc = findMainFeedScroller();
      var beforeTop = sc ? sc.scrollTop : 0;
      var beforeMedia = getActiveMedia();
      var beforeSrc = beforeMedia ? (beforeMedia.currentSrc || "") : "";
      var items = findFeedItems();
      var idx = findCenterItemIndex(items);
      var targetIdx = idx >= 0 ? (idx + (isNext ? 1 : -1)) : -1;
      if (targetIdx >= 0 && targetIdx < items.length) {
        try {
          items[targetIdx].scrollIntoView({ behavior: "smooth", block: "center" });
          lastCmd = act + ":art(" + idx + "->" + targetIdx + ")";
        } catch (_) {}
      } else if (sc && sc.scrollHeight > sc.clientHeight + 80) {
        var stepH = sc.clientHeight > 200 ? sc.clientHeight : (window.innerHeight || 768);
        try { sc.scrollBy({ top: isNext ? stepH : -stepH, behavior: "smooth" }); } catch (_) {
          try { sc.scrollTop += (isNext ? stepH : -stepH); } catch (__) {}
        }
        lastCmd = act + ":sc";
      }

      setTimeout(function () {
        var afterTop = sc ? sc.scrollTop : 0;
        var afterMedia = getActiveMedia();
        var afterSrc = afterMedia ? (afterMedia.currentSrc || "") : "";
        if (Math.abs(afterTop - beforeTop) < 30 && afterSrc === beforeSrc) {
          lastCmd = act + ":key+win32";
          var kev = { key: key, code: key, keyCode: kc, which: kc, bubbles: true, cancelable: true };
          try { if (document.activeElement) document.activeElement.dispatchEvent(new KeyboardEvent("keydown", kev)); } catch (_) {}
          try { document.dispatchEvent(new KeyboardEvent("keydown", kev)); } catch (_) {}
          try { window.dispatchEvent(new KeyboardEvent("keydown", kev)); } catch (_) {}
          var cx = (window.innerWidth || 430) * 0.5;
          var cy = (window.innerHeight || 760) * 0.5;
          var midEl = document.elementFromPoint(cx, cy) || sc || window;
          try { midEl.dispatchEvent(new WheelEvent("wheel", { deltaY: isNext ? 600 : -600, clientX: cx, clientY: cy, bubbles: true, cancelable: true })); } catch (_) {}
          try { window.dispatchEvent(new WheelEvent("wheel", { deltaY: isNext ? 600 : -600, bubbles: true, cancelable: true })); } catch (_) {}
          setTimeout(function () {
            var t2 = sc ? sc.scrollTop : 0;
            var m2 = getActiveMedia();
            var s2 = m2 ? (m2.currentSrc || "") : "";
            if (Math.abs(t2 - beforeTop) < 30 && s2 === beforeSrc) {
              var p = ensurePort();
              if (p) { try { p.postMessage({ fallback: act }); } catch (_) {} }
            }
          }, 140);
        }
      }, 150);
      return;
    }

    if (act === "play_pause") {
      var m = getActiveMedia();
      var wasPaused = m ? m.paused : false;
      var items2 = findFeedItems();
      var idx2 = findCenterItemIndex(items2);
      var card = idx2 >= 0 ? items2[idx2] : document;
      try {
        var pBtn = findClosestVisible('[data-e2e="video-play"], [data-e2e="play-icon"], button[aria-label*="Pause" i], button[aria-label*="Play" i], button[aria-label*="Tạm dừng" i], button[aria-label*="Phát" i]', card);
        if (pBtn) {
          var clickP = (pBtn.closest && pBtn.closest("button")) || pBtn;
          clickP.click();
          lastCmd = "pp:btn";
        }
      } catch (_) {}
      setTimeout(function () {
        var m2 = getActiveMedia() || m;
        if (!m2) return;
        if (m2.paused === wasPaused) {
          if (wasPaused) {
            m2.__pchubUserPaused = false;
            m2.play().catch(function () {});
            anyPlaying = true;
            lastCmd = "pp:play";
          } else {
            m2.__pchubUserPaused = true;
            m2.pause();
            anyPlaying = false;
            lastCmd = "pp:pause";
          }
        } else {
          m2.__pchubUserPaused = m2.paused;
          anyPlaying = !m2.paused;
        }
      }, 70);
      return;
    }

    if (act === "like") {
      var items3 = findFeedItems();
      var idx3 = findCenterItemIndex(items3);
      var card3 = idx3 >= 0 ? items3[idx3] : document;
      try {
        var likeEl = findClosestVisible('[data-e2e="like-icon"], [data-e2e="browse-like-icon"], [data-e2e="feed-like-icon"], button[aria-label*="Like" i], button[aria-label*="Thích" i]', card3)
          || findClosestVisible('[data-e2e="like-icon"], [data-e2e="browse-like-icon"], button[aria-label*="Like" i], button[aria-label*="Thích" i]');
        if (likeEl) {
          var clickTarget = (likeEl.closest && likeEl.closest("button")) || likeEl;
          clickTarget.click();
          lastCmd = "like:btn";
          return;
        }
      } catch (_) {}
      lastCmd = "like:win32";
      try { document.dispatchEvent(new KeyboardEvent("keydown", { key: "l", code: "KeyL", keyCode: 76, which: 76, bubbles: true })); } catch (_) {}
      var pl = ensurePort();
      if (pl) { try { pl.postMessage({ fallback: "like" }); } catch (_) {} }
      return;
    }

    if (act === "clean_ui") {
      cleanUiEnabled = !!cmd.enabled;
      try {
        if (document.documentElement) {
          document.documentElement.classList.toggle("__pchub_clean_ui", cleanUiEnabled);
        }
      } catch (_) {}
      if (cleanUiEnabled) tagCleanUiOverlays();
      else clearAllCleanUiTags();
      lastCmd = cleanUiEnabled ? "clean:on" : "clean:off";
      return;
    }

    if (act === "tap") {
      var w = window.innerWidth || 430;
      var h = window.innerHeight || 768;
      var x = Math.max(2, Math.min(w - 2, Math.round((cmd.nx != null ? cmd.nx : 0.5) * w)));
      var y = Math.max(2, Math.min(h - 2, Math.round((cmd.ny != null ? cmd.ny : 0.5) * h)));
      var el = document.elementFromPoint(x, y);
      if (el) {
        var interactive = el.closest && el.closest("button, a, input, [role='button']");
        var isPlayerArea = el.tagName === "VIDEO" || (el.closest && el.closest("[class*='Video'], [class*='Player'], [data-e2e='feed-video']"));
        if (interactive && !isPlayerArea) {
          try { interactive.click(); } catch (_) {}
        } else {
          handleRemoteCmd({ action: "play_pause" });
        }
      }
    }
  }

  function ensurePort() {
    if (port) return port;
    try {
      port = chrome.runtime.connect({ name: "pchub-pcm" });
      port.onMessage.addListener(function (msg) {
        if (msg && msg.cmd) handleRemoteCmd(msg.cmd);
      });
      port.onDisconnect.addListener(function () {
        port = null;
        setTimeout(ensurePort, 800);
      });
    } catch (_) {
      port = null;
    }
    return port;
  }

  function u8ToB64(u8) {
    var parts = [];
    var step = 4096;
    for (var i = 0; i < u8.length; i += step) {
      parts.push(String.fromCharCode.apply(null, u8.subarray(i, Math.min(i + step, u8.length))));
    }
    return btoa(parts.join(""));
  }

  function emitPcmChunk(arrayBuf, pk) {
    var p = ensurePort();
    if (!p) return;
    lastPeak = pk;
    var now = Date.now();
    if (pk > 2) {
      silentRun = 0;
    } else {
      silentRun++;
    }
    if (anyPlaying || pk > 2 || silentRun <= 8) {
      packetsSent++;
      lastSendMs = now;
      try {
        p.postMessage({ pcm: u8ToB64(new Uint8Array(arrayBuf)) });
      } catch (_) {
        port = null;
      }
    } else if (now - lastSendMs >= 2500) {
      lastSendMs = now;
      if (!keepAliveB64) keepAliveB64 = u8ToB64(new Uint8Array(1024));
      try { p.postMessage({ pcm: keepAliveB64 }); } catch (_) { port = null; }
    }
  }

  function ensureAudioGraph() {
    if (ctx) {
      if (ctx.state === "suspended") {
        ctx.resume().catch(function () {});
      }
      return;
    }
    try {
      var AC = window.AudioContext || window.webkitAudioContext;
      ctx = new AC({ sampleRate: 48000, latencyHint: "playback" });
      zeroGain = ctx.createGain();
      zeroGain.gain.value = 0.0;
      zeroGain.connect(ctx.destination);

      var sp = ctx.createScriptProcessor(2048, 2, 2);
      sp.connect(zeroGain);
      sp.onaudioprocess = function (ev) {
        if (engineName === "worklet") return;
        var inL = ev.inputBuffer.getChannelData(0);
        var inR = ev.inputBuffer.numberOfChannels > 1 ? ev.inputBuffer.getChannelData(1) : inL;
        var len = inL.length;
        var buf = new Int16Array(len * 2);
        var pk = 0;
        for (var i = 0; i < len; i++) {
          var l = inL[i];
          var r = inR[i];
          if (l > 1) l = 1; else if (l < -1) l = -1;
          if (r > 1) r = 1; else if (r < -1) r = -1;
          var il = (l * 32767) | 0;
          var ir = (r * 32767) | 0;
          var al = il < 0 ? -il : il;
          var ar = ir < 0 ? -ir : ir;
          if (al > pk) pk = al;
          if (ar > pk) pk = ar;
          buf[i * 2] = il;
          buf[i * 2 + 1] = ir;
        }
        emitPcmChunk(buf.buffer, pk);
      };
      sinkNode = sp;
      engineName = "script";

      if (ctx.audioWorklet && !workletLoading && chrome && chrome.runtime && chrome.runtime.getURL) {
        workletLoading = true;
        ctx.audioWorklet.addModule(chrome.runtime.getURL("worklet.js")).then(function () {
          try {
            var wn = new AudioWorkletNode(ctx, "pchub-pcm-proc", {
              numberOfInputs: 1,
              numberOfOutputs: 1,
              outputChannelCount: [2]
            });
            wn.port.onmessage = function (ev) {
              if (ev.data && ev.data.pcm) {
                emitPcmChunk(ev.data.pcm, ev.data.pk || 0);
              }
            };
            wn.connect(zeroGain);
            for (var k = 0; k < mediaSources.length; k++) {
              try { mediaSources[k].disconnect(sp); } catch (_) {}
              try { mediaSources[k].connect(wn); } catch (_) {}
            }
            try { sp.disconnect(); } catch (_) {}
            sinkNode = wn;
            engineName = "worklet";
          } catch (_) {}
        }).catch(function () {});
      }
    } catch (_) {}
  }

  function keepPlayingUnmuted(v) {
    if (!v || v.paused) return;
    try {
      if (v.muted) v.muted = false;
      if (v.volume < 0.05) v.volume = 0.85;
    } catch (_) {}
  }

  function hookVideo(v) {
    if (!v) return;
    if (!hooked.has(v)) {
      hooked.add(v);
      hookedCount++;

      var attach = function () {
        ensureAudioGraph();
        if (ctx && sinkNode && !v.__pchubNode) {
          try {
            var src = ctx.createMediaElementSource(v);
            src.connect(sinkNode);
            v.__pchubNode = src;
            mediaSources.push(src);
          } catch (_) {}
        }
        keepPlayingUnmuted(v);
      };

      attach();
      v.addEventListener("play", attach);
      v.addEventListener("playing", attach);
      v.addEventListener("canplay", attach);
      v.addEventListener("loadeddata", attach);
      v.addEventListener("volumechange", function () { keepPlayingUnmuted(v); });
    } else {
      keepPlayingUnmuted(v);
    }
  }

  function reportStatus() {
    var p = ensurePort();
    if (!p) return;
    var vids = document.querySelectorAll("video, audio");
    var active = null;
    for (var i = 0; i < vids.length; i++) {
      if (!vids[i].paused) { active = vids[i]; break; }
    }
    var v = active || (vids.length > 0 ? vids[0] : null);
    var vState = v
      ? ("v=" + vids.length + " tag=" + v.tagName + " paused=" + v.paused + " muted=" + v.muted + " vol=" + v.volume.toFixed(2) + " co=" + (v.crossOrigin || "null") + " cmd=" + lastCmd + " src=" + (v.currentSrc || "").slice(0, 32))
      : ("v=0 cmd=" + lastCmd);
    var info = "eng=" + engineName + " hooked=" + hookedCount + " ctx=" + (ctx ? ctx.state : "none") + " pk=" + lastPeak + " sent=" + packetsSent + " " + vState;
    try { p.postMessage({ info: info }); } catch (_) { port = null; }
  }

  var tickCount = 0;
  function scan() {
    injectCleanStageCss();
    if (tickCount % 4 === 0) hideWhiteLeftSidebar();
    if (cleanUiEnabled && tickCount % 2 === 0) {
      try {
        if (document.documentElement && !document.documentElement.classList.contains("__pchub_clean_ui")) {
          document.documentElement.classList.add("__pchub_clean_ui");
        }
      } catch (_) {}
      tagCleanUiOverlays();
    }
    var vids = document.querySelectorAll("video, audio");
    var playing = false;
    for (var i = 0; i < vids.length; i++) {
      hookVideo(vids[i]);
      if (!vids[i].paused && !vids[i].ended && vids[i].readyState >= 2) playing = true;
    }
    anyPlaying = playing;
    if (ctx && ctx.state === "suspended") ctx.resume().catch(function () {});
    tickCount++;
    if (tickCount % 4 === 0) reportStatus();
  }

  ensurePort();
  var mo = new MutationObserver(function () {
    var vids = document.querySelectorAll("video, audio");
    for (var i = 0; i < vids.length; i++) hookVideo(vids[i]);
  });
  var startObs = function () {
    scan();
    reportStatus();
    if (document.documentElement) {
      mo.observe(document.documentElement, { childList: true, subtree: true });
    }
  };
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", startObs);
  } else {
    startObs();
  }
  setInterval(scan, 250);
  document.addEventListener("click", ensureAudioGraph, true);
  document.addEventListener("keydown", ensureAudioGraph, true);
})();
"##;

/// Writes the isolated MV3 TikTok audio/control extension with the current port and per-boot WS token.
pub fn ensure_audio_extension(data_dir: &Path, port: u16, ws_token: &str) -> PathBuf {
    let ext_dir = data_dir.join("tiktok-audio-ext");
    let _ = std::fs::create_dir_all(&ext_dir);
    for legacy in ["bg.js", "bg_v18.js", "bg_v19.js"] {
        let _ = std::fs::remove_file(ext_dir.join(legacy));
    }
    let _ = std::fs::write(ext_dir.join("manifest.json"), build_manifest_json(port));
    let _ = std::fs::write(ext_dir.join("rules.json"), EXT_RULES_JSON);
    let _ = std::fs::write(ext_dir.join("cors_patch.js"), EXT_CORS_PATCH_JS);
    let _ = std::fs::write(ext_dir.join("worklet.js"), EXT_WORKLET_JS);
    let _ = std::fs::write(ext_dir.join("bg_v20.js"), build_bg_js(port, ws_token));
    let _ = std::fs::write(ext_dir.join("content.js"), EXT_CONTENT_JS);
    ext_dir
}
