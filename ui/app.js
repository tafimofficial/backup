(function () {
  var TOKEN = window.__VAULT_TOKEN__ || "";
  var state = {
    tab: "channels",
    dialogs: [],
    chatKindFilter: "all",
    chatSearch: "",
    selectedPeerId: null,
    selectedPeerTitle: "",
    mediaFilter: "media",
    mediaItems: [],
    nextOffsetId: 0,
    hasMore: false,
    loadingMedia: false,
    settings: null,
    auth: null,
    lightboxItem: null,
    lightboxList: [],
    lightboxIdx: -1
  };

  function el(id) { return document.getElementById(id); }

  function showToast(msg, type) {
    var t = el("toast");
    t.textContent = msg;
    t.className = "toast " + (type || "");
    clearTimeout(window.__toastTimer);
    window.__toastTimer = setTimeout(function () {
      t.className = "toast hidden";
    }, 3200);
  }

  function api(path, opts) {
    opts = opts || {};
    var headers = opts.headers || {};
    headers["X-Vault-Token"] = TOKEN;
    if (opts.json !== undefined) {
      headers["Content-Type"] = "application/json";
      opts.body = JSON.stringify(opts.json);
    }
    opts.headers = headers;
    return fetch(path, opts).then(function (res) {
      return res.json().then(function (data) {
        if (!res.ok || data.ok === false) {
          throw new Error(data.error || ("HTTP " + res.status));
        }
        return data;
      });
    });
  }

  function fmtBytes(b) {
    if (!b || b <= 0) return "0 B";
    var units = ["B", "KB", "MB", "GB"];
    var i = 0;
    var val = b;
    while (val >= 1024 && i < units.length - 1) {
      val /= 1024;
      i++;
    }
    return (i === 0 ? val : val.toFixed(1)) + " " + units[i];
  }

  function fmtDur(s) {
    if (!s || s <= 0) return "";
    var sec = Math.round(s);
    var m = Math.floor(sec / 60);
    var rem = sec % 60;
    return (m < 10 ? "0" : "") + m + ":" + (rem < 10 ? "0" : "") + rem;
  }

  function avatarColor(id) {
    var colors = ["#2563eb", "#0891b2", "#7c3aed", "#db2777", "#059669", "#d97706"];
    return colors[Math.abs(id || 0) % colors.length];
  }

  function initials(title) {
    var parts = (title || "?").trim().split(/\s+/);
    if (parts.length >= 2) return (parts[0][0] + parts[1][0]).toUpperCase();
    return (title || "?").slice(0, 2).toUpperCase();
  }

  function thumbUrl(peerId, msgId) {
    return "/api/media/" + peerId + "/" + msgId + "/thumb?token=" + encodeURIComponent(TOKEN);
  }

  function streamUrl(peerId, msgId) {
    return "/api/media/" + peerId + "/" + msgId + "/stream?token=" + encodeURIComponent(TOKEN);
  }

  // ---- AUTH & INIT ----
  function refreshAuth() {
    return api("/api/settings").then(function (sdata) {
      state.settings = sdata.settings;
      fillSettingsForm(sdata);
      return api("/api/auth/status");
    }).then(function (adata) {
      state.auth = adata.auth;
      renderAuthOrApp();
    }).catch(function (err) {
      el("auth-screen").classList.remove("hidden");
      showToast(err.message, "err");
    });
  }

  function renderAuthOrApp() {
    var auth = state.auth;
    if (!auth) return;
    if (auth.state === "authorized") {
      el("auth-screen").classList.add("hidden");
      el("app-shell").classList.remove("hidden");
      if (auth.user) {
        var full = (auth.user.first_name + " " + auth.user.last_name).trim() || "Telegram User";
        el("set-user-name").textContent = full;
        el("set-user-meta").textContent = (auth.user.username ? "@" + auth.user.username + " • " : "") + (auth.user.phone || "");
        el("btn-logout").textContent = "Log Out";
        el("btn-logout").className = "btn danger sm";
      }
      loadDialogs(false);
      refreshBackupStatus();
      if (!window.__backupPoller) {
        window.__backupPoller = setInterval(function () {
          if (state.tab === "backup") refreshBackupStatus(true);
        }, 4000);
      }
      return;
    }

    el("app-shell").classList.add("hidden");
    el("auth-screen").classList.remove("hidden");
    el("btn-logout").textContent = "Back to Login";
    el("btn-logout").className = "btn ghost sm";
    el("set-user-name").textContent = "Not Signed In";
    el("set-user-meta").textContent = "Tap Back to Login after saving credentials";

    var cfg = state.settings || {};
    if (cfg.api_id && cfg.api_id > 0) {
      el("login-api-id").value = cfg.api_id;
      el("login-api-hash").value = cfg.api_hash || "";
      el("api-status-badge").textContent = "Configured";
      el("api-status-badge").className = "badge ok";
      el("api-fields").classList.add("hidden");
    } else {
      el("api-status-badge").textContent = "Required";
      el("api-status-badge").className = "badge warn";
      el("api-fields").classList.remove("hidden");
    }

    el("auth-step-phone").classList.add("hidden");
    el("auth-step-otp").classList.add("hidden");
    el("auth-step-2fa").classList.add("hidden");
    el("step-pill-phone").classList.remove("active");
    el("step-pill-otp").classList.remove("active");
    el("step-pill-2fa").classList.remove("active");

    if (auth.state === "awaiting_code") {
      el("auth-step-otp").classList.remove("hidden");
      el("step-pill-otp").classList.add("active");
      el("otp-phone-label").textContent = auth.phone || "";
    } else if (auth.state === "awaiting_2fa") {
      el("auth-step-2fa").classList.remove("hidden");
      el("step-pill-2fa").classList.add("active");
      el("twofa-hint-label").textContent = auth.hint ? ("Hint: " + auth.hint) : "";
    } else {
      el("auth-step-phone").classList.remove("hidden");
      el("step-pill-phone").classList.add("active");
    }
  }

  el("toggle-api-box").onclick = function () {
    el("api-fields").classList.toggle("hidden");
  };

  el("btn-request-code").onclick = function () {
    var apiId = parseInt(el("login-api-id").value, 10) || 0;
    var apiHash = el("login-api-hash").value.trim();
    var phone = el("login-phone").value.trim();
    if (!apiId || !apiHash) {
      el("api-fields").classList.remove("hidden");
      showToast("Enter Telegram API ID and API Hash", "err");
      return;
    }
    if (!phone) {
      showToast("Enter phone number with country code", "err");
      return;
    }
    el("btn-request-code").disabled = true;
    api("/api/auth/request_code", {
      method: "POST",
      json: { phone: phone, api_id: apiId, api_hash: apiHash }
    }).then(function (data) {
      state.auth = data.auth;
      showToast("OTP requested!", "ok");
      renderAuthOrApp();
    }).catch(function (err) {
      showToast(err.message, "err");
    }).finally(function () {
      el("btn-request-code").disabled = false;
    });
  };

  el("btn-submit-otp").onclick = function () {
    var code = el("login-otp").value.trim();
    if (!code) return showToast("Enter OTP code", "err");
    el("btn-submit-otp").disabled = true;
    api("/api/auth/submit_code", {
      method: "POST",
      json: { code: code }
    }).then(function (data) {
      state.auth = data.auth;
      el("login-otp").value = "";
      renderAuthOrApp();
    }).catch(function (err) {
      showToast(err.message, "err");
    }).finally(function () {
      el("btn-submit-otp").disabled = false;
    });
  };

  el("btn-submit-2fa").onclick = function () {
    var pw = el("login-2fa").value;
    if (!pw) return showToast("Enter 2FA password", "err");
    el("btn-submit-2fa").disabled = true;
    api("/api/auth/submit_password", {
      method: "POST",
      json: { password: pw }
    }).then(function (data) {
      state.auth = data.auth;
      el("login-2fa").value = "";
      renderAuthOrApp();
    }).catch(function (err) {
      showToast(err.message, "err");
    }).finally(function () {
      el("btn-submit-2fa").disabled = false;
    });
  };

  function cancelPending() {
    api("/api/auth/cancel", { method: "POST" }).then(refreshAuth);
  }
  el("btn-cancel-otp").onclick = cancelPending;
  el("btn-cancel-2fa").onclick = cancelPending;

  el("toggle-2fa-vis").onclick = function () {
    var inp = el("login-2fa");
    inp.type = inp.type === "password" ? "text" : "password";
    el("toggle-2fa-vis").textContent = inp.type === "password" ? "Show" : "Hide";
  };

  el("btn-login-proxy").onclick = function () {
    el("auth-screen").classList.add("hidden");
    el("app-shell").classList.remove("hidden");
    switchTab("settings");
  };

  el("btn-skip-to-backup").onclick = function () {
    el("auth-screen").classList.add("hidden");
    el("app-shell").classList.remove("hidden");
    if (state.settings && state.settings.upload_provider === "mtproto") {
      state.settings.upload_provider = "bot_api";
    }
    switchTab("backup");
    if (state.settings && !state.settings.bot_api_url) {
      runBotDiscover(true);
    }
  };

  // ---- TABS ----
  function switchTab(tab) {
    state.tab = tab;
    var tabs = ["channels", "media", "backup", "settings"];
    var titles = { channels: "Channels & Groups", media: "Media Vault", backup: "Auto Backup", settings: "Settings & APIs" };
    el("topbar-title").textContent = titles[tab] || "TeleVault";
    tabs.forEach(function (t) {
      el("tab-" + t).classList.toggle("hidden", t !== tab);
    });
    var navBtns = document.querySelectorAll(".nav-btn");
    for (var i = 0; i < navBtns.length; i++) {
      navBtns[i].classList.toggle("active", navBtns[i].getAttribute("data-tab") === tab);
    }
    if (tab === "backup") refreshBackupStatus();
    if (tab === "settings") {
      api("/api/settings").then(function (d) {
        state.settings = d.settings;
        fillSettingsForm(d);
      });
    }
  }

  var navBtns = document.querySelectorAll(".nav-btn");
  for (var i = 0; i < navBtns.length; i++) {
    navBtns[i].onclick = function () {
      switchTab(this.getAttribute("data-tab"));
    };
  }

  el("btn-topbar-refresh").onclick = function () {
    if (state.tab === "channels") loadDialogs(true);
    else if (state.tab === "media" && state.selectedPeerId) openChannelMedia(state.selectedPeerId, state.selectedPeerTitle);
    else if (state.tab === "backup") refreshBackupStatus();
    else refreshAuth();
  };

  // ---- CHANNELS & GROUPS ----
  function loadDialogs(force) {
    var container = el("dialogs-list");
    if (force || state.dialogs.length === 0) {
      container.innerHTML = '<div class="empty-box"><p class="muted">Loading channels &amp; groups...</p></div>';
    }
    api("/api/dialogs?refresh=" + (force ? "true" : "false")).then(function (data) {
      state.dialogs = data.dialogs || [];
      renderDialogs();
    }).catch(function (err) {
      container.innerHTML = '<div class="empty-box"><p>' + err.message + '</p></div>';
    });
  }

  function renderDialogs() {
    var q = (state.chatSearch || "").toLowerCase();
    var kind = state.chatKindFilter;
    var list = state.dialogs.filter(function (d) {
      if (kind !== "all" && d.kind !== kind) return false;
      if (q && d.title.toLowerCase().indexOf(q) === -1 && d.username.toLowerCase().indexOf(q) === -1) return false;
      return true;
    });

    var container = el("dialogs-list");
    container.innerHTML = "";
    if (list.length === 0) {
      container.innerHTML = '<div class="empty-box"><p class="muted">No matching chats found.</p></div>';
      return;
    }

    list.forEach(function (d) {
      var card = document.createElement("div");
      card.className = "chat-card";
      var isTarget = state.settings && state.settings.backup_chat_id === d.id;

      var av = document.createElement("div");
      av.className = "avatar";
      av.style.background = avatarColor(d.id);
      av.textContent = initials(d.title);

      var info = document.createElement("div");
      info.className = "chat-info";
      info.innerHTML = '<div class="chat-title"></div><div class="chat-sub"></div>';
      info.querySelector(".chat-title").textContent = d.title;
      var subHtml = '<span class="badge ' + (d.kind === "channel" ? "info" : (d.kind === "saved" ? "ok" : "")) + '">' + d.kind + '</span>';
      if (d.username) subHtml += '<span>@' + escapeHtml(d.username) + '</span>';
      if (isTarget) subHtml += '<span class="badge ok">Backup Target</span>';
      info.querySelector(".chat-sub").innerHTML = subHtml;

      var act = document.createElement("button");
      act.className = "btn sm ghost";
      act.textContent = "Media";
      card.onclick = function () {
        openChannelMedia(d.id, d.title);
      };

      card.appendChild(av);
      card.appendChild(info);
      card.appendChild(act);
      container.appendChild(card);
    });
  }

  el("chat-search").oninput = function () {
    state.chatSearch = this.value;
    renderDialogs();
  };

  var chatChips = document.querySelectorAll("#chat-type-chips .chip");
  for (var i = 0; i < chatChips.length; i++) {
    chatChips[i].onclick = function () {
      for (var j = 0; j < chatChips.length; j++) chatChips[j].classList.remove("active");
      this.classList.add("active");
      state.chatKindFilter = this.getAttribute("data-kind");
      renderDialogs();
    };
  }

  // ---- MEDIA GALLERY ----
  function openChannelMedia(peerId, title) {
    state.selectedPeerId = peerId;
    state.selectedPeerTitle = title;
    state.mediaItems = [];
    state.nextOffsetId = 0;
    state.hasMore = false;
    el("media-channel-name").textContent = title || ("Chat " + peerId);
    el("media-empty").classList.add("hidden");
    switchTab("media");
    fetchMediaPage(true);
  }

  var thumbObserver = ("IntersectionObserver" in window)
    ? new IntersectionObserver(function (entries) {
        entries.forEach(function (entry) {
          if (entry.isIntersecting) {
            var img = entry.target;
            var src = img.getAttribute("data-src");
            if (src) {
              img.src = src;
              img.removeAttribute("data-src");
            }
            thumbObserver.unobserve(img);
          }
        });
      }, { rootMargin: "220px" })
    : null;

  function fetchMediaPage(reset) {
    if (!state.selectedPeerId || state.loadingMedia) return;
    state.loadingMedia = true;
    var offset = reset ? 0 : (state.nextOffsetId || 0);
    if (reset) {
      el("media-grid").innerHTML = "";
      el("files-list").innerHTML = "";
      el("media-load-more-wrap").classList.add("hidden");
    } else {
      el("btn-load-more").textContent = "Loading...";
      el("btn-load-more").disabled = true;
    }

    api("/api/media/" + state.selectedPeerId + "?filter=" + encodeURIComponent(state.mediaFilter) + "&offset_id=" + offset + "&limit=30")
      .then(function (data) {
        var page = data.page;
        state.nextOffsetId = page.next_offset_id || 0;
        state.hasMore = !!page.has_more;
        var items = page.items || [];
        state.mediaItems = reset ? items : state.mediaItems.concat(items);
        appendMediaItems(items, reset);
        el("media-load-more-wrap").classList.toggle("hidden", !state.hasMore);
      })
      .catch(function (err) {
        showToast(err.message, "err");
      })
      .finally(function () {
        state.loadingMedia = false;
        el("btn-load-more").textContent = "Load Older Media";
        el("btn-load-more").disabled = false;
      });
  }

  function appendMediaItems(items, reset) {
    var isFilesTab = state.mediaFilter === "files";
    var grid = el("media-grid");
    var filesList = el("files-list");
    grid.classList.toggle("hidden", isFilesTab);
    filesList.classList.toggle("hidden", !isFilesTab);

    if (reset && items.length === 0) {
      el("media-empty").classList.remove("hidden");
      el("media-empty").querySelector("p").textContent = "No items found in this filter.";
      return;
    }
    el("media-empty").classList.add("hidden");

    items.forEach(function (item) {
      if (isFilesTab) {
        var row = document.createElement("div");
        row.className = "file-row";
        var ext = (item.file_name.split(".").pop() || "FILE").slice(0, 4).toUpperCase();
        row.innerHTML =
          '<div class="file-ext">' + escapeHtml(ext) + '</div>' +
          '<div class="chat-info"><div class="chat-title">' + escapeHtml(item.file_name) + '</div>' +
          '<div class="chat-sub">' + fmtBytes(item.size) + ' • ' + escapeHtml(item.mime_type) + '</div></div>' +
          '<button class="btn sm ghost btn-file-save">Save</button>' +
          '<button class="btn sm primary btn-file-ls">Send</button>';
        row.querySelector(".btn-file-save").onclick = function () { saveMediaItem(item); };
        row.querySelector(".btn-file-ls").onclick = function () { sendLocalItem(item); };
        filesList.appendChild(row);
        return;
      }

      var tile = document.createElement("div");
      tile.className = "media-tile";

      var img = document.createElement("img");
      img.alt = item.file_name;
      img.decoding = "async";
      var tUrl = thumbUrl(item.peer_id, item.msg_id);
      if (thumbObserver) {
        img.setAttribute("data-src", tUrl);
        thumbObserver.observe(img);
      } else {
        img.src = tUrl;
      }
      tile.appendChild(img);

      if (item.from_document) {
        var db = document.createElement("span");
        db.className = "tile-doc-badge";
        db.textContent = item.kind === "video" ? "DOC VID" : "DOC IMG";
        tile.appendChild(db);
      }

      if (item.kind === "video") {
        var vb = document.createElement("span");
        vb.className = "tile-vid-badge";
        vb.textContent = "▶ " + (fmtDur(item.duration_secs) || "VID");
        tile.appendChild(vb);
      }

      tile.onclick = function () { openLightbox(item); };
      grid.appendChild(tile);
    });
  }

  var mediaChips = document.querySelectorAll("#media-filter-chips .chip");
  for (var i = 0; i < mediaChips.length; i++) {
    mediaChips[i].onclick = function () {
      for (var j = 0; j < mediaChips.length; j++) mediaChips[j].classList.remove("active");
      this.classList.add("active");
      state.mediaFilter = this.getAttribute("data-filter");
      if (state.selectedPeerId) fetchMediaPage(true);
    };
  }

  el("btn-load-more").onclick = function () { fetchMediaPage(false); };
  el("btn-go-channels").onclick = function () { switchTab("channels"); };
  function openMediaChannelSwitch() {
    openChannelPicker(function (d) {
      openChannelMedia(d.id, d.title);
    });
  }
  el("btn-switch-channel").onclick = openMediaChannelSwitch;
  el("media-channel-banner-tap").onclick = openMediaChannelSwitch;

  // ---- LIGHTBOX (WITH LEFT/RIGHT SWIPE & PREFETCH) ----
  function releaseLightboxStage() {
    var stage = el("lb-stage");
    var vids = stage.querySelectorAll("video");
    for (var i = 0; i < vids.length; i++) {
      try {
        vids[i].pause();
        vids[i].removeAttribute("src");
        vids[i].load();
      } catch (e) {}
    }
    stage.innerHTML = "";
    stage.style.transition = "";
    stage.style.transform = "";
  }

  function openLightbox(item) {
    var list = state.mediaItems.filter(function (x) {
      return x.kind === "image" || x.kind === "video";
    });
    var idx = -1;
    for (var i = 0; i < list.length; i++) {
      if (list[i].peer_id === item.peer_id && list[i].msg_id === item.msg_id) {
        idx = i;
        break;
      }
    }
    if (idx < 0) {
      list = [item];
      idx = 0;
    }
    state.lightboxList = list;
    openLightboxAt(idx);
  }

  function openLightboxAt(idx) {
    var list = state.lightboxList || [];
    if (idx < 0 || idx >= list.length) return;
    state.lightboxIdx = idx;
    var item = list[idx];
    state.lightboxItem = item;

    releaseLightboxStage();
    el("lb-title").textContent = item.file_name;
    el("lb-subtitle").textContent = fmtBytes(item.size) + (item.from_document ? " • Document as " + item.kind : "");
    el("lb-counter").textContent = (idx + 1) + " / " + list.length;
    el("lb-prev").disabled = idx <= 0;
    el("lb-next").disabled = (idx >= list.length - 1) && !state.hasMore;

    var stage = el("lb-stage");
    var url = streamUrl(item.peer_id, item.msg_id);
    if (item.kind === "video") {
      var vid = document.createElement("video");
      vid.controls = true;
      vid.autoplay = true;
      vid.setAttribute("playsinline", "true");
      vid.src = url;
      stage.appendChild(vid);
    } else {
      var img = document.createElement("img");
      img.src = url;
      img.alt = item.file_name;
      stage.appendChild(img);
    }
    if (item.caption) {
      el("lb-caption").textContent = item.caption;
      el("lb-caption").classList.remove("hidden");
    } else {
      el("lb-caption").classList.add("hidden");
    }
    el("lightbox").classList.remove("hidden");
  }

  function stepLightbox(delta) {
    var next = state.lightboxIdx + delta;
    if (next < 0) return;
    if (next < state.lightboxList.length) {
      openLightboxAt(next);
      return;
    }
    if (delta > 0 && state.hasMore && !state.loadingMedia) {
      showToast("Loading older media...", "");
      fetchMediaPage(false);
      var checkTimer = setInterval(function () {
        if (!state.loadingMedia) {
          clearInterval(checkTimer);
          state.lightboxList = state.mediaItems.filter(function (x) {
            return x.kind === "image" || x.kind === "video";
          });
          if (state.lightboxIdx + 1 < state.lightboxList.length) {
            openLightboxAt(state.lightboxIdx + 1);
          } else {
            showToast("Reached end of media", "");
          }
        }
      }, 150);
    }
  }

  el("lb-prev").onclick = function (e) {
    e.stopPropagation();
    stepLightbox(-1);
  };
  el("lb-next").onclick = function (e) {
    e.stopPropagation();
    stepLightbox(1);
  };

  (function setupLightboxSwipe() {
    var stage = el("lb-stage");
    var startX = 0;
    var startY = 0;
    var startT = 0;
    var curDx = 0;
    var tracking = false;
    var horizontal = false;

    stage.addEventListener("touchstart", function (e) {
      if (!e.touches || e.touches.length !== 1) {
        tracking = false;
        return;
      }
      var target = e.target;
      if (target && target.tagName === "VIDEO") {
        var rect = target.getBoundingClientRect();
        // Leave bottom 58px of video player free for Android native seekbar scrubbing
        if (e.touches[0].clientY > rect.bottom - 58) {
          tracking = false;
          return;
        }
      }
      startX = e.touches[0].clientX;
      startY = e.touches[0].clientY;
      startT = Date.now();
      curDx = 0;
      tracking = true;
      horizontal = false;
      stage.style.transition = "none";
    }, { passive: true });

    stage.addEventListener("touchmove", function (e) {
      if (!tracking || !e.touches || e.touches.length !== 1) return;
      var dx = e.touches[0].clientX - startX;
      var dy = e.touches[0].clientY - startY;
      if (!horizontal) {
        if (Math.abs(dx) > 12 && Math.abs(dx) > Math.abs(dy) * 1.15) {
          horizontal = true;
        } else if (Math.abs(dy) > 14) {
          tracking = false;
          return;
        }
      }
      if (horizontal) {
        curDx = dx;
        stage.style.transform = "translate3d(" + dx + "px, 0, 0)";
        if (e.cancelable) e.preventDefault();
      }
    }, { passive: false });

    function endSwipe() {
      if (!tracking) return;
      tracking = false;
      if (!horizontal) {
        stage.style.transform = "";
        return;
      }
      var dt = Date.now() - startT;
      var goNext = curDx < -55 || (curDx < -24 && dt < 260);
      var goPrev = curDx > 55 || (curDx > 24 && dt < 260);
      if (goNext && (state.lightboxIdx < state.lightboxList.length - 1 || state.hasMore)) {
        stage.style.transition = "transform 0.14s ease-out";
        stage.style.transform = "translate3d(-100%, 0, 0)";
        setTimeout(function () { stepLightbox(1); }, 130);
      } else if (goPrev && state.lightboxIdx > 0) {
        stage.style.transition = "transform 0.14s ease-out";
        stage.style.transform = "translate3d(100%, 0, 0)";
        setTimeout(function () { stepLightbox(-1); }, 130);
      } else {
        stage.style.transition = "transform 0.18s ease-out";
        stage.style.transform = "translate3d(0, 0, 0)";
      }
    }

    stage.addEventListener("touchend", endSwipe, { passive: true });
    stage.addEventListener("touchcancel", endSwipe, { passive: true });
  })();

  document.addEventListener("keydown", function (e) {
    if (el("lightbox").classList.contains("hidden")) return;
    if (e.key === "ArrowLeft") stepLightbox(-1);
    else if (e.key === "ArrowRight") stepLightbox(1);
    else if (e.key === "Escape") el("lb-close").click();
  });

  el("lb-close").onclick = function () {
    releaseLightboxStage();
    el("lightbox").classList.add("hidden");
    state.lightboxItem = null;
    state.lightboxIdx = -1;
  };

  el("lb-save").onclick = function () {
    if (state.lightboxItem) saveMediaItem(state.lightboxItem);
  };

  el("lb-localsend").onclick = function () {
    if (state.lightboxItem) sendLocalItem(state.lightboxItem);
  };

  function saveMediaItem(item) {
    showToast("Downloading & saving to phone...", "");
    api("/api/media/" + item.peer_id + "/" + item.msg_id + "/save", { method: "POST" })
      .then(function (d) { showToast("Saved: " + d.saved, "ok"); })
      .catch(function (err) { showToast(err.message, "err"); });
  }

  function sendLocalItem(item) {
    var cfg = state.settings || {};
    if (!cfg.localsend_target_host) {
      showToast("Scanning Wi-Fi for LocalSend receiver...", "");
      api("/api/localsend/discover", { method: "POST" }).then(function (d) {
        var devs = (d.devices || []).filter(function (dev) { return dev.kind !== "bot_api"; });
        if (devs.length === 0) {
          showToast("No LocalSend found. Set IP in Settings.", "err");
          return;
        }
        openModal("Send via LocalSend", devs.map(function (dev) {
          return {
            title: dev.alias + " (" + dev.ip + ")",
            sub: dev.device_model,
            onClick: function () {
              executeLocalSend(item, { host: dev.ip, port: dev.port, scheme: dev.scheme });
            }
          };
        }));
      }).catch(function (e) { showToast(e.message, "err"); });
      return;
    }
    executeLocalSend(item, {});
  }

  function executeLocalSend(item, ov) {
    showToast("Sending " + item.file_name + " via LocalSend...", "");
    api("/api/media/" + item.peer_id + "/" + item.msg_id + "/localsend", {
      method: "POST",
      json: ov
    }).then(function (d) {
      showToast(d.message || "Sent!", "ok");
    }).catch(function (err) {
      showToast(err.message, "err");
    });
  }

  // ---- AUTO BACKUP ----
  function refreshBackupStatus(pollOnly) {
    api("/api/device/status").then(function (dd) {
      var dev = dd.device || {};
      el("perm-warning").classList.toggle("hidden", !!dev.has_media);
    }).catch(function () {});

    api("/api/backup/status").then(function (data) {
      var b = data.backup;
      el("bk-enabled").checked = !!b.enabled;
      el("bk-target-name").textContent = b.target_chat_title || "Tap Choose to select channel";
      el("bk-stat-count").textContent = b.total_uploaded_count || 0;
      el("bk-stat-pending").textContent = b.pending_count || 0;
      el("bk-stat-bytes").textContent = fmtBytes(b.total_uploaded_bytes || 0);
      el("bk-stat-failed").textContent = b.failed_count || 0;
      el("btn-backup-retry").classList.toggle("hidden", !(b.failed_count > 0));
      el("backup-state-pill").textContent = b.state_label || "Idle";
      el("backup-state-pill").className = "badge " + (b.running ? "info" : (b.last_error ? "err" : (b.enabled ? "ok" : "")));
      el("topbar-sync-badge").classList.toggle("hidden", !b.running);
      var statusMsg = b.last_error || ((b.pending_count > 0) ? (b.pending_count + " photos/videos remaining to upload") : "All gallery photos & videos backed up");
      if (b.running) {
        var totalInRun = b.queue_total || b.pending_count || 0;
        var posInRun = Math.min((b.queue_done_in_run || 0) + 1, Math.max(totalInRun, 1));
        statusMsg = "Uploading " + posInRun + " / " + totalInRun + " (" + (b.pending_count || 0) + " left): " + (b.current_file || "");
      }
      el("backup-current-file").textContent = statusMsg;
      var recEl = el("set-local-record-info");
      if (recEl) {
        recEl.textContent = "Local Record: " + (b.total_uploaded_count || 0) + " uploaded files saved on this phone";
      }

      if (!pollOnly && state.settings) {
        el("bk-photos").checked = !!state.settings.backup_photos;
        el("bk-videos").checked = !!state.settings.backup_videos;
        el("bk-upload-network").value = state.settings.upload_network || (state.settings.backup_wifi_only ? "wifi_only" : "wifi_and_mobile");
        el("bk-upload-mode").value = state.settings.upload_mode || "original";
        el("bk-folders").value = (state.settings.backup_folders || []).join(", ");
        el("bk-provider").value = state.settings.upload_provider || "mtproto";
        el("bk-route-mode").value = state.settings.bot_route_mode || "auto";
        el("bk-bot-chat").value = state.settings.bot_chat_id || "";
        el("bk-bot-token").value = state.settings.bot_token || "";
        el("bk-bot-url").value = state.settings.bot_api_url || "";
        el("bk-cloud-bot-token").value = state.settings.cloud_bot_token || "";
        syncBackupProviderVisibility();
      }

      var rec = el("bk-recent-list");
      rec.innerHTML = "";
      if (!b.recent || b.recent.length === 0) {
        rec.innerHTML = '<p class="muted small">No backups recorded yet.</p>';
      } else {
        b.recent.slice(0, 20).forEach(function (r) {
          var row = document.createElement("div");
          row.className = "row-between";
          row.style.padding = "6px 0";
          row.style.borderBottom = "1px solid var(--border)";
          row.innerHTML = '<div style="min-width:0;flex:1;"><div class="chat-title">' + escapeHtml(r.name) + '</div>' +
            '<div class="muted small">' + fmtBytes(r.size) + ' • ' + escapeHtml(r.message) + '</div></div>' +
            '<span class="badge ' + (r.status === "ok" ? "ok" : "err") + '">' + r.status + '</span>';
          rec.appendChild(row);
        });
      }
    }).catch(function () {});
  }

  el("btn-grant-perms").onclick = function () {
    api("/api/device/permissions", { method: "POST" }).then(function () {
      setTimeout(refreshBackupStatus, 1500);
    });
  };

  function syncBackupProviderVisibility() {
    var p = el("bk-provider").value;
    el("bk-mtproto-target").classList.toggle("hidden", p !== "mtproto");
    el("bk-bot-fields").classList.toggle("hidden", p !== "bot_api");
  }

  el("bk-provider").onchange = function () {
    syncBackupProviderVisibility();
    if (!state.settings) return;
    state.settings.upload_provider = this.value;
    if (this.value === "bot_api" && !el("bk-bot-url").value.trim()) {
      runBotDiscover(true);
    }
    saveConfigObj(state.settings).then(refreshBackupStatus);
  };

  function runBotDiscover(silent) {
    if (!silent) showToast("Searching Wi-Fi for Local Bot API server...", "");
    return api("/api/bot/discover", { method: "POST" }).then(function (d) {
      var list = d.servers || [];
      var bkBox = el("bk-bot-discovered");
      var setBox = el("set-bot-discovered");
      bkBox.innerHTML = "";
      setBox.innerHTML = "";
      if (list.length === 0) {
        bkBox.classList.add("hidden");
        setBox.classList.add("hidden");
        if (!silent) showToast("No Local Bot API server found on Wi-Fi", "err");
        return;
      }
      if (list.length === 1) {
        el("bk-bot-url").value = list[0].url;
        el("set-bot-url").value = list[0].url;
        if (state.settings) {
          state.settings.bot_api_url = list[0].url;
          saveConfigObj(state.settings);
        }
        showToast("Auto-detected: " + list[0].url, "ok");
      }
      [bkBox, setBox].forEach(function (box) {
        box.classList.remove("hidden");
        list.forEach(function (srv) {
          var b = document.createElement("button");
          b.type = "button";
          b.className = "chip active";
          b.textContent = srv.url;
          b.onclick = function () {
            el("bk-bot-url").value = srv.url;
            el("set-bot-url").value = srv.url;
            showToast("Selected " + srv.url, "ok");
          };
          box.appendChild(b);
        });
      });
    }).catch(function (e) {
      if (!silent) showToast(e.message, "err");
    });
  }

  el("btn-bk-detect-bot").onclick = function () { runBotDiscover(false); };
  el("btn-set-detect-bot").onclick = function () { runBotDiscover(false); };

  function testBotConnection(urlVal, tokVal, chatVal) {
    showToast("Testing Bot API & Channel...", "");
    return api("/api/bot/test", {
      method: "POST",
      json: { bot_api_url: urlVal.trim(), bot_token: tokVal.trim(), chat_id: chatVal.trim() }
    }).then(function (d) {
      showToast(d.message, "ok");
    }).catch(function (e) {
      showToast(e.message, "err");
    });
  }

  el("btn-bk-test-bot").onclick = function () {
    testBotConnection(el("bk-bot-url").value, el("bk-bot-token").value, el("bk-bot-chat").value);
  };
  el("btn-bk-test-cloud").onclick = function () {
    testBotConnection("", el("bk-cloud-bot-token").value, el("bk-bot-chat").value);
  };
  el("btn-set-test-bot").onclick = function () {
    testBotConnection(el("set-bot-url").value, el("set-bot-token").value, el("set-bot-chat").value);
  };
  el("btn-set-test-cloud").onclick = function () {
    testBotConnection("", el("set-cloud-bot-token").value, el("set-bot-chat").value);
  };

  function collectBkBotFields() {
    state.settings.upload_provider = "bot_api";
    state.settings.bot_route_mode = el("bk-route-mode").value || "auto";
    state.settings.bot_chat_id = el("bk-bot-chat").value.trim();
    state.settings.bot_token = el("bk-bot-token").value.trim();
    state.settings.bot_api_url = el("bk-bot-url").value.trim();
    state.settings.cloud_bot_token = el("bk-cloud-bot-token").value.trim();
    el("set-upload-provider").value = "bot_api";
    el("set-route-mode").value = state.settings.bot_route_mode;
    el("set-bot-chat").value = state.settings.bot_chat_id;
    el("set-bot-token").value = state.settings.bot_token;
    el("set-bot-url").value = state.settings.bot_api_url;
    el("set-cloud-bot-token").value = state.settings.cloud_bot_token;
  }

  el("btn-bk-save-bot").onclick = function () {
    if (!state.settings) return;
    collectBkBotFields();
    saveConfigObj(state.settings).then(function () {
      showToast("Dual-Bot & Channel ID saved!", "ok");
      refreshBackupStatus(false);
    }).catch(function (e) { showToast(e.message, "err"); });
  };

  el("bk-enabled").onchange = function () {
    if (!state.settings) return;
    if (el("bk-provider").value === "bot_api") {
      collectBkBotFields();
      if (this.checked && ((!state.settings.bot_token && !state.settings.cloud_bot_token) || !state.settings.bot_chat_id)) {
        this.checked = false;
        showToast("Enter Bot Token (#1 or #2) and Channel ID first!", "err");
        return;
      }
    } else if (this.checked && !state.settings.backup_chat_id && state.settings.upload_provider === "mtproto") {
      this.checked = false;
      showToast("Pick a Backup Channel first!", "err");
      openChannelPicker(setBackupChannel);
      return;
    }
    state.settings.backup_enabled = this.checked;
    saveConfigObj(state.settings).then(function () { refreshBackupStatus(false); });
  };

  el("btn-pick-backup-chat").onclick = function () {
    openChannelPicker(setBackupChannel);
  };

  function setBackupChannel(d) {
    if (!state.settings) return;
    state.settings.backup_chat_id = d.id;
    state.settings.backup_chat_title = d.title;
    saveConfigObj(state.settings).then(function () {
      showToast("Backup target: " + d.title, "ok");
      refreshBackupStatus();
      renderDialogs();
    });
  }

  el("btn-save-backup-rules").onclick = function () {
    if (!state.settings) return;
    state.settings.backup_photos = el("bk-photos").checked;
    state.settings.backup_videos = el("bk-videos").checked;
    state.settings.upload_network = el("bk-upload-network").value || "wifi_and_mobile";
    state.settings.backup_wifi_only = state.settings.upload_network === "wifi_only";
    state.settings.upload_mode = el("bk-upload-mode").value;
    state.settings.backup_folders = el("bk-folders").value
      .split(",")
      .map(function (s) { return s.trim(); })
      .filter(Boolean);
    saveConfigObj(state.settings).then(function () {
      showToast("Backup rules saved", "ok");
      refreshBackupStatus(false);
    });
  };

  el("btn-backup-now").onclick = function () {
    var prep = Promise.resolve();
    if (state.settings && el("bk-provider").value === "bot_api") {
      collectBkBotFields();
      prep = saveConfigObj(state.settings);
    }
    prep.then(function () {
      return api("/api/backup/scan", { method: "POST" });
    }).then(function () {
      showToast("Backup scan started", "ok");
      setTimeout(function () { refreshBackupStatus(true); }, 800);
    }).catch(function (e) { showToast(e.message, "err"); });
  };

  el("btn-backup-retry").onclick = function () {
    api("/api/backup/retry", { method: "POST" }).then(function () {
      showToast("Retrying failed uploads", "ok");
      setTimeout(refreshBackupStatus, 800);
    });
  };

  // ---- SETTINGS ----
  function fillSettingsForm(sdata) {
    var s = sdata.settings || {};
    el("set-bk-enabled").checked = !!s.backup_enabled;
    el("set-upload-network").value = s.upload_network || (s.backup_wifi_only ? "wifi_only" : "wifi_and_mobile");
    el("set-bk-interval").value = s.backup_interval_mins || 5;
    el("set-silent-bg").checked = s.silent_background !== false;
    el("set-api-id").value = s.api_id || "";
    el("set-api-hash").value = s.api_hash || "";
    el("set-proxy").value = s.proxy_url || "";
    el("set-upload-provider").value = s.upload_provider || "mtproto";
    el("set-route-mode").value = s.bot_route_mode || "auto";
    el("set-bot-token").value = s.bot_token || "";
    el("set-bot-url").value = s.bot_api_url || "";
    el("set-bot-chat").value = s.bot_chat_id || "";
    el("set-cloud-bot-token").value = s.cloud_bot_token || "";
    el("set-custom-url").value = s.custom_upload_url || "";
    el("set-custom-key").value = s.custom_upload_api_key || "";
    el("set-ls-alias").value = s.localsend_alias || "";
    el("set-ls-host").value = s.localsend_target_host || "";
    el("set-ls-port").value = s.localsend_target_port || 53317;
    el("set-ls-scheme").value = s.localsend_target_scheme || "https";
    el("set-ls-pin").value = s.localsend_pin || "";
    el("set-lan-enabled").checked = !!s.local_api_enabled;
    el("set-lan-port").value = s.local_api_port || 8787;
    el("set-lan-key").value = s.local_api_key || "";
    el("set-max-cache").value = s.max_cache_mb || 2048;
    el("set-cache-info").textContent = fmtBytes(sdata.cache_bytes || 0) + " (" + (sdata.cache_count || 0) + " items)";
    el("set-lan-url").textContent = s.local_api_enabled
      ? ("Listening: http://" + (sdata.local_ip || "127.0.0.1") + ":" + (s.local_api_port || 8787))
      : "Disabled";
  }

  function saveConfigObj(cfg) {
    return api("/api/settings", { method: "POST", json: cfg }).then(function (d) {
      state.settings = d.settings;
      return d;
    });
  }

  el("set-bk-enabled").onchange = function () {
    if (!state.settings) return;
    state.settings.backup_enabled = this.checked;
    state.settings.upload_network = el("set-upload-network").value || "wifi_and_mobile";
    state.settings.backup_wifi_only = state.settings.upload_network === "wifi_only";
    state.settings.backup_interval_mins = parseInt(el("set-bk-interval").value, 10) || 5;
    state.settings.silent_background = el("set-silent-bg").checked;
    saveConfigObj(state.settings).then(function () {
      showToast(state.settings.backup_enabled ? "24/7 Background Auto-Upload ON" : "Background Auto-Upload OFF", "ok");
    }).catch(function (e) { showToast(e.message, "err"); });
  };

  el("btn-set-battery").onclick = function () {
    api("/api/device/battery", { method: "POST" }).then(function () {
      showToast("Select Allow for unrestricted 24/7 sync", "");
    });
  };

  el("btn-save-settings").onclick = function () {
    var cfg = Object.assign({}, state.settings || {});
    cfg.backup_enabled = el("set-bk-enabled").checked;
    cfg.upload_network = el("set-upload-network").value || "wifi_and_mobile";
    cfg.backup_wifi_only = cfg.upload_network === "wifi_only";
    cfg.backup_interval_mins = Math.max(1, parseInt(el("set-bk-interval").value, 10) || 5);
    cfg.silent_background = el("set-silent-bg").checked;
    cfg.api_id = parseInt(el("set-api-id").value, 10) || 0;
    cfg.api_hash = el("set-api-hash").value.trim();
    cfg.proxy_url = el("set-proxy").value.trim();
    cfg.upload_provider = el("set-upload-provider").value;
    cfg.bot_route_mode = el("set-route-mode").value || "auto";
    cfg.bot_token = el("set-bot-token").value.trim();
    cfg.bot_api_url = el("set-bot-url").value.trim();
    cfg.bot_chat_id = el("set-bot-chat").value.trim();
    cfg.cloud_bot_token = el("set-cloud-bot-token").value.trim();
    cfg.custom_upload_url = el("set-custom-url").value.trim();
    cfg.custom_upload_api_key = el("set-custom-key").value.trim();
    cfg.localsend_alias = el("set-ls-alias").value.trim() || "TeleVault Android";
    cfg.localsend_target_host = el("set-ls-host").value.trim();
    cfg.localsend_target_port = parseInt(el("set-ls-port").value, 10) || 53317;
    cfg.localsend_target_scheme = el("set-ls-scheme").value;
    cfg.localsend_pin = el("set-ls-pin").value.trim();
    cfg.local_api_enabled = el("set-lan-enabled").checked;
    cfg.local_api_port = parseInt(el("set-lan-port").value, 10) || 8787;
    cfg.local_api_key = el("set-lan-key").value.trim();
    cfg.max_cache_mb = parseInt(el("set-max-cache").value, 10) || 2048;

    saveConfigObj(cfg).then(function () {
      showToast("All settings saved!", "ok");
      return api("/api/settings");
    }).then(fillSettingsForm).catch(function (e) {
      showToast(e.message, "err");
    });
  };

  el("btn-ls-discover").onclick = function () {
    el("btn-ls-discover").textContent = "Scanning...";
    el("btn-ls-discover").disabled = true;
    api("/api/localsend/discover", { method: "POST" }).then(function (d) {
      var list = el("ls-discovered-list");
      list.innerHTML = "";
      var devs = d.devices || [];
      if (devs.length === 0) {
        list.classList.add("hidden");
        showToast("No LocalSend or Bot API server found on LAN", "err");
        return;
      }
      list.classList.remove("hidden");
      devs.forEach(function (dev) {
        var b = document.createElement("button");
        b.className = "chip active";
        b.textContent = dev.alias;
        b.onclick = function () {
          if (dev.kind === "bot_api") {
            el("set-bot-url").value = dev.fingerprint;
            el("bk-bot-url").value = dev.fingerprint;
            el("set-upload-provider").value = "bot_api";
            showToast("Set Bot API URL: " + dev.fingerprint, "ok");
          } else {
            el("set-ls-host").value = dev.ip;
            el("set-ls-port").value = dev.port;
            el("set-ls-scheme").value = dev.scheme;
            showToast("Selected " + dev.alias, "ok");
          }
        };
        list.appendChild(b);
      });
    }).catch(function (e) {
      showToast(e.message, "err");
    }).finally(function () {
      el("btn-ls-discover").textContent = "Scan Wi-Fi Devices";
      el("btn-ls-discover").disabled = false;
    });
  };

  el("btn-ls-test").onclick = function () {
    api("/api/localsend/test", {
      method: "POST",
      json: {
        host: el("set-ls-host").value.trim(),
        port: parseInt(el("set-ls-port").value, 10) || 53317,
        scheme: el("set-ls-scheme").value
      }
    }).then(function (d) {
      showToast("Connected: " + d.device.alias + " (" + d.device.device_model + ")", "ok");
    }).catch(function (e) { showToast(e.message, "err"); });
  };

  el("btn-clear-cache").onclick = function () {
    api("/api/cache/clear", { method: "POST" }).then(function (d) {
      showToast("Freed " + fmtBytes(d.freed_bytes), "ok");
      api("/api/settings").then(fillSettingsForm);
    });
  };

  el("btn-export-record").onclick = function () {
    var btn = el("btn-export-record");
    btn.disabled = true;
    btn.textContent = "Saving...";
    api("/api/backup/export", { method: "POST" }).then(function () {
      btn.disabled = false;
      btn.textContent = "Export";
      showToast("Saved to Download/TeleVault/TeleVault_Backup_Record.json", "ok");
    }).catch(function (e) {
      btn.disabled = false;
      btn.textContent = "Export";
      showToast(e.message, "err");
    });
  };

  el("btn-import-record").onclick = function () {
    var inp = el("inp-import-record");
    inp.value = "";
    inp.click();
  };

  el("inp-import-record").onchange = function () {
    var file = this.files && this.files[0];
    if (!file) return;
    var reader = new FileReader();
    reader.onload = function () {
      try {
        var parsed = JSON.parse(String(reader.result || "{}"));
        api("/api/backup/import", { method: "POST", json: parsed }).then(function (d) {
          showToast("Restored " + (d.added || 0) + " local backup records", "ok");
          refreshBackupStatus(true);
        }).catch(function (e) {
          showToast(e.message, "err");
        });
      } catch (err) {
        showToast("Invalid backup record JSON file", "err");
      }
    };
    reader.readAsText(file);
  };

  el("btn-toggle-logs").onclick = function () {
    var box = el("logs-box");
    box.classList.toggle("hidden");
    if (!box.classList.contains("hidden")) {
      api("/api/logs").then(function (d) {
        box.textContent = (d.logs || []).map(function (l) {
          return "[" + l.level + "] " + l.msg;
        }).join("\n") || "No logs yet.";
      });
    }
  };

  el("btn-logout").onclick = function () {
    if (!state.auth || state.auth.state !== "authorized") {
      refreshAuth();
      return;
    }
    api("/api/auth/logout", { method: "POST" }).then(function () {
      state.dialogs = [];
      state.mediaItems = [];
      refreshAuth();
    });
  };

  var secretBtns = document.querySelectorAll(".toggle-secret");
  for (var i = 0; i < secretBtns.length; i++) {
    secretBtns[i].onclick = function () {
      var target = el(this.getAttribute("data-target"));
      target.type = target.type === "password" ? "text" : "password";
      this.textContent = target.type === "password" ? "Show" : "Hide";
    };
  }

  // ---- MODAL PICKER ----
  function openChannelPicker(onPick) {
    function show(dialogs) {
      var items = (dialogs || []).filter(function (d) {
        return d.kind === "channel" || d.kind === "group" || d.kind === "saved";
      }).map(function (d) {
        return {
          title: d.title,
          sub: d.kind + (d.username ? " • @" + d.username : "") + (d.can_post ? " • Can Post" : " • Read Only"),
          searchText: (d.title + " " + (d.username || "") + " " + d.kind).toLowerCase(),
          onClick: function () { onPick(d); }
        };
      });
      openModal("Select Channel / Group", items, true);
    }
    if (state.dialogs && state.dialogs.length > 0) {
      show(state.dialogs);
    } else {
      api("/api/dialogs?refresh=false").then(function (d) {
        state.dialogs = d.dialogs || [];
        show(state.dialogs);
      }).catch(function () {
        show([]);
      });
    }
  }

  function openModal(title, rows, searchable) {
    el("modal-title").textContent = title;
    var searchInp = el("modal-search");
    var body = el("modal-body");
    searchInp.value = "";
    searchInp.classList.toggle("hidden", !searchable);

    function renderRows(q) {
      body.innerHTML = "";
      var filtered = rows.filter(function (r) {
        if (!q) return true;
        var hay = (r.searchText || (r.title + " " + (r.sub || ""))).toLowerCase();
        return hay.indexOf(q) !== -1;
      });
      if (filtered.length === 0) {
        body.innerHTML = '<div class="empty-box"><p class="muted">No matching channels or groups found.</p></div>';
        return;
      }
      filtered.forEach(function (r) {
        var row = document.createElement("div");
        row.className = "chat-card";
        row.innerHTML = '<div class="chat-info"><div class="chat-title">' + escapeHtml(r.title) +
          '</div><div class="chat-sub">' + escapeHtml(r.sub || "") + '</div></div>';
        row.onclick = function () {
          el("modal-backdrop").classList.add("hidden");
          r.onClick();
        };
        body.appendChild(row);
      });
    }

    searchInp.oninput = function () {
      renderRows((this.value || "").trim().toLowerCase());
    };
    renderRows("");
    el("modal-backdrop").classList.remove("hidden");
    if (searchable) {
      setTimeout(function () { searchInp.focus(); }, 120);
    }
  }

  el("modal-close").onclick = function () { el("modal-backdrop").classList.add("hidden"); };

  function escapeHtml(s) {
    return String(s || "")
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;");
  }

  window.addEventListener("tv-perms-updated", function () {
    refreshBackupStatus(true);
  });

  refreshAuth();
})();
