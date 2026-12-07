(function () {
  "use strict";

  var currentView = "home";
  var pinValue = "";

  var ytQuality = "360";
  var ytQualities = ["360", "720", "audio"];
  var ytQualityLabels = { "360": "360p", "720": "720p", "audio": "Audio" };
  var ytSpeeds = [1, 1.25, 1.5, 2, 0.75];
  var ytSpeedIdx = 0;
  var prepareSeq = 0;
  var ytMode = "hls";
  var currentYtId = "";
  var currentYtTitle = "";
  var currentYtItem = null;
  var streamOffsetSec = 0;
  var totalDurationSec = 0;
  var ytScrubbing = false;
  var skipAdsEnabled = true;
  var autoplayEnabled = true;
  var sponsorVideoId = "";
  var sponsorSegments = [];
  var lastSkippedKey = "";
  var ytTab = "feed";
  var feedLoaded = false;
  var lastSearchItems = [];
  var relatedItems = [];
  var nextSearchToken = "";
  var currentSearchQuery = "";
  var suggestTimer = null;
  var infoReqSeq = 0;
  var ytQueue = [];

  var readerHistory = [];
  var readerCurrentUrl = "";
  var readerFontSize = 17;
  var readerPaper = false;

  var chromeActive = false;
  var chromeOpened = false;
  var seqTimer = null;
  var pollEpoch = 0;
  var lastRenderedSeq = 0;
  var frameLoading = false;
  var remoteWidth = 800;
  var remoteHeight = 520;
  var kbVisible = false;
  var tapDotTimer = null;
  var touchStartX = 0;
  var touchStartY = 0;
  var lastTouchEnd = 0;

  var notesList = [];
  var activeNoteId = "";

  var clockSecTimer = null;
  var pomoRemaining = 1500;
  var pomoRunning = false;

  var pinOverlay = document.getElementById("pin-overlay");
  var pinStatus = document.getElementById("pin-status");
  var pinDisplay = document.getElementById("pin-display");

  var views = {
    home: document.getElementById("view-home"),
    youtube: document.getElementById("view-youtube"),
    reader: document.getElementById("view-reader"),
    chrome: document.getElementById("view-chrome"),
    notes: document.getElementById("view-notes"),
    clock: document.getElementById("view-clock"),
    cookies: document.getElementById("view-cookies")
  };

  var clockTime = document.getElementById("clock-time");
  var clockDate = document.getElementById("clock-date");
  var pcStatusDot = document.getElementById("pc-status-dot");
  var pcStatusText = document.getElementById("pc-status-text");

  var ytQuery = document.getElementById("yt-query");
  var ytQualityBtn = document.getElementById("yt-quality-btn");
  var ytSbBtn = document.getElementById("yt-sb-btn");
  var ytVideo = document.getElementById("yt-video");
  var ytNowTitle = document.getElementById("yt-now-title");
  var ytStatus = document.getElementById("yt-status");
  var ytPlayBtn = document.getElementById("yt-play-btn");
  var ytCurTime = document.getElementById("yt-cur-time");
  var ytTotTime = document.getElementById("yt-tot-time");
  var ytSeekBar = document.getElementById("yt-seek-bar");
  var ytSpeedBtn = document.getElementById("yt-speed-btn");
  var ytFavBtn = document.getElementById("yt-fav-btn");
  var ytAutoBtn = document.getElementById("yt-auto-btn");
  var ytTabQueueBtn = document.getElementById("yt-tab-queue");
  var ytSuggestBox = document.getElementById("yt-suggest-box");
  var ytFilterBar = document.getElementById("yt-filter-bar");
  var ytSortSel = document.getElementById("yt-sort");
  var ytDurSel = document.getElementById("yt-dur");
  var ytWhenSel = document.getElementById("yt-when");
  var ytInfoBox = document.getElementById("yt-info-box");
  var ytChannelBtn = document.getElementById("yt-channel-btn");
  var ytInfoStats = document.getElementById("yt-info-stats");
  var ytDescBtn = document.getElementById("yt-desc-btn");
  var ytDescEl = document.getElementById("yt-desc");
  var ytChipsBox = document.getElementById("yt-chips");
  var ytResults = document.getElementById("yt-results");
  var ytMoreWrap = document.getElementById("yt-more-wrap");
  var ytMoreBtn = document.getElementById("yt-more-btn");

  var rdUrlInput = document.getElementById("rd-url");
  var rdThemeBtn = document.getElementById("rd-theme-btn");
  var readerScroll = document.getElementById("reader-scroll");
  var readerStatus = document.getElementById("reader-status");
  var readerContent = document.getElementById("reader-content");

  var chUrlInput = document.getElementById("ch-url");
  var kbBar = document.getElementById("kb-bar");
  var kbInput = document.getElementById("kb-input");
  var chromeViewport = document.getElementById("chrome-viewport");
  var chromeStatus = document.getElementById("chrome-status");
  var remoteCanvas = document.getElementById("remote-canvas");
  var remoteCtx = remoteCanvas.getContext("2d");
  var tapDot = document.getElementById("tap-dot");

  var notesListEl = document.getElementById("notes-list");
  var noteTitleInput = document.getElementById("note-title");
  var noteBodyInput = document.getElementById("note-body");
  var ntSaveStatus = document.getElementById("nt-save-status");

  var ckBigTime = document.getElementById("ck-big-time");
  var ckBigDate = document.getElementById("ck-big-date");
  var ckPomoTime = document.getElementById("ck-pomo-time");
  var ckPomoToggle = document.getElementById("ck-pomo-toggle");
  var ckPomoStatus = document.getElementById("ck-pomo-status");

  var ck2Status = document.getElementById("ck2-status");
  var ck2File = document.getElementById("ck2-file");
  var ck2Text = document.getElementById("ck2-text");
  var ck2B64Wrap = document.getElementById("ck2-b64-wrap");
  var ck2B64 = document.getElementById("ck2-b64");
  var ck2CopyBtn = document.getElementById("ck2-copy-btn");

  function trimStr(s) {
    return (s || "").replace(/^\s+|\s+$/g, "");
  }

  function pad2(n) {
    return n < 10 ? ("0" + n) : ("" + n);
  }

  function formatSec(sec) {
    if (isNaN(sec) || sec < 0) {
      return "0:00";
    }
    var s = Math.floor(sec);
    var h = Math.floor(s / 3600);
    var m = Math.floor((s % 3600) / 60);
    var rem = s % 60;
    if (h > 0) {
      return h + ":" + pad2(m) + ":" + pad2(rem);
    }
    return m + ":" + pad2(rem);
  }

  function clearNode(el) {
    while (el.firstChild) {
      el.removeChild(el.firstChild);
    }
  }

  function createEl(tag, cls, text) {
    var el = document.createElement(tag);
    if (cls) {
      el.className = cls;
    }
    if (text !== undefined && text !== null) {
      el.appendChild(document.createTextNode(text));
    }
    return el;
  }

  function lsGet(key, fallback) {
    try {
      var raw = window.localStorage.getItem(key);
      if (raw) {
        return JSON.parse(raw);
      }
    } catch (e) {}
    return fallback;
  }

  function lsSet(key, val) {
    try {
      window.localStorage.setItem(key, JSON.stringify(val));
    } catch (e) {}
  }

  function appendCacheBust(url) {
    var sep = url.indexOf("?") === -1 ? "?" : "&";
    return url + sep + "_=" + new Date().getTime();
  }

  function xhrJson(method, url, body, timeoutMs, cb) {
    var xhr = new XMLHttpRequest();
    var done = false;
    var targetUrl = method === "GET" ? appendCacheBust(url) : url;
    xhr.open(method, targetUrl, true);
    if (timeoutMs) {
      xhr.timeout = timeoutMs;
    }
    if (body !== null && body !== undefined) {
      xhr.setRequestHeader("Content-Type", "application/json");
    }
    xhr.onreadystatechange = function () {
      if (xhr.readyState !== 4 || done) {
        return;
      }
      done = true;
      if (xhr.status === 0) {
        cb("Không kết nối được máy chủ", null);
        return;
      }
      var data = null;
      if (xhr.responseText) {
        try {
          data = JSON.parse(xhr.responseText);
        } catch (e) {
          data = null;
        }
      }
      if (xhr.status === 401 && url.indexOf("/api/auth/") !== 0) {
        showPinOverlay("Cần nhập mã PIN để tiếp tục");
      }
      if (xhr.status >= 200 && xhr.status < 300) {
        cb(null, data || {});
      } else {
        var msg = (data && data.error) ? data.error : ("HTTP " + xhr.status);
        cb(msg, data);
      }
    };
    xhr.ontimeout = function () {
      if (done) { return; }
      done = true;
      cb("Hết thời gian chờ (server cloud có thể đang khởi động — bấm thử lại sau 10 giây)", null);
    };
    xhr.onerror = function () {
      if (done) { return; }
      done = true;
      cb("Không kết nối được máy chủ", null);
    };
    xhr.send(body ? JSON.stringify(body) : null);
  }

  /* PIN Lock Screen */
  function renderPinDisplay() {
    if (!pinValue) {
      pinDisplay.innerHTML = "&nbsp;";
      return;
    }
    var out = "";
    var i;
    for (i = 0; i < pinValue.length; i += 1) {
      out += "\u2022";
    }
    pinDisplay.innerHTML = out;
  }

  function showPinOverlay(msg) {
    pinValue = "";
    renderPinDisplay();
    pinStatus.innerHTML = msg || "Nhập mã PIN để mở khóa";
    pinOverlay.style.display = "block";
  }

  function hidePinOverlay() {
    pinValue = "";
    renderPinDisplay();
    pinOverlay.style.display = "none";
  }

  function submitPin() {
    if (!pinValue) {
      pinStatus.innerHTML = "Hãy nhập mã PIN";
      return;
    }
    pinStatus.innerHTML = "Đang kiểm tra...";
    xhrJson("POST", "/api/auth/login", { pin: pinValue }, 8000, function (err) {
      if (err) {
        pinValue = "";
        renderPinDisplay();
        pinStatus.innerHTML = err;
        return;
      }
      hidePinOverlay();
      pollHealth();
    });
  }

  function checkAuthStatus() {
    xhrJson("GET", "/api/auth/status", null, 5000, function (err, data) {
      if (!err && data && data.required && !data.authed) {
        showPinOverlay("Nhập mã PIN để mở khóa");
      } else {
        hidePinOverlay();
        pollHealth();
      }
    });
  }

  /* Home Clock, Health & Navigation */
  function updateClock() {
    var d = new Date();
    var days = ["CN", "T2", "T3", "T4", "T5", "T6", "T7"];
    clockTime.innerHTML = pad2(d.getHours()) + ":" + pad2(d.getMinutes());
    clockDate.innerHTML = days[d.getDay()] + ", " + pad2(d.getDate()) + "/" + pad2(d.getMonth() + 1) + "/" + d.getFullYear();
  }

  function pollHealth() {
    xhrJson("GET", "/api/health", null, 4000, function (err, data) {
      if (!err && data && data.ok) {
        pcStatusDot.className = "status-dot dot-ok";
        pcStatusText.innerHTML = "Kết nối PC OK";
      } else {
        pcStatusDot.className = "status-dot dot-err";
        pcStatusText.innerHTML = "Mất kết nối";
      }
    });
  }

  function setDockActive(name) {
    var ytActive = name === "youtube" || name === "cookies";
    document.getElementById("dock-home").className = name === "home" ? "dock-btn active" : "dock-btn";
    document.getElementById("dock-yt").className = ytActive ? "dock-btn active" : "dock-btn";
    document.getElementById("dock-reader").className = name === "reader" ? "dock-btn active" : "dock-btn";
    document.getElementById("dock-chrome").className = name === "chrome" ? "dock-btn active" : "dock-btn";
    document.getElementById("dock-clock").className = name === "clock" ? "dock-btn active" : "dock-btn";
  }

  function updateDeskClock() {
    var d = new Date();
    var fullDays = ["Chủ Nhật", "Thứ Hai", "Thứ Ba", "Thứ Tư", "Thứ Năm", "Thứ Sáu", "Thứ Bảy"];
    ckBigTime.innerHTML = pad2(d.getHours()) + ":" + pad2(d.getMinutes()) + ":" + pad2(d.getSeconds());
    ckBigDate.innerHTML = fullDays[d.getDay()] + ", " + pad2(d.getDate()) + "/" + pad2(d.getMonth() + 1) + "/" + d.getFullYear();
    ckPomoTime.innerHTML = formatSec(pomoRemaining);
  }

  function tickDeskClock() {
    if (currentView !== "clock") {
      return;
    }
    if (pomoRunning && pomoRemaining > 0) {
      pomoRemaining -= 1;
      if (pomoRemaining === 0) {
        pomoRunning = false;
        ckPomoToggle.innerHTML = "Bắt đầu";
        ckPomoStatus.innerHTML = "Hoàn thành 25 phút!";
      }
    }
    updateDeskClock();
  }

  function startDeskClock() {
    stopDeskClock();
    updateDeskClock();
    clockSecTimer = setInterval(tickDeskClock, 1000);
  }

  function stopDeskClock() {
    if (clockSecTimer) {
      clearInterval(clockSecTimer);
      clockSecTimer = null;
    }
  }

  function showView(name) {
    if (currentView === "youtube" && name !== "youtube") {
      try { ytVideo.pause(); } catch (e) {}
    }
    if (name !== "chrome") {
      stopSeqPolling();
    }
    if (name !== "clock") {
      stopDeskClock();
    }
    currentView = name;
    var k;
    for (k in views) {
      if (views.hasOwnProperty(k)) {
        var cls = k === name ? "view active" : "view";
        if (k === "reader" && readerPaper) {
          cls += " view-paper";
        }
        views[k].className = cls;
      }
    }
    setDockActive(name);
    if (name === "clock") {
      startDeskClock();
    } else if (name === "notes") {
      initNotesView();
    } else if (name === "cookies") {
      loadCookiesStatus();
    } else if (name === "youtube" && !feedLoaded) {
      loadHomeFeed();
    }
  }

  /* YouTube Cookies View */
  function loadCookiesStatus() {
    ck2Status.innerHTML = "Đang kiểm tra trạng thái cookies...";
    xhrJson("GET", "/api/yt/cookies/status", null, 8000, function (err, data) {
      if (err) {
        ck2Status.innerHTML = "Không kiểm tra được trạng thái: " + err;
        return;
      }
      if (data && data.configured) {
        var extra = data.lines ? (", " + data.lines + " dòng") : "";
        ck2Status.innerHTML = "Đã nạp Cookies (nguồn: " + (data.source === "env" ? "YT_COOKIES_B64" : "tải lên") + extra + ")";
      } else {
        ck2Status.innerHTML = "Chưa có Cookies YouTube. Hãy chọn file cookies.txt hoặc dán bên dưới.";
      }
    });
  }

  /* YouTube Pro */
  function findYtIdx(list, id) {
    var i;
    for (i = 0; i < list.length; i += 1) {
      if (list[i].id === id) {
        return i;
      }
    }
    return -1;
  }

  function isFavorited(id) {
    if (!id) { return false; }
    return findYtIdx(lsGet("hub_yt_favs", []), id) !== -1;
  }

  function updateFavBtn() {
    if (isFavorited(currentYtId)) {
      ytFavBtn.innerHTML = "&#9733; Đã lưu";
      ytFavBtn.className = "btn btn-on";
    } else {
      ytFavBtn.innerHTML = "&#9733; Lưu";
      ytFavBtn.className = "btn";
    }
  }

  function toggleFavorite() {
    if (!currentYtId || !currentYtItem) {
      return;
    }
    var favs = lsGet("hub_yt_favs", []);
    var idx = findYtIdx(favs, currentYtId);
    if (idx !== -1) {
      favs.splice(idx, 1);
    } else {
      favs.unshift(currentYtItem);
      if (favs.length > 50) { favs.length = 50; }
    }
    lsSet("hub_yt_favs", favs);
    updateFavBtn();
    if (ytTab === "favorites") {
      renderYtTab();
    }
  }

  function addYtHistory(item) {
    if (!item || !item.id) { return; }
    var hist = lsGet("hub_yt_hist", []);
    var idx = findYtIdx(hist, item.id);
    if (idx !== -1) {
      hist.splice(idx, 1);
    }
    hist.unshift(item);
    if (hist.length > 50) { hist.length = 50; }
    lsSet("hub_yt_hist", hist);
    if (ytTab === "history") {
      renderYtTab();
    }
  }

  function updateQueueBadge() {
    ytTabQueueBtn.innerHTML = ytQueue.length > 0 ? ("Hàng đợi (" + ytQueue.length + ")") : "Hàng đợi";
  }

  function fetchSponsors(id) {
    sponsorVideoId = id;
    sponsorSegments = [];
    xhrJson("GET", "/api/yt/sponsors/" + encodeURIComponent(id), null, 6000, function (err, data) {
      if (sponsorVideoId !== id) {
        return;
      }
      if (!err && data && data.segments) {
        sponsorSegments = data.segments;
      }
    });
  }

  function prepareVideo(id, titleText, startSec, itemObj) {
    prepareSeq += 1;
    var mySeq = prepareSeq;
    var reqStart = startSec ? Math.max(0, Math.floor(startSec)) : 0;
    var isNewVideo = currentYtId !== id;

    currentYtId = id;
    currentYtTitle = titleText || id;
    if (itemObj) {
      currentYtItem = itemObj;
    } else if (!currentYtItem || currentYtItem.id !== id) {
      currentYtItem = {
        id: id,
        title: currentYtTitle,
        channel: "",
        thumb: "/api/yt/thumb/" + encodeURIComponent(id),
        duration: ""
      };
    }

    if (isNewVideo) {
      totalDurationSec = (currentYtItem && currentYtItem.duration_secs) ? currentYtItem.duration_secs : 0;
      sponsorSegments = [];
      sponsorVideoId = "";
    }
    streamOffsetSec = reqStart;
    lastSkippedKey = "";

    ytPlayBtn.style.display = "none";
    clearNode(ytNowTitle);
    ytNowTitle.appendChild(document.createTextNode(currentYtTitle));
    ytStatus.innerHTML = reqStart > 0 ? ("Đang tua tới " + formatSec(reqStart) + "...") : "Đang chuẩn bị luồng (cloud miễn phí có thể mất 15-35s lần đầu)...";
    updateFavBtn();

    var url = "/api/yt/prepare/" + encodeURIComponent(id) + "?quality=" + ytQuality + "&start=" + reqStart;
    xhrJson("POST", url, null, 85000, function (err, data) {
      if (mySeq !== prepareSeq) {
        return;
      }
      if (err || !data || !data.hls_url) {
        ytStatus.innerHTML = "Lỗi phát video: " + (err || "Không có luồng HLS");
        return;
      }
      if (data.title) {
        currentYtTitle = data.title;
        currentYtItem.title = data.title;
        clearNode(ytNowTitle);
        ytNowTitle.appendChild(document.createTextNode(data.title));
      }
      streamOffsetSec = data.start || 0;
      if (data.duration_secs && data.duration_secs > 0) {
        totalDurationSec = data.duration_secs;
        currentYtItem.duration_secs = data.duration_secs;
      }
      ytMode = data.mode || "hls";
      ytTotTime.innerHTML = totalDurationSec > 0 ? formatSec(totalDurationSec) : "0:00";
      ytSeekBar.max = totalDurationSec > 0 ? totalDurationSec : 100;
      ytSeekBar.value = totalDurationSec > 0 ? Math.min(totalDurationSec, streamOffsetSec) : 0;
      ytCurTime.innerHTML = formatSec(streamOffsetSec);

      ytStatus.innerHTML = "Sẵn sàng (" + ytQualityLabels[ytQuality] + ", " + ytMode + "). Bấm nút xanh để phát.";
      ytVideo.src = data.hls_url;
      ytVideo.load();
      ytPlayBtn.style.display = "inline-block";
      try {
        ytVideo.playbackRate = ytSpeeds[ytSpeedIdx];
        ytVideo.play();
      } catch (e) {}

      addYtHistory(currentYtItem);
      if (sponsorVideoId !== id) {
        fetchSponsors(id);
      }
      fetchVideoInfo(id);
    });
  }

  function fetchVideoInfo(id) {
    infoReqSeq += 1;
    var myInfoSeq = infoReqSeq;
    ytInfoBox.style.display = "none";
    ytDescEl.style.display = "none";
    ytDescBtn.innerHTML = "Xem mô tả";
    xhrJson("GET", "/api/yt/info/" + encodeURIComponent(id), null, 12000, function (err, data) {
      if (myInfoSeq !== infoReqSeq || currentYtId !== id || err || !data) {
        return;
      }
      if (data.title && currentYtItem) {
        currentYtTitle = data.title;
        currentYtItem.title = data.title;
        clearNode(ytNowTitle);
        ytNowTitle.appendChild(document.createTextNode(data.title));
      }
      if (data.channel && currentYtItem) {
        currentYtItem.channel = data.channel;
      }
      if (data.related && data.related.length > 0) {
        relatedItems = data.related;
        if (ytTab === "feed") {
          renderYtTab();
        }
      }
      var chanLabel = data.channel || "Kênh";
      if (data.subs) { chanLabel += " (" + data.subs + ")"; }
      clearNode(ytChannelBtn);
      ytChannelBtn.appendChild(document.createTextNode(chanLabel));
      ytChannelBtn.setAttribute("data-channel", data.channel || "");

      var statsParts = [];
      if (data.views) { statsParts.push(data.views); }
      if (data.date) { statsParts.push(data.date); }
      clearNode(ytInfoStats);
      ytInfoStats.appendChild(document.createTextNode(statsParts.join(" \u00b7 ")));

      clearNode(ytDescEl);
      if (data.description) {
        ytDescEl.appendChild(document.createTextNode(data.description));
        ytDescBtn.style.display = "inline-block";
      } else {
        ytDescBtn.style.display = "none";
      }
      ytInfoBox.style.display = "block";
    });
  }

  function loadHomeFeed() {
    feedLoaded = true;
    var hist = lsGet("hub_yt_hist", []);
    if (hist.length > 0 && hist[0].id) {
      ytStatus.innerHTML = "Đang tải video đề xuất cho bạn...";
      xhrJson("GET", "/api/yt/info/" + encodeURIComponent(hist[0].id), null, 15000, function (err, data) {
        if (!err && data && data.related && data.related.length > 0) {
          relatedItems = data.related;
          ytTab = "feed";
          renderYtTab();
          ytStatus.innerHTML = "Đề xuất theo lịch sử xem (" + relatedItems.length + " video).";
        } else {
          fetchTrendingFeed();
        }
      });
    } else {
      fetchTrendingFeed();
    }
  }

  function fetchTrendingFeed() {
    ytStatus.innerHTML = "Đang tải video thịnh hành...";
    xhrJson("GET", "/api/yt/search?q=" + encodeURIComponent("Thịnh hành Việt Nam"), null, 20000, function (err, data) {
      if (err) {
        ytStatus.innerHTML = "Lỗi tải đề xuất: " + err;
        return;
      }
      relatedItems = (data && data.items) ? data.items : [];
      ytTab = "feed";
      renderYtTab();
      ytStatus.innerHTML = "Video thịnh hành (" + relatedItems.length + " video).";
    });
  }

  function seekToAbs(absTarget) {
    if (!currentYtId) {
      return;
    }
    var target = Math.max(0, absTarget);
    if (totalDurationSec > 0 && target > totalDurationSec - 1) {
      target = Math.max(0, totalDurationSec - 1);
    }
    var maxBufEnd = -1;
    try {
      if (ytVideo.buffered && ytVideo.buffered.length > 0) {
        var i;
        for (i = 0; i < ytVideo.buffered.length; i += 1) {
          if (ytVideo.buffered.end(i) > maxBufEnd) {
            maxBufEnd = ytVideo.buffered.end(i);
          }
        }
      }
    } catch (e) {}

    var relTarget = target - streamOffsetSec;
    if (target >= streamOffsetSec && maxBufEnd >= 0 && relTarget <= maxBufEnd) {
      ytVideo.currentTime = relTarget;
    } else {
      prepareVideo(currentYtId, currentYtTitle, Math.floor(target), currentYtItem);
    }
  }

  function renderYtCards(items, mode) {
    clearNode(ytResults);
    if (!items || !items.length) {
      var emptyMsg = "Không có video nào.";
      if (mode === "feed") { emptyMsg = "Chọn video bất kỳ để xem đề xuất liên quan."; }
      else if (mode === "search") { emptyMsg = "Không tìm thấy video phù hợp."; }
      else if (mode === "queue") { emptyMsg = "Hàng đợi trống. Bấm '+ Đợi' ở kết quả tìm kiếm."; }
      else if (mode === "favorites") { emptyMsg = "Chưa có video yêu thích."; }
      else if (mode === "history") { emptyMsg = "Chưa có lịch sử xem."; }
      ytResults.appendChild(createEl("div", "yt-empty", emptyMsg));
      return;
    }

    if (mode === "queue" || mode === "history") {
      var bar = createEl("div", "yt-list-bar");
      var clrBtn = createEl("button", "btn btn-small btn-danger", mode === "queue" ? "Xóa hàng đợi" : "Xóa lịch sử");
      clrBtn.type = "button";
      clrBtn.onclick = function () {
        if (mode === "queue") {
          ytQueue = [];
          updateQueueBadge();
        } else {
          lsSet("hub_yt_hist", []);
        }
        renderYtTab();
      };
      bar.appendChild(clrBtn);
      ytResults.appendChild(bar);
    }

    var i;
    for (i = 0; i < items.length; i += 1) {
      (function (item, idx) {
        var card = createEl("div", "yt-card");
        var thumbWrap = createEl("div", "yt-thumb-wrap");
        var img = document.createElement("img");
        img.alt = item.title || "";
        img.src = item.thumb || ("/api/yt/thumb/" + encodeURIComponent(item.id));
        thumbWrap.appendChild(img);
        if (item.duration) {
          thumbWrap.appendChild(createEl("span", "yt-duration", item.duration));
        }
        var info = createEl("div", "yt-card-info");
        info.appendChild(createEl("div", "yt-card-title", item.title || item.id));

        var foot = createEl("div", "yt-card-foot");
        var chanEl = createEl("div", "yt-card-channel", item.channel || "");
        if (item.channel) {
          chanEl.onclick = function (e) {
            if (e && e.stopPropagation) { e.stopPropagation(); }
            ytQuery.value = item.channel;
            searchYoutube();
          };
        }
        foot.appendChild(chanEl);
        var actCell = createEl("div", "yt-card-act");
        var actBtn = createEl("button", "btn btn-small", mode === "queue" ? "Xóa" : (mode === "favorites" ? "Bỏ" : "+ Đợi"));
        actBtn.type = "button";
        actBtn.onclick = function (e) {
          if (e && e.stopPropagation) { e.stopPropagation(); }
          if (mode === "queue") {
            ytQueue.splice(idx, 1);
            updateQueueBadge();
            renderYtTab();
          } else if (mode === "favorites") {
            var favs = lsGet("hub_yt_favs", []);
            favs.splice(idx, 1);
            lsSet("hub_yt_favs", favs);
            updateFavBtn();
            renderYtTab();
          } else {
            ytQueue.push(item);
            updateQueueBadge();
            actBtn.innerHTML = "✓ Đợi";
            ytStatus.innerHTML = "Đã thêm vào hàng đợi (" + ytQueue.length + ")";
          }
        };
        actCell.appendChild(actBtn);
        foot.appendChild(actCell);
        info.appendChild(foot);
        var subParts = [];
        if (item.views) { subParts.push(item.views); }
        if (item.published) { subParts.push(item.published); }
        if (subParts.length > 0) {
          info.appendChild(createEl("div", "yt-card-sub", subParts.join(" \u00b7 ")));
        }
        card.appendChild(thumbWrap);
        card.appendChild(info);
        card.onclick = function () {
          if (mode === "queue") {
            ytQueue.splice(idx, 1);
            updateQueueBadge();
            renderYtTab();
          }
          prepareVideo(item.id, item.title, 0, item);
        };
        ytResults.appendChild(card);
      })(items[i], i);
    }
  }

  function renderYtTab() {
    var tabBtns = document.getElementsByClassName("yt-tab-btn");
    var i;
    for (i = 0; i < tabBtns.length; i += 1) {
      var t = tabBtns[i].getAttribute("data-tab");
      tabBtns[i].className = t === ytTab ? "btn yt-tab-btn active" : "btn yt-tab-btn";
    }
    ytChipsBox.style.display = (ytTab === "search" || ytTab === "feed") ? "block" : "none";
    ytFilterBar.style.display = ytTab === "search" ? "block" : "none";
    ytMoreWrap.style.display = (ytTab === "search" && nextSearchToken) ? "block" : "none";
    if (ytTab === "feed") {
      renderYtCards(relatedItems, "feed");
    } else if (ytTab === "search") {
      renderYtCards(lastSearchItems, "search");
    } else if (ytTab === "queue") {
      renderYtCards(ytQueue, "queue");
    } else if (ytTab === "favorites") {
      renderYtCards(lsGet("hub_yt_favs", []), "favorites");
    } else {
      renderYtCards(lsGet("hub_yt_hist", []), "history");
    }
  }

  function saveRecentSearch(q) {
    if (!q || q.indexOf("http") === 0) { return; }
    var arr = lsGet("hub_yt_searches", []);
    var out = [q];
    var i;
    for (i = 0; i < arr.length; i += 1) {
      if (arr[i] !== q && out.length < 10) {
        out.push(arr[i]);
      }
    }
    lsSet("hub_yt_searches", out);
  }

  function hideSuggestions() {
    ytSuggestBox.style.display = "none";
  }

  function renderSuggestions(list, isRecent) {
    clearNode(ytSuggestBox);
    if (!list || !list.length) {
      ytSuggestBox.style.display = "none";
      return;
    }
    var i;
    for (i = 0; i < list.length; i += 1) {
      (function (txt, idx) {
        var row = createEl("div", "yt-suggest-row");
        var btn = createEl("button", "yt-suggest-text", (isRecent ? "\u23F2 " : "\uD83D\uDD0D ") + txt);
        btn.type = "button";
        btn.onclick = function () {
          ytQuery.value = txt;
          hideSuggestions();
          searchYoutube();
        };
        row.appendChild(btn);
        if (isRecent) {
          var del = createEl("button", "yt-suggest-del", "\u00d7");
          del.type = "button";
          del.onclick = function () {
            var arr = lsGet("hub_yt_searches", []);
            arr.splice(idx, 1);
            lsSet("hub_yt_searches", arr);
            renderSuggestions(arr, true);
          };
          row.appendChild(del);
        }
        ytSuggestBox.appendChild(row);
      })(list[i], i);
    }
    ytSuggestBox.style.display = "block";
  }

  function fetchSuggestions(q) {
    var trimmed = trimStr(q);
    if (!trimmed) {
      renderSuggestions(lsGet("hub_yt_searches", []), true);
      return;
    }
    xhrJson("GET", "/api/yt/suggest?q=" + encodeURIComponent(trimmed), null, 5000, function (err, data) {
      if (trimStr(ytQuery.value) !== trimmed || err || !data) {
        return;
      }
      renderSuggestions(data.suggestions || [], false);
    });
  }

  function searchYoutube() {
    var q = trimStr(ytQuery.value);
    if (!q) {
      ytStatus.innerHTML = "Hãy nhập từ khóa hoặc dán link YouTube.";
      return;
    }
    hideSuggestions();
    saveRecentSearch(q);
    currentSearchQuery = q;
    nextSearchToken = "";
    ytTab = "search";
    ytStatus.innerHTML = "Đang tìm kiếm trên YouTube...";
    var qs = "q=" + encodeURIComponent(q)
      + "&sort=" + encodeURIComponent(ytSortSel.value || "relevance")
      + "&dur=" + encodeURIComponent(ytDurSel.value || "any")
      + "&when=" + encodeURIComponent(ytWhenSel.value || "any");
    xhrJson("GET", "/api/yt/search?" + qs, null, 25000, function (err, data) {
      if (err) {
        ytStatus.innerHTML = "Lỗi tìm kiếm: " + err;
        return;
      }
      lastSearchItems = (data && data.items) ? data.items : [];
      nextSearchToken = (data && data.next_token) ? data.next_token : "";
      renderYtTab();
      ytStatus.innerHTML = "Tìm thấy " + lastSearchItems.length + " kết quả. Chạm để phát.";
    });
  }

  function loadMoreYoutube() {
    if (!nextSearchToken) { return; }
    var tok = nextSearchToken;
    ytMoreBtn.disabled = true;
    ytMoreBtn.innerHTML = "Đang tải thêm...";
    xhrJson("GET", "/api/yt/search?token=" + encodeURIComponent(tok), null, 20000, function (err, data) {
      ytMoreBtn.disabled = false;
      ytMoreBtn.innerHTML = "Tải thêm kết quả";
      if (err || !data) {
        ytStatus.innerHTML = "Lỗi tải thêm: " + (err || "Không xác định");
        return;
      }
      var extra = data.items || [];
      var i;
      for (i = 0; i < extra.length; i += 1) {
        if (findYtIdx(lastSearchItems, extra[i].id) === -1) {
          lastSearchItems.push(extra[i]);
        }
      }
      nextSearchToken = data.next_token || "";
      renderYtTab();
      ytStatus.innerHTML = "Đang hiển thị " + lastSearchItems.length + " kết quả.";
    });
  }

  /* Native 60fps Reader */
  function applyReaderAppearance() {
    readerContent.style.fontSize = readerFontSize + "px";
    rdThemeBtn.innerHTML = readerPaper ? "Tối" : "Giấy";
    if (currentView === "reader") {
      views.reader.className = readerPaper ? "view active view-paper" : "view active";
    }
  }

  function loadReaderUrl(url, pushHistory) {
    var target = trimStr(url);
    if (!target) {
      return;
    }
    if (pushHistory && readerCurrentUrl && readerCurrentUrl !== target) {
      readerHistory.push(readerCurrentUrl);
    }
    showView("reader");
    applyReaderAppearance();
    if (document.activeElement !== rdUrlInput) {
      rdUrlInput.value = target;
    }
    readerStatus.innerHTML = "Đang tải trang...";
    clearNode(readerContent);

    xhrJson("GET", "/api/reader/fetch?url=" + encodeURIComponent(target), null, 25000, function (err, data) {
      if (err || !data) {
        readerStatus.innerHTML = "Lỗi tải trang: " + (err || "Không xác định");
        return;
      }
      readerCurrentUrl = data.url || target;
      if (document.activeElement !== rdUrlInput) {
        rdUrlInput.value = readerCurrentUrl;
      }
      readerStatus.innerHTML = readerCurrentUrl;

      if (data.title) {
        readerContent.appendChild(createEl("h1", "rd-title", data.title));
      }
      if (data.links && data.links.length > 0) {
        var linksBox = createEl("div", "rd-links");
        linksBox.appendChild(createEl("div", "rd-links-hdr", "Tin tức & Liên kết nhanh"));
        var i;
        for (i = 0; i < data.links.length; i += 1) {
          var lnk = data.links[i];
          var a = createEl("a", "rd-link-item", lnk.text || lnk.url);
          a.href = "#";
          a.setAttribute("data-reader-url", lnk.url);
          linksBox.appendChild(a);
        }
        readerContent.appendChild(linksBox);
      }
      var art = createEl("div", "rd-article");
      art.innerHTML = data.html || "";
      readerContent.appendChild(art);
      readerScroll.scrollTop = 0;
    });
  }

  /* Remote Chrome */
  function stopSeqPolling() {
    chromeActive = false;
    pollEpoch += 1;
    frameLoading = false;
    if (seqTimer) {
      clearTimeout(seqTimer);
      seqTimer = null;
    }
  }

  function scheduleNextSeq(delayMs) {
    if (!chromeActive || currentView !== "chrome") {
      return;
    }
    if (seqTimer) {
      clearTimeout(seqTimer);
    }
    seqTimer = setTimeout(pollSeq, delayMs);
  }

  function syncRemoteSize(data) {
    if (data && data.width && data.height) {
      remoteWidth = data.width;
      remoteHeight = data.height;
      if (remoteCanvas.width !== data.width || remoteCanvas.height !== data.height) {
        remoteCanvas.width = data.width;
        remoteCanvas.height = data.height;
      }
    }
    if (data && data.url && document.activeElement !== chUrlInput) {
      chUrlInput.value = data.url;
    }
  }

  function loadFrame(targetSeq, myEpoch) {
    frameLoading = true;
    var img = new Image();
    img.onload = function () {
      if (chromeActive && currentView === "chrome" && myEpoch === pollEpoch) {
        remoteCtx.drawImage(img, 0, 0, remoteCanvas.width, remoteCanvas.height);
        lastRenderedSeq = targetSeq;
        chromeStatus.style.display = "none";
      }
      frameLoading = false;
      img.onload = null;
      img.onerror = null;
      img.src = "";
    };
    img.onerror = function () {
      frameLoading = false;
      img.onload = null;
      img.onerror = null;
      img.src = "";
    };
    img.src = "/api/browser/frame.jpg?s=" + targetSeq;
  }

  function pollSeq() {
    if (!chromeActive || currentView !== "chrome") {
      return;
    }
    var myEpoch = pollEpoch;
    xhrJson("GET", "/api/browser/seq", null, 4000, function (err, data) {
      if (!chromeActive || currentView !== "chrome" || myEpoch !== pollEpoch) {
        return;
      }
      if (!err && data) {
        syncRemoteSize(data);
        if (data.seq > 0 && data.seq !== lastRenderedSeq && !frameLoading) {
          loadFrame(data.seq, myEpoch);
        }
      }
      scheduleNextSeq(350);
    });
  }

  function startSeqPolling() {
    stopSeqPolling();
    chromeActive = true;
    pollSeq();
  }

  function openRemoteUrl(url) {
    showView("chrome");
    chromeOpened = true;
    lastRenderedSeq = 0;
    chromeStatus.style.display = "block";
    chromeStatus.innerHTML = "Đang mở trang trên Chrome PC...";
    if (url && document.activeElement !== chUrlInput) {
      chUrlInput.value = url;
    }
    xhrJson("POST", "/api/browser/open", { url: url || "" }, 20000, function (err, data) {
      if (err) {
        chromeStatus.style.display = "block";
        chromeStatus.innerHTML = "Lỗi mở Chrome: " + err;
        return;
      }
      syncRemoteSize(data);
      if (currentView === "chrome") {
        startSeqPolling();
      }
    });
  }

  function resumeOrOpenChrome() {
    if (!chromeOpened) {
      openRemoteUrl("https://www.google.com");
      return;
    }
    showView("chrome");
    xhrJson("GET", "/api/browser/state", null, 5000, function (err, data) {
      if (!err && data && data.running) {
        syncRemoteSize(data);
        startSeqPolling();
      } else {
        openRemoteUrl(chUrlInput.value || "https://www.google.com");
      }
    });
  }

  function sendBrowserInput(payload) {
    xhrJson("POST", "/api/browser/input", payload, 8000, function (err, data) {
      if (!err && data) {
        if (data.url && document.activeElement !== chUrlInput) {
          chUrlInput.value = data.url;
        }
        if (chromeActive && currentView === "chrome") {
          scheduleNextSeq(80);
        }
      }
    });
  }

  function clampDim(v) {
    if (v < 320) { return 320; }
    if (v > 1440) { return 1440; }
    return v;
  }

  function fitOrientation() {
    var w = clampDim(chromeViewport.clientWidth || window.innerWidth || 800);
    var h = clampDim(chromeViewport.clientHeight || (window.innerHeight - 111) || 520);
    remoteWidth = w;
    remoteHeight = h;
    if (remoteCanvas.width !== w || remoteCanvas.height !== h) {
      remoteCanvas.width = w;
      remoteCanvas.height = h;
    }
    sendBrowserInput({ type: "resize", width: w, height: h });
  }

  function showTapDot(clientX, clientY) {
    var vpRect = chromeViewport.getBoundingClientRect();
    tapDot.style.left = Math.round(clientX - vpRect.left) + "px";
    tapDot.style.top = Math.round(clientY - vpRect.top) + "px";
    tapDot.style.display = "block";
    if (tapDotTimer) {
      clearTimeout(tapDotTimer);
    }
    tapDotTimer = setTimeout(function () {
      tapDot.style.display = "none";
      tapDotTimer = null;
    }, 250);
  }

  function mapCoords(clientX, clientY) {
    var rect = remoteCanvas.getBoundingClientRect();
    var rw = rect.width || (rect.right - rect.left) || 1;
    var rh = rect.height || (rect.bottom - rect.top) || 1;
    var rx = Math.round(((clientX - rect.left) / rw) * remoteWidth);
    var ry = Math.round(((clientY - rect.top) / rh) * remoteHeight);
    if (rx < 0) { rx = 0; }
    if (ry < 0) { ry = 0; }
    if (rx > remoteWidth) { rx = remoteWidth; }
    if (ry > remoteHeight) { ry = remoteHeight; }
    return { x: rx, y: ry };
  }

  /* Notes App */
  function saveNotesStorage() {
    lsSet("hub_notes_v1", notesList);
    ntSaveStatus.innerHTML = "Đã lưu";
  }

  function findActiveNote() {
    var i;
    for (i = 0; i < notesList.length; i += 1) {
      if (notesList[i].id === activeNoteId) {
        return notesList[i];
      }
    }
    return null;
  }

  function renderNotesList() {
    clearNode(notesListEl);
    var i;
    for (i = 0; i < notesList.length; i += 1) {
      (function (note) {
        var btn = createEl("button", note.id === activeNoteId ? "nt-item active" : "nt-item");
        btn.type = "button";
        btn.appendChild(createEl("div", "nt-item-title", note.title || "Ghi chú mới"));
        btn.appendChild(createEl("div", "nt-item-date", note.updated || ""));
        btn.onclick = function () {
          selectNote(note.id);
        };
        notesListEl.appendChild(btn);
      })(notesList[i]);
    }
  }

  function selectNote(id) {
    activeNoteId = id;
    var note = findActiveNote();
    if (note) {
      noteTitleInput.value = note.title || "";
      noteBodyInput.value = note.body || "";
    } else {
      noteTitleInput.value = "";
      noteBodyInput.value = "";
    }
    renderNotesList();
  }

  function createNewNote() {
    var d = new Date();
    var note = {
      id: "n_" + d.getTime(),
      title: "",
      body: "",
      updated: pad2(d.getHours()) + ":" + pad2(d.getMinutes()) + " " + pad2(d.getDate()) + "/" + pad2(d.getMonth() + 1)
    };
    notesList.unshift(note);
    saveNotesStorage();
    selectNote(note.id);
  }

  function initNotesView() {
    notesList = lsGet("hub_notes_v1", []);
    if (!notesList.length) {
      createNewNote();
    } else {
      if (!findActiveNote()) {
        activeNoteId = notesList[0].id;
      }
      selectNote(activeNoteId);
    }
  }

  function onNoteEdited() {
    var note = findActiveNote();
    if (!note) {
      return;
    }
    var d = new Date();
    note.title = noteTitleInput.value;
    note.body = noteBodyInput.value;
    note.updated = pad2(d.getHours()) + ":" + pad2(d.getMinutes()) + " " + pad2(d.getDate()) + "/" + pad2(d.getMonth() + 1);
    saveNotesStorage();
    renderNotesList();
  }

  /* Bind Events */
  var pinKeys = document.getElementsByClassName("pin-key");
  var idx;
  for (idx = 0; idx < pinKeys.length; idx += 1) {
    (function (btn) {
      var k = btn.getAttribute("data-key");
      if (k !== null) {
        btn.onclick = function () {
          if (pinValue.length < 16) {
            pinValue += k;
            renderPinDisplay();
          }
        };
      }
    })(pinKeys[idx]);
  }
  document.getElementById("pin-bs-btn").onclick = function () {
    if (pinValue.length > 0) {
      pinValue = pinValue.slice(0, pinValue.length - 1);
      renderPinDisplay();
    }
  };
  document.getElementById("pin-go-btn").onclick = submitPin;

  var tiles = document.getElementsByClassName("app-tile");
  for (idx = 0; idx < tiles.length; idx += 1) {
    tiles[idx].onclick = function () {
      var action = this.getAttribute("data-action");
      var url = this.getAttribute("data-url");
      if (action === "youtube") {
        showView("youtube");
      } else if (action === "reader") {
        loadReaderUrl(url || "https://vnexpress.net", true);
      } else if (action === "notes") {
        showView("notes");
      } else if (action === "clock") {
        showView("clock");
      } else {
        openRemoteUrl(url || "https://www.google.com");
      }
    };
  }

  document.getElementById("dock-home").onclick = function () { showView("home"); };
  document.getElementById("dock-yt").onclick = function () { showView("youtube"); };
  document.getElementById("dock-reader").onclick = function () {
    if (readerCurrentUrl) {
      showView("reader");
      applyReaderAppearance();
    } else {
      loadReaderUrl("https://vnexpress.net", true);
    }
  };
  document.getElementById("dock-chrome").onclick = function () { resumeOrOpenChrome(); };
  document.getElementById("dock-clock").onclick = function () { showView("clock"); };

  document.getElementById("yt-home-btn").onclick = function () { showView("home"); };
  document.getElementById("yt-search-form").onsubmit = function (e) {
    if (e && e.preventDefault) { e.preventDefault(); }
    searchYoutube();
    return false;
  };
  ytQualityBtn.onclick = function () {
    var nextIdx = (ytQualities.indexOf(ytQuality) + 1) % ytQualities.length;
    ytQuality = ytQualities[nextIdx];
    ytQualityBtn.innerHTML = ytQualityLabels[ytQuality];
  };
  ytSbBtn.onclick = function () {
    skipAdsEnabled = !skipAdsEnabled;
    ytSbBtn.innerHTML = skipAdsEnabled ? "Bỏ QC: BẬT" : "Bỏ QC: TẮT";
    ytSbBtn.className = skipAdsEnabled ? "btn btn-on" : "btn";
  };
  document.getElementById("yt-cookies-btn").onclick = function () {
    showView("cookies");
  };
  ytAutoBtn.onclick = function () {
    autoplayEnabled = !autoplayEnabled;
    ytAutoBtn.innerHTML = autoplayEnabled ? "Tự phát: BẬT" : "Tự phát: TẮT";
    ytAutoBtn.className = autoplayEnabled ? "btn btn-on" : "btn";
  };
  ytSpeedBtn.onclick = function () {
    ytSpeedIdx = (ytSpeedIdx + 1) % ytSpeeds.length;
    var sp = ytSpeeds[ytSpeedIdx];
    ytSpeedBtn.innerHTML = sp + "x";
    try { ytVideo.playbackRate = sp; } catch (e) {}
  };
  ytFavBtn.onclick = toggleFavorite;

  var seekBtns = document.getElementsByClassName("yt-seek-btn");
  for (idx = 0; idx < seekBtns.length; idx += 1) {
    seekBtns[idx].onclick = function () {
      var delta = parseInt(this.getAttribute("data-seek"), 10) || 0;
      var absNow = streamOffsetSec + (ytVideo.currentTime || 0);
      seekToAbs(absNow + delta);
    };
  }

  ytSeekBar.oninput = function () {
    ytScrubbing = true;
    ytCurTime.innerHTML = formatSec(parseFloat(ytSeekBar.value) || 0);
  };
  ytSeekBar.onchange = function () {
    ytScrubbing = false;
    seekToAbs(parseFloat(ytSeekBar.value) || 0);
  };
  ytSeekBar.onblur = function () { ytScrubbing = false; };

  ytPlayBtn.onclick = function () {
    try { ytVideo.play(); } catch (e) {}
  };

  ytVideo.addEventListener("loadedmetadata", function () {
    try { ytVideo.playbackRate = ytSpeeds[ytSpeedIdx]; } catch (e) {}
  }, false);

  ytVideo.addEventListener("playing", function () {
    ytPlayBtn.style.display = "none";
    try { ytVideo.playbackRate = ytSpeeds[ytSpeedIdx]; } catch (e) {}
    ytStatus.innerHTML = "Đang phát (" + ytQualityLabels[ytQuality] + ", " + ytMode + ")";
  }, false);

  ytVideo.addEventListener("waiting", function () {
    ytStatus.innerHTML = "Đang tải đệm video...";
  }, false);

  ytVideo.addEventListener("error", function () {
    var code = (ytVideo.error && ytVideo.error.code) ? ytVideo.error.code : "unknown";
    ytStatus.innerHTML = "Lỗi phát video (mã " + code + ")";
  }, false);

  ytVideo.addEventListener("timeupdate", function () {
    var absTime = streamOffsetSec + (ytVideo.currentTime || 0);
    if (totalDurationSec <= 0 && ytVideo.duration && isFinite(ytVideo.duration)) {
      totalDurationSec = Math.round(streamOffsetSec + ytVideo.duration);
      ytTotTime.innerHTML = formatSec(totalDurationSec);
      ytSeekBar.max = totalDurationSec;
    }
    if (!ytScrubbing) {
      ytCurTime.innerHTML = formatSec(absTime);
      if (totalDurationSec > 0) {
        ytSeekBar.value = Math.min(totalDurationSec, Math.floor(absTime));
      }
    }
    if (skipAdsEnabled && sponsorSegments.length > 0) {
      var si;
      for (si = 0; si < sponsorSegments.length; si += 1) {
        var seg = sponsorSegments[si];
        var segKey = seg.start + "_" + seg.end;
        if (absTime >= seg.start && absTime < seg.end - 0.5 && lastSkippedKey !== segKey) {
          lastSkippedKey = segKey;
          ytStatus.innerHTML = "Đã tự bỏ qua quảng cáo (" + Math.round(seg.end - seg.start) + "s)";
          seekToAbs(seg.end);
          break;
        }
      }
    }
  }, false);

  ytVideo.addEventListener("ended", function () {
    if (!autoplayEnabled) {
      return;
    }
    if (ytQueue.length > 0) {
      var nextQueued = ytQueue.shift();
      updateQueueBadge();
      if (ytTab === "queue") { renderYtTab(); }
      prepareVideo(nextQueued.id, nextQueued.title, 0, nextQueued);
      return;
    }
    if (relatedItems.length > 0) {
      var histIds = lsGet("hub_yt_hist", []);
      var ri;
      for (ri = 0; ri < relatedItems.length; ri += 1) {
        if (relatedItems[ri].id !== currentYtId && findYtIdx(histIds.slice(0, 5), relatedItems[ri].id) === -1) {
          prepareVideo(relatedItems[ri].id, relatedItems[ri].title, 0, relatedItems[ri]);
          return;
        }
      }
      if (relatedItems[0].id !== currentYtId) {
        prepareVideo(relatedItems[0].id, relatedItems[0].title, 0, relatedItems[0]);
        return;
      }
    }
    var curIdx = findYtIdx(lastSearchItems, currentYtId);
    if (curIdx !== -1 && curIdx + 1 < lastSearchItems.length) {
      var nextItem = lastSearchItems[curIdx + 1];
      prepareVideo(nextItem.id, nextItem.title, 0, nextItem);
    }
  }, false);

  ytQuery.onfocus = function () {
    if (!trimStr(ytQuery.value)) {
      renderSuggestions(lsGet("hub_yt_searches", []), true);
    }
  };
  ytQuery.oninput = function () {
    if (suggestTimer) { clearTimeout(suggestTimer); }
    suggestTimer = setTimeout(function () {
      fetchSuggestions(ytQuery.value);
    }, 220);
  };
  ytQuery.onblur = function () {
    setTimeout(hideSuggestions, 220);
  };

  ytSortSel.onchange = function () { if (currentSearchQuery) { ytQuery.value = currentSearchQuery; searchYoutube(); } };
  ytDurSel.onchange = function () { if (currentSearchQuery) { ytQuery.value = currentSearchQuery; searchYoutube(); } };
  ytWhenSel.onchange = function () { if (currentSearchQuery) { ytQuery.value = currentSearchQuery; searchYoutube(); } };
  ytMoreBtn.onclick = loadMoreYoutube;

  ytChannelBtn.onclick = function () {
    var ch = ytChannelBtn.getAttribute("data-channel");
    if (ch) {
      ytQuery.value = ch;
      searchYoutube();
    }
  };
  ytDescBtn.onclick = function () {
    var open = ytDescEl.style.display === "block";
    ytDescEl.style.display = open ? "none" : "block";
    ytDescBtn.innerHTML = open ? "Xem mô tả" : "Thu gọn mô tả";
  };

  var ytTabBtns = document.getElementsByClassName("yt-tab-btn");
  for (idx = 0; idx < ytTabBtns.length; idx += 1) {
    ytTabBtns[idx].onclick = function () {
      ytTab = this.getAttribute("data-tab") || "feed";
      renderYtTab();
    };
  }

  var ytChips = document.getElementsByClassName("yt-chip");
  for (idx = 0; idx < ytChips.length; idx += 1) {
    if (ytChips[idx].className.indexOf("rd-chip") === -1) {
      ytChips[idx].onclick = function () {
        if (this.getAttribute("data-feed") === "1") {
          loadHomeFeed();
          return;
        }
        ytQuery.value = this.getAttribute("data-q") || this.innerHTML;
        searchYoutube();
      };
    }
  }

  /* Reader Events */
  document.getElementById("rd-home-btn").onclick = function () { showView("home"); };
  document.getElementById("rd-back-btn").onclick = function () {
    if (readerHistory.length > 0) {
      loadReaderUrl(readerHistory.pop(), false);
    }
  };
  document.getElementById("rd-url-form").onsubmit = function (e) {
    if (e && e.preventDefault) { e.preventDefault(); }
    loadReaderUrl(rdUrlInput.value, true);
    return false;
  };
  document.getElementById("rd-font-dec").onclick = function () {
    readerFontSize = Math.max(13, readerFontSize - 2);
    applyReaderAppearance();
  };
  document.getElementById("rd-font-inc").onclick = function () {
    readerFontSize = Math.min(28, readerFontSize + 2);
    applyReaderAppearance();
  };
  rdThemeBtn.onclick = function () {
    readerPaper = !readerPaper;
    applyReaderAppearance();
  };

  var rdChips = document.getElementsByClassName("rd-chip");
  for (idx = 0; idx < rdChips.length; idx += 1) {
    rdChips[idx].onclick = function () {
      loadReaderUrl(this.getAttribute("data-url"), true);
    };
  }

  readerContent.onclick = function (e) {
    var ev = e || window.event;
    var node = ev.target || ev.srcElement;
    while (node && node !== readerContent) {
      if (node.getAttribute) {
        var rUrl = node.getAttribute("data-reader-url");
        if (rUrl) {
          if (ev.preventDefault) { ev.preventDefault(); }
          loadReaderUrl(rUrl, true);
          return false;
        }
      }
      node = node.parentNode;
    }
    return true;
  };

  /* Chrome Events */
  document.getElementById("ch-home-btn").onclick = function () { showView("home"); };
  document.getElementById("ch-back-btn").onclick = function () {
    sendBrowserInput({ type: "nav", action: "back" });
  };
  document.getElementById("ch-fwd-btn").onclick = function () {
    sendBrowserInput({ type: "nav", action: "forward" });
  };
  document.getElementById("ch-reload-btn").onclick = function () {
    sendBrowserInput({ type: "nav", action: "reload" });
  };
  document.getElementById("ch-url-form").onsubmit = function (e) {
    if (e && e.preventDefault) { e.preventDefault(); }
    openRemoteUrl(trimStr(chUrlInput.value));
    return false;
  };
  document.getElementById("ch-kb-btn").onclick = function () {
    kbVisible = !kbVisible;
    kbBar.style.display = kbVisible ? "block" : "none";
    chromeViewport.className = kbVisible ? "chrome-viewport with-kb" : "chrome-viewport";
    if (kbVisible) { kbInput.focus(); }
  };
  document.getElementById("ch-up-btn").onclick = function () {
    sendBrowserInput({ type: "scroll", x: Math.round(remoteWidth / 2), y: Math.round(remoteHeight / 2), dy: -350 });
  };
  document.getElementById("ch-down-btn").onclick = function () {
    sendBrowserInput({ type: "scroll", x: Math.round(remoteWidth / 2), y: Math.round(remoteHeight / 2), dy: 350 });
  };
  document.getElementById("ch-fit-btn").onclick = fitOrientation;
  document.getElementById("ch-stop-btn").onclick = function () {
    stopSeqPolling();
    chromeOpened = false;
    lastRenderedSeq = 0;
    remoteCtx.clearRect(0, 0, remoteCanvas.width, remoteCanvas.height);
    chromeStatus.style.display = "block";
    chromeStatus.innerHTML = "Đã dừng Chrome.";
    xhrJson("POST", "/api/browser/stop", {}, 5000, function () {});
    showView("home");
  };

  document.getElementById("kb-form").onsubmit = function (e) {
    if (e && e.preventDefault) { e.preventDefault(); }
    var txt = kbInput.value;
    if (txt) {
      sendBrowserInput({ type: "text", text: txt, enter: false });
      kbInput.value = "";
    }
    return false;
  };
  document.getElementById("kb-enter-btn").onclick = function () {
    var txt = kbInput.value;
    if (txt) {
      sendBrowserInput({ type: "text", text: txt, enter: true });
      kbInput.value = "";
    } else {
      sendBrowserInput({ type: "key", key: "Enter" });
    }
  };
  document.getElementById("kb-bs-btn").onclick = function () {
    sendBrowserInput({ type: "key", key: "Backspace" });
  };

  remoteCanvas.addEventListener("touchstart", function (e) {
    if (!e.touches || !e.touches.length) { return; }
    touchStartX = e.touches[0].clientX;
    touchStartY = e.touches[0].clientY;
  }, false);

  remoteCanvas.addEventListener("touchmove", function (e) {
    if (e && e.preventDefault) { e.preventDefault(); }
  }, false);

  remoteCanvas.addEventListener("touchend", function (e) {
    if (e && e.preventDefault) { e.preventDefault(); }
    lastTouchEnd = new Date().getTime();
    var t = (e.changedTouches && e.changedTouches.length) ? e.changedTouches[0] : null;
    if (!t) { return; }
    var dy = t.clientY - touchStartY;
    var pt = mapCoords(touchStartX, touchStartY);
    showTapDot(touchStartX, touchStartY);
    if (Math.abs(dy) > 22) {
      sendBrowserInput({ type: "scroll", x: pt.x, y: pt.y, dy: -dy * 2 });
    } else {
      sendBrowserInput({ type: "click", x: pt.x, y: pt.y });
    }
  }, false);

  remoteCanvas.addEventListener("click", function (e) {
    if (new Date().getTime() - lastTouchEnd < 600) {
      return;
    }
    var pt = mapCoords(e.clientX, e.clientY);
    showTapDot(e.clientX, e.clientY);
    sendBrowserInput({ type: "click", x: pt.x, y: pt.y });
  }, false);

  /* Notes Events */
  document.getElementById("nt-home-btn").onclick = function () { showView("home"); };
  document.getElementById("nt-new-btn").onclick = createNewNote;
  document.getElementById("nt-del-btn").onclick = function () {
    var i;
    for (i = 0; i < notesList.length; i += 1) {
      if (notesList[i].id === activeNoteId) {
        notesList.splice(i, 1);
        break;
      }
    }
    if (!notesList.length) {
      createNewNote();
    } else {
      saveNotesStorage();
      selectNote(notesList[0].id);
    }
  };
  noteTitleInput.oninput = onNoteEdited;
  noteTitleInput.onblur = onNoteEdited;
  noteBodyInput.oninput = onNoteEdited;
  noteBodyInput.onblur = onNoteEdited;

  /* StandBy Desk Clock Events */
  document.getElementById("ck-home-btn").onclick = function () { showView("home"); };
  ckPomoToggle.onclick = function () {
    if (pomoRemaining === 0) {
      pomoRemaining = 1500;
    }
    pomoRunning = !pomoRunning;
    ckPomoToggle.innerHTML = pomoRunning ? "Tạm dừng" : "Bắt đầu";
    ckPomoStatus.innerHTML = pomoRunning ? "Đang tập trung..." : "";
    updateDeskClock();
  };
  document.getElementById("ck-pomo-reset").onclick = function () {
    pomoRunning = false;
    pomoRemaining = 1500;
    ckPomoToggle.innerHTML = "Bắt đầu";
    ckPomoStatus.innerHTML = "";
    updateDeskClock();
  };

  /* Cookies Settings Events */
  document.getElementById("ck2-home-btn").onclick = function () { showView("home"); };
  document.getElementById("ck2-yt-btn").onclick = function () { showView("youtube"); };
  ck2File.onchange = function () {
    var f = ck2File.files && ck2File.files[0];
    if (!f || !window.FileReader) { return; }
    var reader = new FileReader();
    reader.onload = function (ev) {
      ck2Text.value = (ev && ev.target && ev.target.result) ? ev.target.result : "";
      ck2Status.innerHTML = "Đã đọc file " + f.name + ". Bấm 'Lưu & Dùng ngay' để kích hoạt.";
    };
    reader.readAsText(f);
  };
  document.getElementById("ck2-save-btn").onclick = function () {
    var raw = trimStr(ck2Text.value);
    if (!raw) {
      ck2Status.innerHTML = "Hãy chọn file cookies.txt hoặc dán nội dung vào ô trên.";
      return;
    }
    ck2Status.innerHTML = "Đang lưu cookies...";
    xhrJson("POST", "/api/yt/cookies", { text: raw }, 12000, function (err, data) {
      if (err || !data) {
        ck2Status.innerHTML = "Lỗi lưu cookies: " + (err || "Không xác định");
        return;
      }
      ck2Status.innerHTML = "Đã lưu & kích hoạt " + (data.lines || 0) + " dòng cookies! Có thể quay lại YouTube phát video ngay.";
      if (data.base64) {
        ck2B64.value = data.base64;
        ck2B64Wrap.style.display = "block";
      }
    });
  };
  document.getElementById("ck2-clear-btn").onclick = function () {
    xhrJson("POST", "/api/yt/cookies/clear", {}, 8000, function (err) {
      if (err) {
        ck2Status.innerHTML = "Lỗi xóa cookies: " + err;
        return;
      }
      ck2Text.value = "";
      ck2B64.value = "";
      ck2B64Wrap.style.display = "none";
      ck2Status.innerHTML = "Đã xóa Cookies YouTube.";
    });
  };
  ck2CopyBtn.onclick = function () {
    ck2B64.focus();
    ck2B64.select();
    try {
      document.execCommand("copy");
      ck2CopyBtn.innerHTML = "Đã copy!";
      setTimeout(function () { ck2CopyBtn.innerHTML = "Copy YT_COOKIES_B64"; }, 1500);
    } catch (e) {}
  };

  /* Startup */
  updateClock();
  setInterval(updateClock, 15000);
  checkAuthStatus();
  setInterval(function () {
    if (currentView === "home" && pinOverlay.style.display === "none") {
      pollHealth();
    }
  }, 30000);
})();
