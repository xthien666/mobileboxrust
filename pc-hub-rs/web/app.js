(function () {
  "use strict";

  var isPaneMode = location.search.indexOf("layout=pane") !== -1;
  var isAndroid = (isPaneMode || /Android/i.test(navigator.userAgent || "")) && location.search.indexOf("mode=pc") === -1;
  if (isAndroid) {
    document.body.classList.add("is-phone-client");
  }
  if (isPaneMode) {
    document.body.classList.add("is-pane-mode");
  }

  var state = {
    historyCpu: [],
    historyRam: [],
    historyGpu: [],
    audioSig: "",
    draggingVol: false,
    volThrottle: null,
    draggingPhoneVol: false,
    phoneVolThrottle: null,
    draggingBright: false,
    brightThrottle: null,
    lanPin: localStorage.getItem("pc_hub_pin") || "",
    wakeLock: null,
    toastTimer: null,
    liveActive: false,
    liveLoopId: 0,
    dragStart: null,
    phoneConnected: false,
    sparkTick: 0,
    sparkW: 0,
    sparkH: 0,
    eventSource: null,
    pollTimer: null,
    lastVals: {}
  };

  function setTextCached(id, val) {
    var s = String(val);
    if (state.lastVals[id] === s) return;
    state.lastVals[id] = s;
    var node = el(id);
    if (node) node.textContent = s;
  }

  function el(id) { return document.getElementById(id); }

  function escapeHtml(s) {
    return String(s || "")
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;")
      .replace(/'/g, "&#39;");
  }

  function showToast(msg) {
    var box = el("toastFloat");
    if (!box) return;
    box.textContent = msg;
    box.classList.remove("hidden");
    clearTimeout(state.toastTimer);
    state.toastTimer = setTimeout(function () { box.classList.add("hidden"); }, 2200);
  }

  function apiHeaders() {
    var h = { "Content-Type": "application/json" };
    if (state.lanPin) h["X-Hub-Pin"] = state.lanPin;
    return h;
  }

  function isLoopbackHost() {
    var h = location.hostname || "";
    return h === "127.0.0.1" || h === "localhost" || h === "::1";
  }

  function withPinQuery(url) {
    if (!state.lanPin || isLoopbackHost()) return url;
    return url + (url.indexOf("?") === -1 ? "?" : "&") + "pin=" + encodeURIComponent(state.lanPin);
  }

  function apiFetch(url, opts) {
    opts = opts || {};
    opts.headers = apiHeaders();
    return fetch(url, opts).then(function (r) {
      if (r.status === 401) {
        var pin = prompt("Nhập mã PIN bảo vệ PC Hub:");
        if (pin !== null) {
          var cand = pin.trim();
          var retryHeaders = { "Content-Type": "application/json" };
          if (cand) retryHeaders["X-Hub-Pin"] = cand;
          opts.headers = retryHeaders;
          return fetch(url, opts).then(function (r2) {
            if (!r2.ok) {
              showToast(r2.status === 429 ? "Sai PIN quá nhiều lần, chờ 30 giây!" : "Mã PIN không đúng!");
              throw new Error("HTTP " + r2.status);
            }
            state.lanPin = cand;
            localStorage.setItem("pc_hub_pin", cand);
            return r2.json();
          });
        }
        throw new Error("PIN cancelled");
      }
      if (r.status === 429) {
        showToast("Sai PIN quá nhiều lần, chờ 30 giây!");
        throw new Error("Rate limited");
      }
      if (r.status === 403) {
        showToast("Truy cập bị chặn (chỉ cho phép USB 127.0.0.1 hoặc bật LAN + PIN).");
        throw new Error("Forbidden");
      }
      if (!r.ok) {
        throw new Error("HTTP " + r.status);
      }
      return r.json();
    });
  }

  // Show PC remote controls only on PC browser
  if (!isAndroid) {
    el("pcRemoteStage").classList.remove("hidden");
    el("phoneUrlForm").classList.remove("hidden");
    el("btnToggleLive").classList.remove("hidden");
    el("btnScrcpy").classList.remove("hidden");
  }

  // Wake Lock & Fullscreen
  function requestWakeLock() {
    if (navigator.wakeLock && navigator.wakeLock.request) {
      navigator.wakeLock.request("screen").then(function (lock) { state.wakeLock = lock; }).catch(function () {});
    }
  }
  document.addEventListener("visibilitychange", function () {
    if (document.visibilityState === "visible") requestWakeLock();
  });
  requestWakeLock();

  el("btnFullscreen").addEventListener("click", function () {
    var d = document.documentElement;
    if (!document.fullscreenElement && !document.webkitFullscreenElement) {
      if (d.requestFullscreen) d.requestFullscreen();
      else if (d.webkitRequestFullscreen) d.webkitRequestFullscreen();
    } else {
      if (document.exitFullscreen) document.exitFullscreen();
      else if (document.webkitExitFullscreen) document.webkitExitFullscreen();
    }
    requestWakeLock();
  });

  // ===== TELEMETRY =====
  function setBar(id, pct) {
    var node = el(id);
    if (!node) return;
    var ratio = Math.min(1, Math.max(0, (pct || 0) / 100));
    node.style.transform = "scaleX(" + ratio.toFixed(3) + ")";
  }

  function fmtSpeed(kbps) {
    if (kbps >= 1024) return (kbps / 1024).toFixed(1) + " MB/s";
    return Math.round(kbps) + " KB/s";
  }

  function renderMetrics(m) {
    if (!m || !m.cpu) return;
    el("liveDot").classList.add("online");
    setTextCached("clockText", m.time_str || "--:--:--");
    setTextCached("dateText", (m.weekday ? m.weekday + ", " : "") + (m.date_str || ""));
    setTextCached("uptimeText", "Up " + (m.uptime || "--"));

    var cpuPct = Math.round(m.cpu.percent);
    setTextCached("cpuVal", cpuPct + "%");
    var cpuExtra = (m.sensors && m.sensors.cpu_temp_c) ? (" • " + Math.round(m.sensors.cpu_temp_c) + "°C") : "";
    setTextCached("cpuFreq", (m.cpu.freq_mhz || 0) + " MHz" + cpuExtra);
    if (state.lastVals._cpuBar !== cpuPct) { state.lastVals._cpuBar = cpuPct; setBar("cpuBar", m.cpu.percent); }

    var ramPct = Math.round(m.ram.percent);
    setTextCached("ramVal", ramPct + "%");
    setTextCached("ramDetail", m.ram.used_gb + "/" + m.ram.total_gb + " GB");
    if (state.lastVals._ramBar !== ramPct) { state.lastVals._ramBar = ramPct; setBar("ramBar", m.ram.percent); }

    var gpuPct = Math.max(0, Math.round(m.gpu.percent || 0));
    setTextCached("gpuVal", gpuPct + "%");
    var gpuExtra = (m.sensors && m.sensors.gpu_temp_c) ? (" • " + Math.round(m.sensors.gpu_temp_c) + "°C") : "";
    setTextCached("gpuVram", m.gpu.vram_used_mb + "/" + m.gpu.vram_total_mb + " MB" + gpuExtra);
    if (state.lastVals._gpuBar !== gpuPct) { state.lastVals._gpuBar = gpuPct; setBar("gpuBar", gpuPct); }

    var fpsEl = el("fpsBadge");
    if (fpsEl) {
      if (m.sensors && m.sensors.fps) {
        fpsEl.textContent = m.sensors.fps + " FPS";
        fpsEl.classList.remove("hidden");
      } else {
        fpsEl.classList.add("hidden");
      }
    }

    var npBar = el("nowPlayingBar");
    if (npBar) {
      var isPlay = !!(m.media && m.media.playing);
      if (el("iconPlay")) el("iconPlay").classList.toggle("hidden", isPlay);
      if (el("iconPause")) el("iconPause").classList.toggle("hidden", !isPlay);
      if (m.media && m.media.active && m.media.title) {
        var label = m.media.artist ? (m.media.title + " — " + m.media.artist) : m.media.title;
        el("npIcon").textContent = isPlay ? "♪" : "❚❚";
        el("npText").textContent = label;
        npBar.classList.remove("hidden");
      } else {
        npBar.classList.add("hidden");
      }
    }

    el("netDown").textContent = "↓ " + fmtSpeed(m.net.rx_kbps || 0);
    el("netUp").textContent = "↑ " + fmtSpeed(m.net.tx_kbps || 0);

    // Topbar KVM status pill (compact so it never crowds or overlaps!)
    if (m.kvm) {
      var kp = el("kvmPill");
      if (kp) {
        var tk = m.kvm.toggle_key || "F9";
        kp.classList.remove("hidden", "on", "active-phone");
        if (!m.kvm.enabled) {
          kp.textContent = tk + " OFF";
        } else if (m.kvm.desktop_ok === false || m.kvm.hook_ok === false) {
          kp.textContent = tk + " ⚠";
        } else if (m.kvm.on_phone) {
          kp.classList.add("active-phone");
          kp.textContent = isPaneMode ? "ĐT ●" : ("ĐT • " + tk + "/Esc");
        } else if (m.kvm.connected) {
          kp.classList.add("on");
          kp.textContent = tk + " ●";
        } else {
          kp.textContent = tk + " ...";
        }
      }
    }

    // Topbar TikTok Split-Screen Toggle Pill (opens native TikTok right inside Zone 3!)
    var ttPill = el("tiktokPill");
    if (ttPill && m.phone) {
      var ttOn = !!m.phone.split_tiktok;
      ttPill.classList.toggle("active", ttOn);
      ttPill.textContent = ttOn ? "TikTok ●" : "TikTok";
    }

    // Phone status & voltage pill
    var phonePill = el("phonePill");
    var pTag = el("phoneStatusTag");
    if (m.phone && m.phone.connected) {
      state.phoneConnected = true;
      var v = m.phone.voltage_v || 0;
      var cur = m.phone.current_ma || 0;
      phonePill.classList.remove("hidden", "ok", "warn", "crit");
      if (v >= 3.65) phonePill.classList.add("ok");
      else if (v >= 3.45) phonePill.classList.add("warn");
      else phonePill.classList.add("crit");
      phonePill.textContent = isPaneMode
        ? (v.toFixed(2) + "V")
        : (v.toFixed(2) + "V " + (cur >= 0 ? "+" : "") + cur + "mA");

      pTag.textContent = "SM-G5700 • " + m.phone.capacity + "%";
      pTag.className = "tag-on";

      if (!state.draggingBright && m.phone.brightness && state.lastVals._bright !== m.phone.brightness) {
        state.lastVals._bright = m.phone.brightness;
        var bVal = m.phone.brightness;
        el("phoneBrightSlider").value = String(bVal);
        setTextCached("phoneBrightVal", Math.round((bVal / 255) * 100) + "%");
        paintRange(el("phoneBrightSlider"), (bVal / 255) * 100, "#FDE047", "#38BDF8");
      }
      if (!state.draggingPhoneVol && typeof m.phone.volume === "number" && state.lastVals._pvol !== m.phone.volume) {
        state.lastVals._pvol = m.phone.volume;
        var pv = m.phone.volume;
        el("phoneVolSlider").value = String(pv);
        setTextCached("phoneVolVal", pv + "%");
        paintRange(el("phoneVolSlider"), pv, "#C084FC", "#F472B6");
      }
    } else {
      state.phoneConnected = false;
      phonePill.classList.add("hidden");
      pTag.textContent = "Offline";
      pTag.className = "tag-off";
    }

    if (m.audio && m.audio.devices) {
      renderAudio(m.audio);
    }

    state.historyCpu.push(m.cpu.percent || 0);
    state.historyRam.push(m.ram.percent || 0);
    state.historyGpu.push(gpuPct);
    if (state.historyCpu.length > 48) {
      state.historyCpu.shift();
      state.historyRam.shift();
      state.historyGpu.shift();
    }
    state.sparkTick++;
    // On SM-G5700 pane mode while TikTok plays, throttle canvas redraws to 10s so Chromium Viz NEVER drops video frames!
    var inTikTok = isPaneMode && m.phone && m.phone.split_tiktok;
    if (!inTikTok || (state.sparkTick % 5 === 0)) {
      drawSparkline();
    }
  }

  window.addEventListener("resize", function () { state.sparkW = 0; state.sparkH = 0; });

  function drawSparkline() {
    var canvas = el("sparkCanvas");
    if (!canvas || !canvas.getContext) return;
    if (!state.sparkW || !state.sparkH) {
      var rect = canvas.getBoundingClientRect();
      if (rect.width < 10 || rect.height < 10) return;
      state.sparkW = Math.floor(rect.width);
      state.sparkH = Math.floor(rect.height);
    }
    if (canvas.width !== state.sparkW || canvas.height !== state.sparkH) {
      canvas.width = state.sparkW;
      canvas.height = state.sparkH;
    }
    var ctx = canvas.getContext("2d");
    var w = canvas.width;
    var h = canvas.height;
    ctx.clearRect(0, 0, w, h);

    function plot(arr, color) {
      if (arr.length < 2) return;
      ctx.strokeStyle = color;
      ctx.lineWidth = 1.8;
      ctx.beginPath();
      for (var i = 0; i < arr.length; i++) {
        var x = (i / 47) * w;
        var y = h - (Math.min(100, Math.max(0, arr[i])) / 100) * (h - 6) - 3;
        if (i === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      }
      ctx.stroke();
    }
    plot(state.historyGpu, "#FDE047");
    plot(state.historyRam, "#34D399");
    plot(state.historyCpu, "#38BDF8");
  }

  function disconnectStream() {
    if (state.eventSource) {
      try { state.eventSource.close(); } catch (_) {}
      state.eventSource = null;
    }
    if (state.pollTimer) {
      clearInterval(state.pollTimer);
      state.pollTimer = null;
    }
  }

  function connectStream() {
    disconnectStream();
    if (window.EventSource) {
      var es = new EventSource(withPinQuery("/api/stream"));
      state.eventSource = es;
      es.onmessage = function (ev) {
        try { renderMetrics(JSON.parse(ev.data)); } catch (e) {}
      };
      es.onerror = function () { el("liveDot").classList.remove("online"); };
    } else {
      state.pollTimer = setInterval(function () {
        apiFetch("/api/metrics").then(renderMetrics).catch(function () {
          el("liveDot").classList.remove("online");
        });
      }, 2000);
    }
  }
  window.addEventListener("beforeunload", disconnectStream);
  window.addEventListener("pagehide", disconnectStream);

  // ===== TOPBAR TIKTOK IN-ZONE-3 SPLIT TOGGLE =====
  var ttBtn = el("tiktokPill");
  if (ttBtn) {
    ttBtn.addEventListener("click", function () {
      ttBtn.disabled = true;
      apiFetch("/api/phone/tiktok_split", { method: "POST" }).then(function (res) {
        ttBtn.disabled = false;
        ttBtn.classList.toggle("active", !!(res && res.active));
        ttBtn.textContent = (res && res.active) ? "TikTok ●" : "TikTok";
        if (res && res.message) showToast(res.message);
      }).catch(function () {
        ttBtn.disabled = false;
      });
    });
  }

  // ===== AUDIO SLIDER & OUTPUT SWITCHER =====
  function paintRange(input, pct, c1, c2) {
    if (!input) return;
    var p = Math.max(0, Math.min(100, pct));
    input.style.background = "linear-gradient(90deg, " + c1 + " 0%, " + c2 + " " + p + "%, #0B1026 " + p + "%, #0B1026 100%)";
  }

  function shortDeviceName(name) {
    return String(name || "Audio")
      .replace(/\s*\(AMD High Definition Audio Device\)/i, " (AMD)")
      .replace(/\s*\(Realtek\(R\) Audio\)/i, " (Realtek)")
      .replace(/\s*\(High Definition Audio Device\)/i, "");
  }

  function deviceIconSvg(name) {
    var low = String(name || "").toLowerCase();
    if (low.indexOf("head") !== -1 || low.indexOf("havit") !== -1 || low.indexOf("buds") !== -1 || low.indexOf("ear") !== -1 || low.indexOf("bluetooth") !== -1) {
      return '<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2"><path d="M3 18v-6a9 9 0 0 1 18 0v6"/><path d="M21 19a2 2 0 0 1-2 2h-1a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2h3zM3 19a2 2 0 0 0 2 2h1a2 2 0 0 0 2-2v-3a2 2 0 0 0-2-2H3z"/></svg>';
    }
    return '<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2"><rect x="4" y="2" width="16" height="20" rx="2"/><circle cx="12" cy="14" r="4"/><line x1="12" y1="6" x2="12.01" y2="6"/></svg>';
  }

  function renderAudio(aud) {
    if (!aud) return;
    var vol = typeof aud.volume === "number" ? aud.volume : 0;
    var muted = !!aud.muted;

    if (!state.draggingVol) {
      el("volSlider").value = String(vol);
      el("volReadout").textContent = muted ? "MUTE (" + vol + "%)" : vol + "%";
      paintRange(el("volSlider"), vol, muted ? "#FB7185" : "#38BDF8", muted ? "#9F1239" : "#C084FC");
    }
    el("volReadout").classList.toggle("muted", muted);
    el("btnMute").classList.toggle("muted", muted);
    el("iconVolOn").classList.toggle("hidden", muted);
    el("iconVolMute").classList.toggle("hidden", !muted);

    var devs = aud.devices || [];
    var sig = JSON.stringify(devs);
    if (sig === state.audioSig) return;
    state.audioSig = sig;

    var list = el("audioDeviceList");
    if (!devs.length) {
      list.innerHTML = '<div class="dev-empty">Chưa thấy thiết bị âm thanh.</div>';
      return;
    }
    var html = "";
    for (var i = 0; i < devs.length; i++) {
      var d = devs[i];
      html +=
        '<button class="dev-btn' + (d.active ? " active" : "") + '" data-dev-id="' + escapeHtml(d.id) + '" title="' + escapeHtml(d.name) + '">' +
          '<span class="dev-dot"></span>' +
          '<span class="dev-icon">' + deviceIconSvg(d.name) + "</span>" +
          '<span class="dev-name">' + escapeHtml(shortDeviceName(d.name)) + "</span>" +
        "</button>";
    }
    list.innerHTML = html;

    var btns = list.querySelectorAll(".dev-btn");
    for (var j = 0; j < btns.length; j++) {
      (function (btn) {
        btn.addEventListener("click", function () {
          var did = btn.getAttribute("data-dev-id");
          var label = btn.getAttribute("title") || "Audio";
          apiFetch("/api/audio/switch", {
            method: "POST",
            body: JSON.stringify({ device_id: did })
          }).then(function (res) {
            state.audioSig = "";
            renderAudio(res);
            showToast("Đã chuyển loa: " + shortDeviceName(label));
          });
        });
      })(btns[j]);
    }
  }

  function sendVolume(val) {
    apiFetch("/api/audio/volume", {
      method: "POST",
      body: JSON.stringify({ volume: parseInt(val, 10) })
    }).then(function (res) {
      if (!state.draggingVol) renderAudio(res);
    }).catch(function () {});
  }

  var volSlider = el("volSlider");
  volSlider.addEventListener("input", function () {
    state.draggingVol = true;
    var val = parseInt(volSlider.value, 10);
    el("volReadout").textContent = val + "%";
    paintRange(volSlider, val, "#38BDF8", "#C084FC");
    if (!state.volThrottle) {
      state.volThrottle = setTimeout(function () {
        state.volThrottle = null;
        sendVolume(volSlider.value);
      }, 65);
    }
  });
  volSlider.addEventListener("change", function () {
    state.draggingVol = false;
    clearTimeout(state.volThrottle);
    state.volThrottle = null;
    sendVolume(volSlider.value);
  });

  el("btnMute").addEventListener("click", function () {
    apiFetch("/api/audio/mute", { method: "POST" }).then(function (res) {
      renderAudio(res);
      showToast(res.muted ? "Đã tắt tiếng PC" : "Đã mở tiếng (" + res.volume + "%)");
    });
  });

  el("btnRefreshAudio").addEventListener("click", function () {
    apiFetch("/api/audio").then(function (res) {
      state.audioSig = "";
      renderAudio(res);
      showToast("Đã cập nhật thiết bị âm thanh");
    }).catch(function () {});
  });

  // PC Media / Lock / Screenshot Buttons
  var pcBtns = document.querySelectorAll("[data-pc-action]");
  for (var pb = 0; pb < pcBtns.length; pb++) {
    (function (b) {
      b.addEventListener("click", function () {
        apiFetch("/api/pc/action", {
          method: "POST",
          body: JSON.stringify({ action: b.getAttribute("data-pc-action") })
        }).then(function (res) {
          showToast(res.message || "Hoàn tất.");
        });
      });
    })(pcBtns[pb]);
  }

  // ===== PHONE REMOTE CONTROL (MOUSE + APPS + SCRCPY) =====
  var img = el("phoneScreenImg");
  var stage = el("pcRemoteStage");

  function refreshSingleFrame() {
    if (isAndroid || !state.liveActive) return;
    var url = withPinQuery("/api/phone/frame?t=" + Date.now());
    var loader = new Image();
    loader.onload = function () {
      img.src = loader.src;
      img.classList.add("ready");
      el("screenPlaceholder").classList.add("hidden");
      if (state.liveActive) {
        setTimeout(refreshSingleFrame, 280);
      }
    };
    loader.onerror = function () {
      if (state.liveActive) {
        setTimeout(refreshSingleFrame, 1500);
      }
    };
    loader.src = url;
  }

  function setLiveMode(on) {
    state.liveActive = !!on;
    el("btnToggleLive").classList.toggle("active", state.liveActive);
    el("btnToggleLive").textContent = state.liveActive ? "Live ●" : "Live";
    if (state.liveActive) {
      refreshSingleFrame();
    }
  }

  el("btnToggleLive").addEventListener("click", function () {
    setLiveMode(!state.liveActive);
  });

  // Auto-enable Live screen when opened on PC browser!
  if (!isAndroid) {
    setLiveMode(true);
  }

  function getNormCoords(ev) {
    var rect = img.classList.contains("ready") ? img.getBoundingClientRect() : stage.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return null;
    var nx = (ev.clientX - rect.left) / rect.width;
    var ny = (ev.clientY - rect.top) / rect.height;
    if (nx < 0 || nx > 1 || ny < 0 || ny > 1) return null;
    return { nx: nx, ny: ny, px: ev.clientX - stage.getBoundingClientRect().left, py: ev.clientY - stage.getBoundingClientRect().top };
  }

  function showRipple(px, py) {
    var rp = el("tapRipple");
    rp.style.left = px + "px";
    rp.style.top = py + "px";
    rp.classList.remove("hidden");
    setTimeout(function () { rp.classList.add("hidden"); }, 320);
  }

  stage.addEventListener("mousedown", function (ev) {
    if (!state.liveActive || ev.button !== 0) return;
    var c = getNormCoords(ev);
    if (c) state.dragStart = { nx: c.nx, ny: c.ny, px: c.px, py: c.py, t: Date.now() };
  });

  stage.addEventListener("mouseup", function (ev) {
    if (!state.dragStart) return;
    var start = state.dragStart;
    state.dragStart = null;
    var end = getNormCoords(ev);
    if (!end) return;
    var dist = Math.hypot(end.nx - start.nx, end.ny - start.ny);
    showRipple(end.px, end.py);
    if (dist < 0.03) {
      apiFetch("/api/phone/tap", {
        method: "POST",
        body: JSON.stringify({ nx: end.nx, ny: end.ny })
      });
    } else {
      var dur = Math.min(800, Math.max(120, Date.now() - start.t));
      apiFetch("/api/phone/swipe", {
        method: "POST",
        body: JSON.stringify({ nx1: start.nx, ny1: start.ny, nx2: end.nx, ny2: end.ny, duration_ms: dur })
      });
    }
  });

  // Mouse wheel scrolling on PC scrolls the phone screen directly!
  var wheelCooldown = false;
  stage.addEventListener("wheel", function (ev) {
    if (!state.liveActive) return;
    ev.preventDefault();
    if (wheelCooldown) return;
    wheelCooldown = true;
    setTimeout(function () { wheelCooldown = false; }, 220);
    var goingDown = ev.deltaY > 0;
    apiFetch("/api/phone/swipe", {
      method: "POST",
      body: JSON.stringify({
        nx1: 0.5,
        ny1: goingDown ? 0.72 : 0.28,
        nx2: 0.5,
        ny2: goingDown ? 0.28 : 0.72,
        duration_ms: 200
      })
    });
  }, { passive: false });

  el("btnScrcpy").addEventListener("click", function () {
    apiFetch("/api/phone/scrcpy", { method: "POST" }).then(function (res) {
      showToast(res.message || "Đang mở scrcpy 60fps...");
    });
  });

  // Launch Phone Apps
  function launchPhoneApp(target, url) {
    apiFetch("/api/phone/launch", {
      method: "POST",
      body: JSON.stringify({ target: target || "", url: url || null })
    }).then(function (res) {
      showToast(res.message || "Đã gửi lệnh sang SM-G5700");
    });
  }

  var appBtns = document.querySelectorAll("[data-phone-app]");
  for (var a = 0; a < appBtns.length; a++) {
    (function (b) {
      b.addEventListener("click", function () {
        launchPhoneApp(b.getAttribute("data-phone-app"), null);
      });
    })(appBtns[a]);
  }

  // Send URL / YouTube search / Text to Phone
  el("phoneUrlForm").addEventListener("submit", function (e) {
    e.preventDefault();
    var val = el("phoneSendInput").value.trim();
    if (!val) return;
    var mode = el("phoneSendMode").value;
    if (mode === "text") {
      apiFetch("/api/phone/text", {
        method: "POST",
        body: JSON.stringify({ text: val })
      }).then(function () {
        el("phoneSendInput").value = "";
        showToast("Đã gửi chữ sang điện thoại");
      });
    } else {
      launchPhoneApp("", val);
      el("phoneSendInput").value = "";
    }
  });

  // Android Navigation Buttons
  var navBtns = document.querySelectorAll("[data-phone-key]");
  for (var n = 0; n < navBtns.length; n++) {
    (function (b) {
      b.addEventListener("click", function () {
        apiFetch("/api/phone/key", {
          method: "POST",
          body: JSON.stringify({ key: b.getAttribute("data-phone-key") })
        });
      });
    })(navBtns[n]);
  }

  el("btnPhoneRotate").addEventListener("click", function () {
    apiFetch("/api/phone/rotate", {
      method: "POST",
      body: JSON.stringify({ mode: "toggle" })
    }).then(function () {
      showToast("Đã xoay màn hình SM-G5700");
    });
  });

  // Phone Volume Slider (Zone 2 — works on both PC & Phone!)
  var pVol = el("phoneVolSlider");
  if (pVol) {
    pVol.addEventListener("input", function () {
      state.draggingPhoneVol = true;
      var v = parseInt(pVol.value, 10);
      el("phoneVolVal").textContent = v + "%";
      paintRange(pVol, v, "#C084FC", "#F472B6");
      clearTimeout(state.phoneVolThrottle);
      state.phoneVolThrottle = setTimeout(function () {
        apiFetch("/api/phone/volume", { method: "POST", body: JSON.stringify({ volume: v }) });
      }, 45);
    });
    pVol.addEventListener("change", function () {
      state.draggingPhoneVol = false;
      var v = parseInt(pVol.value, 10);
      apiFetch("/api/phone/volume", { method: "POST", body: JSON.stringify({ volume: v }) });
    });
  }

  // Phone Brightness Slider (Zone 2 — live instant drag via KVM + persist via ADB on release!)
  var pBright = el("phoneBrightSlider");
  if (pBright) {
    pBright.addEventListener("input", function () {
      state.draggingBright = true;
      var v = parseInt(pBright.value, 10);
      el("phoneBrightVal").textContent = Math.round((v / 255) * 100) + "%";
      paintRange(pBright, (v / 255) * 100, "#FDE047", "#38BDF8");
      clearTimeout(state.brightThrottle);
      state.brightThrottle = setTimeout(function () {
        apiFetch("/api/phone/brightness", { method: "POST", body: JSON.stringify({ level: v, persist: false }) });
      }, 45);
    });
    pBright.addEventListener("change", function () {
      state.draggingBright = false;
      var v = parseInt(pBright.value, 10);
      apiFetch("/api/phone/brightness", { method: "POST", body: JSON.stringify({ level: v, persist: true }) });
    });
  }

  // All Phone Apps Modal
  el("btnAllPhoneApps").addEventListener("click", function () {
    el("appsModal").classList.remove("hidden");
    el("allAppsList").textContent = "Đang đọc ứng dụng trên SM-G5700...";
    apiFetch("/api/phone/apps").then(function (data) {
      var apps = (data && data.apps) || [];
      if (!apps.length) {
        el("allAppsList").textContent = "Điện thoại chưa kết nối ADB.";
        return;
      }
      var html = "";
      for (var i = 0; i < apps.length; i++) {
        html += '<button class="papp" data-modal-pkg="' + escapeHtml(apps[i].package) + '">' + escapeHtml(apps[i].label) + "</button>";
      }
      el("allAppsList").innerHTML = html;
      var mbtns = el("allAppsList").querySelectorAll("[data-modal-pkg]");
      for (var j = 0; j < mbtns.length; j++) {
        (function (mb) {
          mb.addEventListener("click", function () {
            launchPhoneApp(mb.getAttribute("data-modal-pkg"), null);
            el("appsModal").classList.add("hidden");
          });
        })(mbtns[j]);
      }
    }).catch(function () {
      el("allAppsList").textContent = "Không đọc được danh sách ứng dụng (kiểm tra kết nối PC Hub / PIN).";
    });
  });
  el("btnCloseApps").addEventListener("click", function () { el("appsModal").classList.add("hidden"); });
  el("appsModal").addEventListener("click", function (e) { if (e.target === el("appsModal")) el("appsModal").classList.add("hidden"); });

  // Settings Modal
  function loadConfig() {
    apiFetch("/api/config").then(function (cfg) {
      if (!cfg) return;
      if (el("cfgLanEnabled")) el("cfgLanEnabled").checked = cfg.lan_enabled === true;
      if (el("cfgKvmEnabled")) el("cfgKvmEnabled").checked = cfg.kvm_enabled !== false;
      if (el("cfgKvmEdgeSlide")) el("cfgKvmEdgeSlide").checked = cfg.kvm_edge_slide === true;
      if (el("cfgKvmToggleKey")) el("cfgKvmToggleKey").value = cfg.kvm_toggle_key || "F9";
      if (el("cfgAutoSleep")) el("cfgAutoSleep").checked = cfg.auto_sleep_phone !== false;
    }).catch(function () {});
  }
  el("btnSettings").addEventListener("click", function () { loadConfig(); el("settingsModal").classList.remove("hidden"); });
  el("btnCloseSettings").addEventListener("click", function () { el("settingsModal").classList.add("hidden"); });
  el("settingsForm").addEventListener("submit", function (e) {
    e.preventDefault();
    var payload = {
      lan_enabled: el("cfgLanEnabled") ? el("cfgLanEnabled").checked : false,
      kvm_enabled: el("cfgKvmEnabled") ? el("cfgKvmEnabled").checked : true,
      kvm_edge_slide: el("cfgKvmEdgeSlide") ? el("cfgKvmEdgeSlide").checked : false,
      kvm_toggle_key: el("cfgKvmToggleKey") ? el("cfgKvmToggleKey").value : "F9",
      auto_sleep_phone: el("cfgAutoSleep") ? el("cfgAutoSleep").checked : true
    };
    var p = el("cfgPin").value.trim();
    if (p) { payload.lan_pin = p; }
    apiFetch("/api/config", { method: "POST", body: JSON.stringify(payload) }).then(function (res) {
      if (res && res.ok === false) {
        showToast(res.message || "Không lưu được cài đặt.");
        return;
      }
      if (p) {
        state.lanPin = p;
        localStorage.setItem("pc_hub_pin", p);
      }
      el("cfgPin").value = "";
      el("settingsModal").classList.add("hidden");
      showToast((res && res.message) || "Đã lưu cài đặt!");
    }).catch(function () {});
  });

  // Boot
  loadConfig();
  apiFetch("/api/audio").then(renderAudio).catch(function () {});
  connectStream();
})();
